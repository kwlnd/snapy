//! History window: the captures folder and the saved boards as cards
//! (see `crate::history`); click to re-edit or play.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{ClickEvent, Context, EventEmitter, FontWeight, IntoElement, MouseButton, ObjectFit, Pixels, Point, Render, RenderImage, StatefulInteractiveElement, Styled, Window, div, img, prelude::*, px, uniform_list};

use crate::editor::icons::Icon;
use crate::lang::t;
use crate::ui::theme::{self, c, ca};
use crate::ui::widgets::{button, menu_item, popup_menu};
use crate::history::{self, Item, Kind};
use crate::{chrome, platform};

pub enum HistoryAction {
    Open(Item),
    OpenFolder,
    Upload(Item),
    Copy(Item),
}

/// Thumbnails and the menu find an item by its path.
fn key(item: &Item) -> String {
    item.path.to_string_lossy().into_owned()
}

impl EventEmitter<HistoryAction> for History {}

pub struct History {
    /// The captures folder this lists.
    folder: PathBuf,
    items: Vec<Item>,
    thumbs: HashMap<String, Option<Arc<RenderImage>>>,
    /// Thumbnails that left the list; their textures are freed on the next layout.
    stale: Vec<Arc<RenderImage>>,
    /// Row ranges the list laid out since the last render (its measuring
    /// pass lays out row 0 alone) and the column count they were laid out with.
    shown: Vec<std::ops::Range<usize>>,
    columns: usize,
    /// Bumped on every refresh so late replies of an older listing are dropped.
    generation: u64,
    menu: Option<(String, Point<Pixels>)>,
}

/// Narrowest card; the columns then share the whole width.
const CARD_W: f32 = 232.0;
const CARD_H: f32 = 196.0;
const GAP: f32 = 12.0;
const THUMB_H: f32 = 146.0;
const PAD: f32 = 24.0;
/// Rows of thumbnails kept loaded above and below the visible ones.
const KEEP_ROWS: usize = 4;

impl History {
    pub fn new(folder: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut history = Self { folder, items: Vec::new(), thumbs: HashMap::new(), stale: Vec::new(), shown: Vec::new(), columns: 1, generation: 0, menu: None };
        history.refresh(cx);
        history
    }

    /// The captures folder moved (settings).
    pub fn set_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        if self.folder != folder {
            self.folder = folder;
            self.refresh(cx);
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.stale.extend(self.thumbs.drain().filter_map(|(_, thumb)| thumb));
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let folder = this.update(cx, |this, _| this.folder.clone()).unwrap_or_default();
            let list = cx.background_spawn(async move { history::list(&folder) }).await;
            this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.items = list;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn request_thumb(&mut self, item: &Item, cx: &mut Context<Self>) {
        let id = key(item);
        if self.thumbs.contains_key(&id) {
            return;
        }
        self.thumbs.insert(id.clone(), None);
        let (item, generation) = (item.clone(), self.generation);
        cx.spawn(async move |this, cx| {
            let thumb = cx
                .background_spawn(async move {
                    let mut t = history::thumbnail(&item)?;
                    // gpui wants BGRA.
                    for px in t.pixels_mut() {
                        px.0.swap(0, 2);
                    }
                    Some(Arc::new(RenderImage::new(vec![image::Frame::new(t)])))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation == generation && this.thumbs.contains_key(&id) {
                    this.thumbs.insert(id, thumb);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Forgets thumbnails far from the visible rows: scrolling the whole
    /// history would otherwise keep every one in memory and on the GPU.
    fn evict_thumbs(&mut self, window: &mut Window) {
        let mut keep = std::collections::HashSet::new();
        for rows in std::mem::take(&mut self.shown) {
            let first = rows.start.saturating_sub(KEEP_ROWS) * self.columns;
            let last = ((rows.end + KEEP_ROWS) * self.columns).min(self.items.len());
            keep.extend(self.items[first.min(last)..last].iter().map(key));
        }
        let far: Vec<String> = self.thumbs.keys().filter(|id| !keep.contains(id.as_str())).cloned().collect();
        for id in far {
            if let Some(Some(thumb)) = self.thumbs.remove(&id) {
                self.stale.push(thumb);
            }
        }
        for thumb in self.stale.drain(..) {
            let _ = window.drop_image(thumb);
        }
    }

    fn card(&mut self, index: usize, card_w: f32, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let item = self.items.get(index)?.clone();
        self.request_thumb(&item, cx);
        let thumb = self.thumbs.get(&key(&item)).cloned().flatten();
        let detail = match (item.kind, item.size) {
            (Kind::Picture, Some((w, h))) if item.layers => tr!("{w} × {h}  ·  со слоями", "{w} × {h}  ·  with layers"),
            (Kind::Picture, Some((w, h))) => format!("{w} × {h}"),
            (Kind::Picture, None) => t("картинка", "picture").to_string(),
            (Kind::Video, _) if item.bytes < 1_048_576 => tr!("запись  ·  {} КБ", "recording  ·  {} KB", item.bytes.div_ceil(1024)),
            (Kind::Video, _) => tr!("запись  ·  {:.1} МБ", "recording  ·  {:.1} MB", item.bytes as f64 / 1_048_576.0),
            (Kind::Board, _) => t("доска", "board").to_string(),
        };
        let name = item.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let video = item.kind == Kind::Video;
        let (open_item, menu_id) = (item.clone(), key(&item));
        Some(
            div()
                .id(("card", index))
                .w(px(card_w))
                .h(px(CARD_H))
                .flex_none()
                .p(px(8.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .rounded(theme::RADIUS_LG)
                .bg(c(theme::SURFACE))
                .border_1()
                .border_color(c(theme::SURFACE))
                .cursor_pointer()
                .hover(|s| s.border_color(c(theme::LINE_STRONG)))
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(HistoryAction::Open(open_item.clone()))))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        this.menu = Some((menu_id.clone(), event.position));
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(THUMB_H - 16.0))
                        .flex_none()
                        .rounded(theme::RADIUS_MD)
                        .bg(c(theme::SURFACE_2))
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(video, |s| s.child(crate::ui::icons::icon(Icon::Play, px(28.0), theme::INK_SUBTLE)))
                        .when_some(thumb, |s, thumb| {
                            let id = ("thumb-in", thumb.id.0);
                            s.child(crate::ui::widgets::fade_in(id, div().size_full().child(img(thumb).size_full().rounded(theme::RADIUS_SM).object_fit(ObjectFit::Contain))))
                        }),
                )
                .child(
                    div()
                        .px(px(4.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().text_size(theme::FOOTNOTE).font_weight(FontWeight::SEMIBOLD).text_color(c(theme::INK)).truncate().child(name))
                        .child(div().text_size(theme::CAPTION).text_color(c(theme::INK_SUBTLE)).child(format!("{}  ·  {detail}", item.modified.format("%d.%m.%Y, %H:%M")))),
                ),
        )
    }

    fn context_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (id, position) = self.menu.clone()?;
        let item = self.items.iter().find(|i| key(i) == id)?.clone();
        let mut items = Vec::new();
        let emit = |make: fn(Item) -> HistoryAction, item: &Item| {
            let item = item.clone();
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.menu = None;
                cx.emit(make(item.clone()));
            })
        };
        if item.kind == Kind::Video {
            items.push(menu_item("m-play", Icon::Play, t("Открыть", "Open"), false).on_click(emit(HistoryAction::Open, &item)));
        } else {
            items.push(menu_item("m-edit", Icon::Pen, t("Редактировать", "Edit"), false).on_click(emit(HistoryAction::Open, &item)));
            items.push(menu_item("m-copy", Icon::Copy, t("Скопировать картинку", "Copy picture"), false).on_click(emit(HistoryAction::Copy, &item)));
        }
        items.push(menu_item("m-upload", Icon::Upload, t("Загрузить и скопировать ссылку", "Upload and copy the link"), false).on_click(emit(HistoryAction::Upload, &item)));
        if item.kind != Kind::Video {
            let path = item.path.clone();
            items.push(menu_item("m-file", Icon::Image, t("Открыть файл", "Open file"), false).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.menu = None;
                platform::open_path(&path);
                cx.notify();
            })));
        }
        let path = item.path.clone();
        items.push(menu_item("m-show", Icon::Folder, t("Показать в папке", "Show in folder"), false).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.menu = None;
            platform::show_in_explorer(&path);
            cx.notify();
        })));
        items.push(menu_item("m-remove", Icon::Trash, t("Удалить в корзину", "Move to the Recycle Bin"), true).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.menu = None;
            if let Err(e) = history::delete(&item) {
                platform::message_box_async(tr!("Не удалось удалить: {e:#}", "Couldn't delete: {e:#}"), true);
            }
            this.refresh(cx);
            cx.notify();
        })));
        let view = cx.entity();
        Some(popup_menu(position, items, move |_, cx| {
            view.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            })
        }))
    }
}

impl Render for History {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.shown.is_empty() {
            self.evict_thumbs(window);
        }
        let width = f32::from(window.viewport_size().width) - 2.0 * PAD;
        let columns = (((width + GAP) / (CARD_W + GAP)).floor() as usize).max(1);
        // Cards stretch so the grid fills the row instead of leaving a gap on the right.
        let card_w = ((width - GAP * (columns - 1) as f32) / columns as f32).floor().max(CARD_W);
        let count = self.items.len();
        let rows = count.div_ceil(columns);

        let list = uniform_list(
            "history-rows",
            rows,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                // Evicted at the next render, against every range laid out till then.
                this.shown.push(range.clone());
                this.columns = columns;
                range
                    .map(|row| {
                        let mut line = div().flex().flex_row().gap(px(GAP)).pb(px(GAP)).h(px(CARD_H + GAP));
                        for index in row * columns..((row + 1) * columns).min(this.items.len()) {
                            if let Some(card) = this.card(index, card_w, cx) {
                                line = line.child(card);
                            }
                        }
                        line
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .w_full();

        // The page header is the title bar: its free part drags the window,
        // the caption buttons sit at its end.
        // Title and count, the page's actions right after them, then free space;
        // the title and the free space drag the window, the caption buttons sit in the corner.
        let header = div()
            .flex_none()
            .w_full()
            .h(px(56.0))
            .flex()
            .flex_row()
            .items_center()
            .child(chrome::drag_area(
                div().h_full().pl(px(PAD)).pr(theme::SPACE_4).flex().items_center().child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(theme::SPACE_2)
                        .child(div().text_size(theme::TITLE).font_weight(FontWeight::SEMIBOLD).child(t("История", "History")))
                        // The count in a badge centred on the title (on the baseline it sat low).
                        .child(div().h(px(22.0)).px(theme::SPACE_2).flex().items_center().rounded_full().bg(c(theme::SURFACE_2)).text_size(theme::FOOTNOTE).font_weight(FontWeight::MEDIUM).text_color(c(theme::INK_MUTED)).child(count.to_string())),
                ),
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(theme::SPACE_2)
                    .child(button("refresh", t("Обновить", "Refresh"), false, true).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx))))
                    .child(button("open-folder", t("Открыть папку", "Open folder"), false, true).on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(HistoryAction::OpenFolder)))),
            )
            .child(chrome::drag_area(div().flex_1().h_full()))
            .child(div().h_full().flex().items_start().child(chrome::caption_buttons(window)));

        let body = div().flex_1().min_h_0().flex().flex_col().px(px(PAD)).pb(px(PAD)).child(if count == 0 {
            div().text_color(c(theme::INK_MUTED)).child(t("Пока пусто — Ctrl+PrtSc снимет область", "Empty for now — Ctrl+PrtSc captures a region")).into_any_element()
        } else {
            list.into_any_element()
        });

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(c(theme::BG))
            .text_color(c(theme::INK))
            .font_family(theme::FONT)
            .text_size(theme::BODY)
            .child(header)
            .child(body)
            .children(self.context_menu(cx))
            .child(div().absolute().size_0().bg(ca(0x00000000)))
    }
}
