//! The annotation editor: document model, rendering and tools (this file is the
//! controller; the window is the gpui view in `views::editor`).

pub mod document;
pub mod effects;
pub mod freehand;
pub mod icons;
pub mod layers;
pub mod panels;
pub mod render;
pub(crate) mod saving;
pub mod sketch;
pub mod text;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use chrono::{DateTime, Local};
use emath::{Pos2, Rect, Vec2, pos2, vec2};
use image::RgbaImage;

use crate::config;
use crate::geom::IRect;
use crate::lang::t;
use crate::{history, output};
use document::{Document, FillMode, Handle, Kind, Look, PALETTE, Snapshot, Style, StylePreset, TextStyle, Tool, drag_box};
use icons::Icon;
use render::Canvas;

/// What the editor tells its window about, from any thread.
pub enum EditorEvent {
    Saved { revision: u64, sequence: u64, path: Option<PathBuf>, model_saved: bool, result: Result<(), String> },
    Uploaded(Result<crate::transfer::Completed, String>),
}

pub type Notify = Arc<dyn Fn(EditorEvent) + Send + Sync>;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PointerButton {
    Primary,
    Middle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CursorKind {
    Default,
    Grab,
    Grabbing,
    Crosshair,
    Text,
}

/// Tooltip as (russian, english).
pub type Tip = (&'static str, &'static str);

pub const TOOLS: &[(Tool, Icon, Tip)] = &[
    (Tool::Select, Icon::Select, ("выделение · v", "select · v")),
    (Tool::Pen, Icon::Pen, ("перо · p", "pen · p")),
    (Tool::Marker, Icon::Marker, ("маркер · h — обведи текст рамкой", "marker · h — box the text")),
    (Tool::Line, Icon::Line, ("линия · l", "line · l")),
    (Tool::Arrow, Icon::Arrow, ("стрелка · a — потяни середину, чтобы изогнуть", "arrow · a — drag the middle to bend it")),
    (Tool::Rect, Icon::Rect, ("прямоугольник · r", "rectangle · r")),
    (Tool::Ellipse, Icon::Ellipse, ("эллипс · e", "ellipse · e")),
    (Tool::Text, Icon::Text, ("текст · t", "text · t")),
    (Tool::Step, Icon::Step, ("номер · n", "step · n")),
    (Tool::Blur, Icon::Blur, ("размытие · b", "blur · b")),
    (Tool::Pixelate, Icon::Pixelate, ("пиксели · x", "pixelate · x")),
    (Tool::Spotlight, Icon::Spotlight, ("прожектор · s", "spotlight · s")),
    (Tool::Crop, Icon::Crop, ("обрезка · c", "crop · c")),
];

/// Tools of a board: no base picture, so no pixel effects and no crop.
pub const BOARD_TOOLS: &[(Tool, Icon, Tip)] = &[
    (Tool::Select, Icon::Select, ("выделение · v — двигай и тяни картинки за углы", "select · v — move pictures and drag their corners")),
    (Tool::Pen, Icon::Pen, ("перо · p", "pen · p")),
    (Tool::Marker, Icon::Marker, ("маркер · h — обведи текст рамкой", "marker · h — box the text")),
    (Tool::Line, Icon::Line, ("линия · l", "line · l")),
    (Tool::Arrow, Icon::Arrow, ("стрелка · a — потяни середину, чтобы изогнуть", "arrow · a — drag the middle to bend it")),
    (Tool::Rect, Icon::Rect, ("прямоугольник · r", "rectangle · r")),
    (Tool::Ellipse, Icon::Ellipse, ("эллипс · e", "ellipse · e")),
    (Tool::Text, Icon::Text, ("текст · t", "text · t")),
    (Tool::Step, Icon::Step, ("номер · n", "step · n")),
];

/// Grid step of an empty board, in board units.
pub const BOARD_GRID: f32 = 32.0;

/// Tools when drawing straight on the screen (no pixel effects, no crop).
pub const SCREEN_TOOLS: &[(Tool, Icon, Tip)] = &[
    (Tool::Select, Icon::Select, ("выделение · v", "select · v")),
    (Tool::Pen, Icon::Pen, ("перо · p", "pen · p")),
    (Tool::Marker, Icon::Marker, ("маркер · h — обведи текст рамкой", "marker · h — box the text")),
    (Tool::Line, Icon::Line, ("линия · l", "line · l")),
    (Tool::Arrow, Icon::Arrow, ("стрелка · a", "arrow · a")),
    (Tool::Rect, Icon::Rect, ("прямоугольник · r", "rectangle · r")),
    (Tool::Ellipse, Icon::Ellipse, ("эллипс · e", "ellipse · e")),
    (Tool::Text, Icon::Text, ("текст · t", "text · t")),
    (Tool::Step, Icon::Step, ("номер · n", "step · n")),
    (Tool::Spotlight, Icon::Spotlight, ("подсветка · s — выдели то, что должно быть ярким", "highlight · s — select what should stay bright")),
];

/// Default name of a board file (chrono format, without the extension).
pub const BOARD_NAME: &str = "snp_board_%Y-%m-%d_%H-%M-%S";
/// Name of a copy saved after a failed save (chrono format, no extension).
const RECOVERY_NAME: &str = "snp_recovered_%Y-%m-%d_%H-%M-%S";

/// Writes a project to `path`: a `.snapy` board, or the picture as saved
/// (with its layers beside it when `keep_layers`).
fn write_project(path: &std::path::Path, project: &history::Project, original: &Arc<RgbaImage>, keep_layers: bool) -> anyhow::Result<()> {
    if crate::board_file::is_board_file(path) {
        crate::board_file::save(path, project)?;
        history::remember_board(path);
        return Ok(());
    }
    let image = if project.document.board {
        render::export_board(&project.document, &mut Default::default())
    } else {
        render::export_picture(original, &project.document)
    }
    .ok_or_else(|| anyhow::anyhow!(t("Экспорт пуст или превышает 32 млн пикселей / 16384 px", "The export is empty or over 32 million pixels / 16384 px")))?;
    output::save_image(path, &image)?;
    // The layers go with the picture; a flat save makes old ones wrong.
    if keep_layers && !project.document.shapes.is_empty() {
        history::save_layers(path, project, original)?;
    } else if !project.document.board {
        history::drop_layers(path);
    }
    Ok(())
}

/// How much the screen is darkened in screen mode; spotlights cut bright holes in it.
const SCREEN_DIM: u8 = 90;

/// Drawing straight on the screen instead of in an editor window.
#[derive(Clone, Copy, Debug)]
pub struct ScreenMode {
    /// The desktop keeps moving under the drawings; otherwise it is a still frame.
    pub live: bool,
    /// Virtual desktop in screen coordinates: what the window covers.
    pub bounds: IRect,
    /// The drawing window, so captures can look under it.
    pub hwnd: isize,
    /// The window can be see-through (DX12); otherwise only a still frame works.
    pub can_live: bool,
}

/// Where the editor's content came from and where it goes.
pub struct Source {
    pub image: Arc<RgbaImage>,
    pub scale: f32,
    pub created: DateTime<Local>,
    /// File Ctrl+S overwrites (and that the history shows).
    pub output: Option<PathBuf>,
    /// Restored annotations when reopening from history.
    pub document: Option<Document>,
    pub screen: Option<ScreenMode>,
}

pub(crate) enum Drag {
    None,
    Create { id: u64, start: Pos2, before: Snapshot },
    Move { last: Pos2, before: Snapshot },
    Handle { id: u64, handle: Handle, before: Snapshot },
    Crop { start: Pos2, before: Snapshot },
    CropHandle { handle: u8, before: Snapshot },
    Pan { last: Pos2 },
}

pub(crate) struct TextEdit {
    pub id: u64,
    pub caret: usize,
    pub before: Snapshot,
}

pub(crate) struct View {
    /// Physical pixels per image pixel.
    pub zoom: f32,
    /// Image point shown at the canvas center.
    pub center: Pos2,
    pub fit: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Mapping {
    pub origin: Pos2,
    /// Points per image pixel.
    pub scale: f32,
}

impl Mapping {
    pub fn to_screen(&self, p: Pos2) -> Pos2 {
        self.origin + p.to_vec2() * self.scale
    }

    pub fn to_image(&self, p: Pos2) -> Pos2 {
        ((p - self.origin) / self.scale).to_pos2()
    }

    pub fn rect(&self, r: Rect) -> Rect {
        Rect::from_min_max(self.to_screen(r.min), self.to_screen(r.max))
    }
}

/// The board on screen as tiles of [`render::BOARD_TILE`] device pixels on a
/// grid fixed to the board at the current zoom: panning only renders the
/// tiles that come into view, an edit only the tiles it touches.
#[derive(Default)]
pub(crate) struct BoardView {
    pub images: render::ImageCache,
    /// `None` for a tile with nothing on it.
    pub tiles: HashMap<(i32, i32), Option<Arc<gpui::RenderImage>>>,
    /// Device pixels per board unit the tiles were rendered at.
    pub zoom: Option<f32>,
    /// Every shape as the tiles show it: id, fingerprint, shown, paint bounds.
    pub seen: Vec<(u64, u64, bool, IRect)>,
    pub grays: HashMap<u64, u8>,
    pub gray_cache: HashMap<u64, (u64, u8)>,
}

pub struct Editor {
    pub(crate) doc: Document,
    pub(crate) canvas: Canvas,
    pub(crate) original: Arc<RgbaImage>,
    created: DateTime<Local>,
    /// Keep a capture's layers in a hidden file beside it (settings).
    keep_layers: bool,
    /// The user chose not to save this board when closing it.
    pub discard: bool,
    /// Close the window once the save the user started on closing is done.
    pub close_after_save: bool,
    /// The editor's window (HWND), which owns its file dialogs; 0 until set.
    pub owner: isize,
    pub(crate) output: Option<PathBuf>,
    output_cfg: config::Output,
    pub(crate) saving: saving::Saving,
    pub(crate) undo: Vec<Snapshot>,
    pub(crate) redo: Vec<Snapshot>,
    pub(crate) tool: Tool,
    pub(crate) style: Style,
    pub(crate) selected: Option<u64>,
    /// More shapes picked with Ctrl+click; they move, restyle and delete with `selected`.
    pub(crate) group: Vec<u64>,
    pub(crate) drag: Drag,
    pub(crate) view: View,
    pub(crate) editing: Option<TextEdit>,
    pub(crate) space_down: bool,
    pub(crate) toast: Option<(String, Instant)>,
    jobs: Vec<Receiver<Result<String, String>>>,
    save_as_dialog: Option<Receiver<Option<PathBuf>>>,
    upload_cfg: config::Upload,
    notify: Notify,
    pub close_requested: bool,
    pub(crate) screen: Option<ScreenMode>,
    /// Board mode: what is on screen, rendered at screen resolution.
    pub(crate) board: Option<BoardView>,
    /// Which colour of a text the palette paints: 0 the main one, 1 the second
    /// (outline, or the letters of a label).
    pub(crate) color_slot: u8,
    pick_images: Option<Receiver<Vec<PathBuf>>>,
    /// Saved styles; `presets_changed` tells the app to store them.
    pub(crate) presets: Vec<StylePreset>,
    pub(crate) presets_changed: bool,
    pub(crate) preset_name: String,
    /// The document before the changes of an open batch (`begin_batch`).
    batch: Option<Snapshot>,
    /// The last save failed: the view offers «Сохранить как…» and «Повторить».
    pub(crate) save_error: Option<String>,
    /// The next save is made by `on_close` (it writes a recovery copy if it fails).
    closing: bool,
}

impl Editor {
    pub fn new(source: Source, output_cfg: config::Output, upload_cfg: config::Upload, editor_cfg: &config::Editor, notify: Notify) -> Self {
        let (look, presets, keep_layers) = (editor_cfg.look, editor_cfg.presets.clone(), editor_cfg.keep_layers);
        let (w, h) = (source.image.width(), source.image.height());
        let mut doc = source.document.unwrap_or_else(|| Document::new(w, h, source.scale));
        if source.screen.is_some() {
            doc.dim = SCREEN_DIM;
        }
        // The canvas reads the picture in place: one copy of it, not two.
        let original = source.image;
        let mut canvas = Canvas::new(original.clone());
        canvas.set_dim_apart(source.screen.is_some_and(|s| s.live));
        let center = doc.visible().to_rect().center();
        let board = doc.board.then(BoardView::default);
        // An empty board starts at 100% around the origin; a saved one shows all of it.
        let fit = !doc.board || !doc.shapes.is_empty();
        Self {
            doc,
            canvas,
            original,
            created: source.created,
            keep_layers,
            discard: false,
            close_after_save: false,
            owner: 0,
            output: source.output,
            output_cfg,
            saving: saving::Saving::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            tool: Tool::Pen,
            style: Style { look, ..Style::default() },
            selected: None,
            group: Vec::new(),
            drag: Drag::None,
            view: View { zoom: 1.0, center, fit },
            editing: None,
            space_down: false,
            toast: None,
            jobs: Vec::new(),
            save_as_dialog: None,
            upload_cfg,
            notify,
            close_requested: false,
            screen: source.screen,
            board,
            color_slot: 0,
            pick_images: None,
            presets,
            presets_changed: false,
            preset_name: String::new(),
            batch: None,
            save_error: None,
            closing: false,
        }
    }

    /// Puts pictures on the board around the middle of the view, a little
    /// offset from each other, and selects the last one.
    pub fn add_images(&mut self, images: Vec<RgbaImage>) {
        if !self.doc.board || images.is_empty() {
            return;
        }
        let before = self.doc.snapshot();
        // The first pictures of a board are shown whole.
        let fit = self.doc.shapes.is_empty();
        let mut at = self.view.center;
        let mut last = None;
        for image in images {
            // One image pixel per physical pixel at 100%, like a screenshot.
            let size = vec2(image.width() as f32, image.height() as f32);
            let asset = self.doc.assets.add(Arc::new(image));
            let rect = Rect::from_center_size(at, size);
            last = Some(self.doc.add(Kind::Image { rect, asset }, self.style));
            at += vec2(32.0, 32.0);
        }
        self.push_undo(before);
        self.select(last);
        self.set_tool(Tool::Select);
        self.view.fit |= fit;
    }

    /// Pictures from files; unreadable ones are reported in a toast.
    pub fn add_image_files(&mut self, paths: Vec<PathBuf>) {
        let mut images = Vec::new();
        let mut failed = 0;
        for path in paths {
            match image::open(&path) {
                Ok(img) => images.push(img.to_rgba8()),
                Err(err) => {
                    log::warn!("board: {}: {err}", path.display());
                    failed += 1;
                }
            }
        }
        if failed > 0 {
            self.toast(if images.is_empty() { t("Это не картинка", "This is not a picture") } else { t("Часть файлов — не картинки", "Some files are not pictures") });
        }
        self.add_images(images);
    }

    /// Ctrl+V on a board: a copied picture, or copied picture files.
    pub fn paste(&mut self) {
        if !self.doc.board || self.editing.is_some() {
            return;
        }
        let Ok(mut clipboard) = arboard::Clipboard::new() else { return };
        if let Ok(img) = clipboard.get_image()
            && let Some(image) = RgbaImage::from_raw(img.width as u32, img.height as u32, img.bytes.into_owned())
        {
            self.add_images(vec![image]);
            return;
        }
        if let Ok(files) = clipboard.get().file_list()
            && !files.is_empty()
        {
            self.add_image_files(files);
            return;
        }
        self.toast(t("В буфере нет картинки", "No picture on the clipboard"));
    }

    fn pick_image_files(&mut self) {
        if self.pick_images.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let owner = self.owner;
        std::thread::spawn(move || {
            let files = rfd::FileDialog::new()
                .set_parent(&crate::platform::Owner(owner))
                .add_filter(t("Картинки", "Pictures"), output::PICTURE_EXTENSIONS)
                .pick_files()
                .unwrap_or_default();
            let _ = tx.send(files);
        });
        self.pick_images = Some(rx);
    }

    pub fn needs_save(&self) -> bool { self.saving.dirty && self.screen.is_none() && !self.discard }

    /// A board with content that has no `.snapy` file yet: closing it asks first.
    pub fn unsaved_board(&self) -> bool {
        let has_file = self.saving.output.as_deref().or(self.output.as_deref()).is_some_and(crate::board_file::is_board_file);
        self.doc.board && self.saving.dirty && !has_file && !self.discard && self.doc.content_bounds().is_some()
    }

    /// Live / frozen choice when drawing on the screen.
    pub fn screen_live(&self) -> Option<bool> {
        self.screen.map(|s| s.live)
    }

    fn tools(&self) -> &'static [(Tool, Icon, Tip)] {
        if self.doc.board {
            BOARD_TOOLS
        } else if self.screen.is_some() {
            SCREEN_TOOLS
        } else {
            TOOLS
        }
    }

    /// Switches between drawing over the live desktop and over a still frame of it.
    fn set_live(&mut self, live: bool) {
        let Some(screen) = &mut self.screen else { return };
        if screen.live == live || (live && !screen.can_live) {
            return;
        }
        let image = if live {
            Some(RgbaImage::new(self.doc.width, self.doc.height))
        } else {
            match crate::platform::capture_under(screen.hwnd, screen.bounds) {
                Ok(shot) => Some(shot),
                Err(err) => {
                    log::error!("freezing the screen: {err:#}");
                    None
                }
            }
        };
        if let Some(image) = image {
            screen.live = live;
            let image = Arc::new(image);
            self.canvas.set_base(image.clone());
            self.canvas.set_dim_apart(live);
            if !live {
                self.original = image;
            }
        }
    }

    fn clear_all(&mut self) {
        self.commit_text();
        let before = self.doc.snapshot();
        self.doc.shapes.clear();
        self.select(None);
        self.push_undo(before);
    }

    // ---------------------------------------------------------------- history

    /// Changes until `end_batch` become one undo step (dragging a colour
    /// through the HSV field changes the shapes on every mouse move).
    pub(crate) fn begin_batch(&mut self) {
        if self.batch.is_none() {
            self.batch = Some(self.doc.snapshot());
        }
    }

    pub(crate) fn end_batch(&mut self) {
        if let Some(before) = self.batch.take() {
            self.push_undo(before);
        }
    }

    fn push_undo(&mut self, before: Snapshot) {
        if self.batch.is_some() {
            if before != self.doc.snapshot() {
                self.saving.changed();
            }
            return;
        }
        if before != self.doc.snapshot() {
            self.undo.push(before);
            if self.undo.len() > 100 { self.undo.remove(0); }
            self.redo.clear();
            let used = self.doc.shapes.iter().chain(self.undo.iter().flat_map(|s| s.shapes.iter())).filter_map(|s| match s.kind { Kind::Image { asset, .. } => Some(asset), _ => None }).collect();
            self.doc.assets.retain(&used);
            self.saving.changed();
        }
    }

    fn undo(&mut self) {
        self.commit_text();
        if let Some(snapshot) = self.undo.pop() {
            self.redo.push(self.doc.snapshot());
            self.doc.restore(snapshot);
            self.after_restore();
        }
    }

    fn redo(&mut self) {
        self.commit_text();
        if let Some(snapshot) = self.redo.pop() {
            self.undo.push(self.doc.snapshot());
            self.doc.restore(snapshot);
            self.after_restore();
        }
    }

    fn after_restore(&mut self) {
        self.saving.changed();
        if self.selected.is_some_and(|id| self.doc.get(id).is_none_or(|s| !self.doc.shown(s))) {
            self.select(None);
        }
    }

    fn select(&mut self, id: Option<u64>) {
        self.selected = id.filter(|id| self.doc.get(*id).is_some_and(|s| self.doc.shown(s)));
        self.group.clear();
    }

    /// The selected shape and the ones picked along with it.
    fn selection(&self) -> Vec<u64> {
        self.selected.into_iter().chain(self.group.iter().copied()).filter(|id| self.doc.get(*id).is_some_and(|s| self.doc.shown(s))).collect()
    }

    fn is_selected(&self, id: u64) -> bool {
        self.selected == Some(id) || self.group.contains(&id)
    }

    /// Ctrl+click: adds the shape to the selection, or takes it out.
    fn toggle_selected(&mut self, id: u64) {
        if self.doc.get(id).is_none_or(|s| !self.doc.shown(s)) { return; }
        if self.selected == Some(id) {
            self.selected = self.group.pop();
        } else if let Some(i) = self.group.iter().position(|g| *g == id) {
            self.group.remove(i);
        } else if self.selected.is_none() {
            self.selected = Some(id);
        } else {
            self.group.push(id);
        }
    }

    fn select_all(&mut self) {
        self.set_tool(Tool::Select);
        let mut ids = self.doc.shapes.iter().filter(|s| self.doc.shown(s)).map(|s| s.id);
        self.selected = ids.next();
        self.group = ids.collect();
    }

    fn modify_selected(&mut self, f: impl Fn(&mut document::Shape)) {
        let ids = self.selection();
        if ids.is_empty() {
            return;
        }
        let before = self.doc.snapshot();
        for id in ids {
            if let Some(shape) = self.doc.get_mut(id) {
                f(shape);
            }
        }
        self.push_undo(before);
    }

    fn delete_selected(&mut self) {
        let ids = self.selection();
        if ids.is_empty() {
            return;
        }
        let before = self.doc.snapshot();
        for id in ids {
            self.doc.remove(id);
        }
        self.select(None);
        self.push_undo(before);
    }

    // ---------------------------------------------------------------- style

    fn set_tool(&mut self, tool: Tool) {
        self.commit_text();
        self.tool = tool;
        if tool != Tool::Select {
            self.select(None);
        }
    }

    fn set_color(&mut self, color: [u8; 4]) {
        if self.paints_second_color() {
            self.style.color2 = Some(color);
            self.modify_selected(|s| {
                if matches!(s.kind, Kind::Text { .. }) {
                    s.style.color2 = Some(color);
                }
            });
            return;
        }
        self.style.color = color;
        self.modify_selected(|s| s.style.color = color);
    }

    /// The palette is set to the outline / label letters of a text.
    fn paints_second_color(&self) -> bool {
        self.color_slot == 1 && self.style_target() == Some(Tool::Text) && self.text_style() != TextStyle::Plain
    }

    /// Style of the selected text, or the one new texts get.
    fn text_style(&self) -> TextStyle {
        self.selected.and_then(|id| self.doc.get(id)).filter(|s| matches!(s.kind, Kind::Text { .. })).map_or(self.style.text, |s| s.style.text)
    }

    /// The colour the palette shows as picked.
    fn shown_color(&self) -> [u8; 4] {
        let style = self.selected.and_then(|id| self.doc.get(id)).map_or(self.style, |s| s.style);
        if self.paints_second_color() { style.second_color() } else { style.color }
    }

    fn set_size(&mut self, size: u8) {
        self.style.size = size.clamp(1, 5);
        self.style.font_px = 0;
        let size = self.style.size;
        self.modify_selected(|s| {
            s.style.size = size;
            s.style.font_px = 0;
        });
    }

    fn set_font_px(&mut self, px: u16) {
        let px = px.clamp(*document::FONT_PX.start(), *document::FONT_PX.end());
        self.style.font_px = px;
        self.modify_selected(|s| {
            if matches!(s.kind, Kind::Text { .. }) {
                s.style.font_px = px;
            }
        });
    }

    fn set_fill(&mut self, fill: FillMode) {
        self.style.fill = fill;
        self.modify_selected(|s| s.style.fill = fill);
    }

    fn set_look(&mut self, look: Look) {
        self.style.look = look;
        self.modify_selected(|s| s.style.look = look);
    }

    fn set_font(&mut self, font: Option<text::FontFile>) {
        self.style.font = font;
        self.modify_selected(|s| {
            if matches!(s.kind, Kind::Text { .. }) {
                s.style.font = font;
            }
        });
    }

    /// The style the controls show: the selected shape's, or the one new shapes get.
    fn current_style(&self) -> Style {
        self.selected.and_then(|id| self.doc.get(id)).map_or(self.style, |s| s.style)
    }

    fn apply_preset(&mut self, style: Style) {
        self.style = style;
        self.modify_selected(|s| s.style = style);
    }

    fn save_preset(&mut self) {
        let name = self.preset_name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        let style = self.current_style();
        // The same name overwrites: re-saving is how a style is changed.
        match self.presets.iter_mut().find(|p| p.name == name) {
            Some(preset) => preset.style = style,
            None => self.presets.push(StylePreset { name, style }),
        }
        self.preset_name.clear();
        self.presets_changed = true;
    }

    fn set_text_style(&mut self, text: TextStyle) {
        self.style.text = text;
        self.modify_selected(|s| s.style.text = text);
    }

    /// Kind of shape the style controls currently affect.
    fn style_target(&self) -> Option<Tool> {
        if let Some(shape) = self.selected.and_then(|id| self.doc.get(id)) {
            return Some(match shape.kind {
                Kind::Rect(_) => Tool::Rect,
                Kind::Ellipse(_) => Tool::Ellipse,
                Kind::Text { .. } => Tool::Text,
                _ => Tool::Select,
            });
        }
        Some(self.tool)
    }

    // ---------------------------------------------------------------- output

    fn render_output(&mut self) -> Option<RgbaImage> {
        if let Some(screen) = self.screen
            && screen.live
        {
            // Grab the desktop under the window and draw on it.
            let shot = match crate::platform::capture_under(screen.hwnd, screen.bounds) {
                Ok(shot) => shot,
                Err(e) => { self.toast = Some((tr!("Не удалось снять экран: {e:#}", "Couldn't capture the screen: {e:#}"), Instant::now())); return None; }
            };
            let shot = Arc::new(shot);
            let image = render::export_picture(&shot, &self.doc);
            self.original = shot;
            return image;
        }
        if let Some(board) = &mut self.board {
            let image = render::export_board(&self.doc, &mut board.images);
            if image.is_none() {
                self.toast = Some((t("Экспорт пуст или превышает 32 млн пикселей / 16384 px", "The export is empty or over 32 million pixels / 16384 px").into(), Instant::now()));
            }
            return image;
        }
        self.canvas.export(&self.doc)
    }

    pub(crate) fn toast(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
    }

    /// The picture as it would be saved, for a pin.
    pub(crate) fn picture_for_pin(&mut self) -> Option<RgbaImage> {
        self.commit_text();
        self.render_output()
    }

    pub(crate) fn copy(&mut self) {
        self.commit_text();
        let Some(image) = self.render_output() else { return };
        let (tx, rx) = channel();
        let ticket = output::clipboard_request();
        crate::jobs::disk(move || {
            let result = output::clipboard_write(ticket, || output::copy_image(&image))
                .map(|copied| if copied { t("Скопировано", "Copied") } else { t("Уже есть более новое копирование", "A newer copy is already there") }.to_string())
                .map_err(|e| tr!("Не удалось скопировать — {e}", "Couldn't copy — {e}"));
            let _ = tx.send(result);
        });
        self.jobs.push(rx);
        self.toast(t("Копирую…", "Copying…"));
    }

    /// Uploads the rendered image and puts the link on the clipboard.
    pub(crate) fn upload(&mut self) {
        self.commit_text();
        let Some(image) = self.render_output() else { return };
        let name = match self.output.as_ref().and_then(|p| p.file_stem()) {
            Some(stem) => format!("{}.png", stem.to_string_lossy()),
            None => format!("{}.png", output::file_stem(&self.output_cfg, self.created)),
        };
        match crate::transfer::submit(self.upload_cfg.uploader.clone(), name, crate::transfer::Data::Image(Arc::new(image)), { let notify = self.notify.clone(); move |r| notify(EditorEvent::Uploaded(r)) }) {
            Ok(()) => self.toast(t("Загружаю…", "Uploading…")),
            Err(e) => self.toast(tr!("Не загрузилось: {e:#}", "Upload failed: {e:#}")),
        }
    }

    /// Copies the text of the picture (OCR, in the background): a selected
    /// picture of a board, else everything as it would be saved.
    pub(crate) fn copy_text(&mut self) {
        self.commit_text();
        let picked = self.selected.and_then(|id| self.doc.shapes.iter().find(|s| s.id == id)).and_then(|s| match s.kind {
            Kind::Image { asset, .. } => self.doc.assets.get(asset).cloned(),
            _ => None,
        });
        let image = match picked {
            Some(image) => image,
            None => match self.render_output() {
                Some(image) => Arc::new(image),
                None => return,
            },
        };
        let ticket = output::clipboard_request();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let result = crate::ocr::text(&image).map_err(|e| format!("{e:#}")).and_then(|text| {
                if text.trim().is_empty() {
                    return Err(t("Текст не найден", "No text found").to_string());
                }
                output::clipboard_write(ticket, || output::copy_text(&text)).map_err(|e| format!("{e:#}"))?;
                let preview: String = text.lines().next().unwrap_or_default().chars().take(60).collect();
                Ok(tr!("Текст скопирован: {preview}", "Text copied: {preview}"))
            });
            let _ = tx.send(result);
        });
        self.jobs.push(rx);
        self.toast(t("Читаю текст…", "Reading the text…"));
    }

    pub fn config_changed(&mut self, output: &config::Output, upload: &config::Upload, editor: &config::Editor) {
        self.output_cfg = output.clone();
        self.upload_cfg = upload.clone();
        self.keep_layers = editor.keep_layers;
        if !self.presets_changed {
            self.presets = editor.presets.clone();
        }
    }

    /// Styles saved or removed since the last call, for the app to store.
    pub fn take_presets(&mut self) -> Option<Vec<StylePreset>> {
        std::mem::take(&mut self.presets_changed).then(|| self.presets.clone())
    }

    pub fn save_finished(&mut self, revision: u64, sequence: u64, path: Option<PathBuf>, model_saved: bool, result: &Result<(), String>) {
        let current = self.saving.finish(revision, sequence, model_saved);
        if result.is_ok() && path.is_some() { self.output = path; }
        else if result.is_err() && current && path.is_some() { self.saving.output = path; }
        self.toast = Some((result.as_ref().map(|_| t("Сохранено", "Saved").to_string()).unwrap_or_else(|e| e.clone()), Instant::now()));
        // A failure stays on screen with a way out (see `retry_save`); the
        // newest save decides.
        if current || result.is_ok() {
            self.save_error = result.as_ref().err().cloned();
        }
        if self.close_after_save && result.is_ok() && !self.saving.dirty {
            self.close_after_save = false;
            self.close_requested = true;
        }
    }

    /// Queue model and pixels together; only completion acknowledges a save.
    fn save_to(&mut self, path: Option<PathBuf>) {
        self.on_release();
        self.commit_text();
        let path = path.filter(|p| !self.doc.board || self.doc.content_bounds().is_some() || crate::board_file::is_board_file(p));
        if let Some(screen) = self.screen && screen.live {
            match crate::platform::capture_under(screen.hwnd, screen.bounds) {
                Ok(image) => self.original = Arc::new(image),
                Err(e) => { self.toast = Some((tr!("Не удалось снять экран: {e:#}", "Couldn't capture the screen: {e:#}"), Instant::now())); return; }
            }
        }
        let project = history::Project { created: self.created, output: path.clone().or(self.output.clone()), document: self.doc.clone() };
        let keep_layers = self.keep_layers && !self.doc.board;
        let original = self.original.clone();
        // A save made while the window closes has no one left to retry it: if
        // it fails, a copy goes to the captures folder instead.
        let recovery = std::mem::take(&mut self.closing).then(|| self.recovery_target());
        let (revision, sequence) = self.saving.begin(path.clone());
        let notify = self.notify.clone();
        crate::jobs::disk(move || {
            let mut model_saved = false;
            let mut result = (|| -> anyhow::Result<()> {
                let Some(path) = &path else { return Ok(()) };
                write_project(path, &project, &original, keep_layers)?;
                model_saved = true;
                Ok(())
            })().map_err(|e| tr!("Не удалось сохранить: {e:#}", "Couldn't save: {e:#}"));
            if let Err(e) = &result {
                log::error!("{e}");
                if let Some(path) = &path { output::discard_reserved(path); }
                if let Some(target) = recovery {
                    let copy = output::reserve_path(target).map_err(anyhow::Error::from).and_then(|copy| {
                        write_project(&copy, &project, &original, false).inspect_err(|_| output::discard_reserved(&copy)).map(|_| copy)
                    });
                    result = match copy {
                        Ok(copy) => {
                            model_saved = true;
                            log::info!("recovery copy {}", copy.display());
                            Err(tr!("{e}\nКопия сохранена: {}", "{e}\nA copy was saved: {}", copy.display()))
                        }
                        Err(err) => Err(tr!("{e}\nКопию сохранить тоже не удалось: {err:#}", "{e}\nThe copy could not be saved either: {err:#}")),
                    };
                }
            }
            notify(EditorEvent::Saved { revision, sequence, path, model_saved, result });
        });
    }

    /// Where a recovery copy goes: the captures folder, `snp_recovered_<time>`
    /// as a picture, or a `.snapy` for a board.
    fn recovery_target(&self) -> PathBuf {
        let now = Local::now();
        let dir = output::capture_path(&self.output_cfg, now).parent().map(|p| p.to_path_buf()).unwrap_or(self.output_cfg.folder.clone());
        let ext = if self.doc.board { crate::board_file::EXTENSION } else { "png" };
        dir.join(format!("{}.{ext}", now.format(RECOVERY_NAME)))
    }

    /// Saves a copy to the captures folder (`recovery_target`): quitting after
    /// a failed save keeps the work there instead of refusing to quit.
    pub(crate) fn save_recovery(&mut self) {
        match output::reserve_path(self.recovery_target()) {
            Ok(path) => self.save_to(Some(path)),
            Err(e) => log::error!("recovery copy: {e:#}"),
        }
    }

    /// The bar after a failed save: try the same place again.
    pub(crate) fn retry_save(&mut self) {
        self.save_error = None;
        self.save();
    }

    /// The bar after a failed save: pick another place.
    pub(crate) fn save_elsewhere(&mut self) {
        self.save_error = None;
        self.save_as();
    }

    pub(crate) fn save(&mut self) {
        let path = self.saving.output.clone().or(self.output.clone());
        if self.doc.board && self.doc.content_bounds().is_none() && !path.as_deref().is_some_and(crate::board_file::is_board_file) {
            self.toast(t("Доска пуста — сохранять нечего", "The board is empty — nothing to save"));
            return;
        }
        if let Some(path) = path { self.save_to(Some(path)); }
        // A board asks where and how: a .snapy board to keep working on, or a picture.
        else if self.doc.board { self.save_as(); return; }
        else if self.screen.is_some() {
            match output::reserve_path(output::capture_path(&self.output_cfg, Local::now())) {
                Ok(path) => self.save_to(Some(path)),
                Err(e) => { self.toast(tr!("Не удалось создать файл: {e:#}", "Couldn't create the file: {e:#}")); return; }
            }
        } else { self.save_as(); return; }
        self.toast(t("Сохраняю…", "Saving…"));
    }

    fn save_as(&mut self) {
        if self.save_as_dialog.is_some() {
            return;
        }
        let board = self.doc.board;
        let name = self.output.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned())
            .or_else(|| board.then(|| format!("{}.{}", Local::now().format(BOARD_NAME), crate::board_file::EXTENSION)));
        let dir = self.output.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or(self.output_cfg.folder.clone());
        let (tx, rx) = channel();
        let owner = self.owner;
        let board_filter = t("Доска Snapy — продолжить потом", "Snapy board — keep working later");
        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new().set_parent(&crate::platform::Owner(owner));
            if board {
                dialog = dialog.add_filter(board_filter, &[crate::board_file::EXTENSION]);
            }
            dialog = dialog
                .add_filter("png", &["png"])
                .add_filter("jpeg", &["jpg", "jpeg"])
                .set_directory(dir);
            if let Some(name) = name {
                dialog = dialog.set_file_name(name);
            }
            let _ = tx.send(dialog.save_file());
        });
        self.save_as_dialog = Some(rx);
    }

    /// Called when the window closes: never lose annotations. Screen drawings
    /// are throwaway unless saved explicitly; a board without a file was asked
    /// about (see `unsaved_board`), so one still here when quitting is kept in
    /// the captures folder.
    pub fn on_close(&mut self) {
        self.on_release();
        self.commit_text();
        if !self.saving.dirty || self.screen.is_some() || self.discard || self.saving.current_pending() {
            return;
        }
        let path = self.saving.output.clone().or(self.output.clone());
        let path = match path {
            Some(path) => path,
            None if self.doc.board && self.doc.content_bounds().is_none() => return,
            None => {
                let target = if self.doc.board {
                    let dir = output::capture_path(&self.output_cfg, Local::now()).parent().map(|p| p.to_path_buf()).unwrap_or(self.output_cfg.folder.clone());
                    dir.join(format!("{}.{}", Local::now().format(BOARD_NAME), crate::board_file::EXTENSION))
                } else {
                    output::capture_path(&self.output_cfg, Local::now())
                };
                match output::reserve_path(target) {
                    Ok(path) => path,
                    Err(e) => return log::error!("saving on close: {e:#}"),
                }
            }
        };
        self.closing = true;
        self.save_to(Some(path));
    }

    pub fn poll_jobs(&mut self) {
        let mut messages = Vec::new();
        self.jobs.retain(|rx| match rx.try_recv() {
            Ok(result) => {
                messages.push(result.unwrap_or_else(|e| e));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(_) => false,
        });
        for message in messages {
            self.toast(message);
        }
        if let Some(rx) = &self.pick_images
            && let Ok(files) = rx.try_recv()
        {
            self.pick_images = None;
            self.add_image_files(files);
        }
        if let Some(rx) = &self.save_as_dialog {
            match rx.try_recv() {
                Ok(Some(mut path)) => {
                    self.save_as_dialog = None;
                    // "доска … в 22.50.12" looks like it has an extension: make sure it has a real one.
                    let known = path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["png", "jpg", "jpeg", crate::board_file::EXTENSION].contains(&e.to_ascii_lowercase().as_str()));
                    if !known {
                        let ext = if self.doc.board { crate::board_file::EXTENSION } else { "png" };
                        path = PathBuf::from(format!("{}.{ext}", path.display()));
                    }
                    self.save_to(Some(path));
                    self.toast(t("Сохраняю…", "Saving…"));
                }
                Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.save_as_dialog = None;
                    self.close_after_save = false;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    // ---------------------------------------------------------------- text editing

    fn start_editing(&mut self, id: u64, before: Snapshot) {
        let caret = match self.doc.get(id).map(|s| &s.kind) {
            Some(Kind::Text { text, .. }) => text.chars().count(),
            _ => return,
        };
        self.select(Some(id));
        self.editing = Some(TextEdit { id, caret, before });
    }

    fn commit_text(&mut self) {
        let Some(edit) = self.editing.take() else { return };
        let empty = matches!(self.doc.get(edit.id).map(|s| &s.kind), Some(Kind::Text { text, .. }) if text.trim().is_empty());
        if empty {
            self.doc.remove(edit.id);
            if self.selected == Some(edit.id) {
                self.select(None);
            }
        }
        self.push_undo(edit.before);
    }

    /// Typed or pasted characters go into the text being edited.
    pub(crate) fn type_text(&mut self, typed: &str) {
        let Some(edit) = &mut self.editing else { return };
        let Some(Kind::Text { text, .. }) = self.doc.get_mut(edit.id).map(|s| &mut s.kind) else {
            self.editing = None;
            return;
        };
        let clean: String = typed.chars().filter(|c| !c.is_control() || *c == '\n').collect();
        let at = text.char_indices().nth(edit.caret).map_or(text.len(), |(b, _)| b);
        text.insert_str(at, &clean);
        edit.caret += clean.chars().count();
    }

    /// Editing keys of the text being edited (`key` is gpui's key name).
    pub(crate) fn edit_key(&mut self, key: &str, mods: Mods) {
        let Some(edit) = &mut self.editing else { return };
        let Some(Kind::Text { text, .. }) = self.doc.get_mut(edit.id).map(|s| &mut s.kind) else {
            self.editing = None;
            return;
        };
        let byte_at = |text: &str, caret: usize| text.char_indices().nth(caret).map_or(text.len(), |(b, _)| b);
        let mut commit = false;
        match key {
            "enter" if mods.ctrl => commit = true,
            "enter" => {
                let at = byte_at(text, edit.caret);
                text.insert(at, '\n');
                edit.caret += 1;
            }
            "escape" => commit = true,
            "backspace" if edit.caret > 0 => {
                let mut start = edit.caret - 1;
                if mods.ctrl {
                    let chars: Vec<char> = text.chars().collect();
                    while start > 0 && chars[start - 1].is_whitespace() {
                        start -= 1;
                    }
                    while start > 0 && !chars[start - 1].is_whitespace() {
                        start -= 1;
                    }
                }
                let (a, b) = (byte_at(text, start), byte_at(text, edit.caret));
                text.replace_range(a..b, "");
                edit.caret = start;
            }
            "delete" if edit.caret < text.chars().count() => {
                let (a, b) = (byte_at(text, edit.caret), byte_at(text, edit.caret + 1));
                text.replace_range(a..b, "");
            }
            "left" => edit.caret = edit.caret.saturating_sub(1),
            "right" => edit.caret = (edit.caret + 1).min(text.chars().count()),
            "home" => {
                let chars: Vec<char> = text.chars().collect();
                while edit.caret > 0 && chars[edit.caret - 1] != '\n' {
                    edit.caret -= 1;
                }
            }
            "end" => {
                let chars: Vec<char> = text.chars().collect();
                while edit.caret < chars.len() && chars[edit.caret] != '\n' {
                    edit.caret += 1;
                }
            }
            _ => {}
        }
        if commit {
            self.commit_text();
        }
    }

    // ---------------------------------------------------------------- pointer

    fn tolerance(&self, map: &Mapping) -> f32 {
        6.0 / map.scale
    }

    fn handle_at(&self, p: Pos2, map: &Mapping) -> Option<(u64, Handle)> {
        // Handles reshape one shape; a group only moves.
        if !self.group.is_empty() {
            return None;
        }
        let id = self.selected?;
        let shape = self.doc.get(id)?;
        let tol = 7.0 / map.scale;
        shape.handles(self.doc.scale).into_iter().find(|(_, hp)| hp.distance(p) <= tol).map(|(h, _)| (id, h))
    }

    fn crop_handle_at(&self, p: Pos2, map: &Mapping) -> Option<u8> {
        let crop = self.doc.crop?.to_rect();
        let tol = 7.0 / map.scale;
        document::box_handles(crop).iter().position(|hp| hp.distance(p) <= tol).map(|i| i as u8)
    }

    fn on_press(&mut self, p: Pos2, map: &Mapping, additive: bool) {
        let tol = self.tolerance(map);
        if let Some(edit) = &self.editing {
            let id = edit.id;
            if self.doc.get(id).is_some_and(|s| s.hit(p, tol, self.doc.scale)) {
                // Clicking inside the text being edited keeps editing (caret to the end).
                let n = match self.doc.get(id).map(|s| &s.kind) {
                    Some(Kind::Text { text, .. }) => text.chars().count(),
                    _ => 0,
                };
                if let Some(edit) = &mut self.editing {
                    edit.caret = n;
                }
                return;
            }
            self.commit_text();
            if self.tool == Tool::Text {
                // A click outside only finishes typing.
                return;
            }
        }
        let before = self.doc.snapshot();

        if self.tool == Tool::Crop {
            self.drag = match self.crop_handle_at(p, map) {
                Some(handle) => Drag::CropHandle { handle, before },
                None => Drag::Crop { start: p, before },
            };
            return;
        }
        if let Some((id, handle)) = self.handle_at(p, map) {
            self.drag = Drag::Handle { id, handle, before };
            return;
        }

        let style = self.style;
        let kind = match self.tool {
            Tool::Select => {
                let hit = self.doc.hit(p, tol);
                if additive {
                    if let Some(id) = hit {
                        self.toggle_selected(id);
                    }
                } else if !hit.is_some_and(|id| self.is_selected(id)) {
                    // A click on a picked shape keeps the group, so the group can be dragged.
                    self.select(hit);
                }
                if hit.is_some_and(|id| self.is_selected(id)) {
                    self.drag = Drag::Move { last: p, before };
                }
                return;
            }
            Tool::Text => {
                if let Some(id) = self.doc.hit(p, tol).filter(|id| matches!(self.doc.get(*id).map(|s| &s.kind), Some(Kind::Text { .. }))) {
                    self.start_editing(id, before);
                    return;
                }
                let line = text::layout("", style.font_em(self.doc.scale), style.fonts()).line_height;
                let id = self.doc.add(Kind::Text { pos: p - vec2(0.0, line / 2.0), text: String::new() }, style);
                self.start_editing(id, before);
                return;
            }
            Tool::Pen => Kind::Pen(vec![p]),
            Tool::Marker => Kind::Marker(Rect::from_two_pos(p, p)),
            Tool::Line => Kind::Line { a: p, b: p, bend: None },
            Tool::Arrow => Kind::Arrow { a: p, b: p, bend: None },
            Tool::Rect => Kind::Rect(Rect::from_two_pos(p, p)),
            Tool::Ellipse => Kind::Ellipse(Rect::from_two_pos(p, p)),
            Tool::Blur => Kind::Blur(Rect::from_two_pos(p, p)),
            Tool::Pixelate => Kind::Pixelate(Rect::from_two_pos(p, p)),
            Tool::Spotlight => Kind::Spotlight(Rect::from_two_pos(p, p)),
            Tool::Step => Kind::Step { center: p, n: self.doc.next_step() },
            Tool::Crop => unreachable!("handled above"),
        };
        let id = self.doc.add(kind, style);
        self.select(Some(id));
        self.drag = Drag::Create { id, start: p, before };
    }

    fn on_move(&mut self, p: Pos2, shift: bool) {
        let bounds = self.doc.bounds();
        let scale = self.doc.scale;
        match &mut self.drag {
            Drag::Create { id, start, .. } => {
                let start = *start;
                let Some(shape) = self.doc.get_mut(*id) else { return };
                match &mut shape.kind {
                    Kind::Pen(points) => {
                        if points.last().is_none_or(|l| l.distance(p) > 0.4) {
                            points.push(p);
                        }
                    }
                    Kind::Highlighter(_) => {}
                    Kind::Line { b, .. } | Kind::Arrow { b, .. } => *b = if shift { snap_angle(start, p) } else { p },
                    Kind::Rect(r) | Kind::Ellipse(r) | Kind::Blur(r) | Kind::Pixelate(r) | Kind::Spotlight(r) => {
                        *r = Rect::from_two_pos(start, if shift { square(start, p) } else { p });
                    }
                    Kind::Marker(r) => {
                        *r = Rect::from_two_pos(start, p);
                    }
                    Kind::Step { center, .. } => *center = p,
                    Kind::Text { .. } | Kind::Image { .. } => {}
                }
            }
            Drag::Move { last, .. } => {
                let d = p - *last;
                *last = p;
                for id in self.selected.into_iter().chain(self.group.iter().copied()) {
                    if let Some(shape) = self.doc.get_mut(id) {
                        shape.translate(d);
                    }
                }
            }
            Drag::Handle { id, handle, .. } => {
                let handle = *handle;
                if let Some(shape) = self.doc.get_mut(*id) {
                    shape.drag_handle(handle, p, scale);
                }
            }
            Drag::Crop { start, .. } => {
                let r = Rect::from_two_pos(*start, p);
                self.doc.crop = Some(IRect::covering(r).intersect(&bounds));
            }
            Drag::CropHandle { handle, .. } => {
                if let Some(crop) = self.doc.crop {
                    let r = drag_box(crop.to_rect(), *handle, p);
                    self.doc.crop = Some(IRect::covering(r).intersect(&bounds));
                }
            }
            Drag::Pan { .. } | Drag::None => {}
        }
    }

    fn on_release(&mut self) {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Create { id, before, .. } => {
                if self.doc.get(id).is_some_and(|s| s.is_degenerate(self.doc.scale)) {
                    self.doc.remove(id);
                    self.select(None);
                } else {
                    // Keep adjustable shapes selected; freehand strokes and steps need no handles.
                    self.select(self.doc.get(id).filter(|s| !s.handles(self.doc.scale).is_empty()).map(|s| s.id));
                }
                self.push_undo(before);
            }
            Drag::Move { before, .. } | Drag::Handle { before, .. } => self.push_undo(before),
            Drag::Crop { before, .. } | Drag::CropHandle { before, .. } => {
                if self.doc.crop.is_some_and(|c| c.width() < 4 || c.height() < 4) {
                    self.doc.crop = before.crop;
                }
                if self.doc.crop == Some(self.doc.bounds()) {
                    self.doc.crop = None;
                }
                self.push_undo(before);
            }
            Drag::Pan { .. } | Drag::None => {}
        }
    }

    fn zoom_to(&mut self, zoom: f32, anchor: Option<(Pos2, Mapping, Pos2)>) {
        let zoom = zoom.clamp(0.05, 32.0);
        if let Some((screen, map, canvas_center)) = anchor {
            let q = map.to_image(screen);
            let new_scale = map.scale * zoom / self.view.zoom;
            self.view.center = q - (screen - canvas_center) / new_scale;
        }
        self.view.zoom = zoom;
        self.view.fit = false;
    }

    fn zoom_by(&mut self, factor: f32, anchor: Option<(Pos2, Mapping, Pos2)>) {
        self.zoom_to(self.view.zoom * factor, anchor);
    }

    /// Part of the window the image is fitted into (clear of the floating chrome).
    fn fit_rect(area: Rect) -> Rect {
        Rect::from_min_max(area.min + vec2(CHROME_LEFT, CHROME_TOP), area.max - vec2(CHROME_RIGHT, CHROME_BOTTOM))
    }

    fn mapping(&mut self, area: Rect, ppp: f32) -> Mapping {
        if self.screen.is_some() {
            // The window is the desktop: one image pixel per physical pixel.
            self.view.zoom = 1.0;
            return Mapping { origin: area.min, scale: 1.0 / ppp };
        }
        if self.doc.board {
            let fit = Self::fit_rect(area);
            if std::mem::take(&mut self.view.fit) {
                // One-off: show all content (an empty board stays where it is).
                if let Some(content) = self.doc.content_bounds() {
                    let avail = fit.size().max(Vec2::splat(16.0)) * ppp;
                    self.view.zoom = (avail.x / content.width() as f32).min(avail.y / content.height() as f32).clamp(0.05, 1.0);
                    self.view.center = content.to_rect().center();
                }
            }
            let scale = self.view.zoom / ppp;
            let origin = fit.center() - self.view.center.to_vec2() * scale;
            return Mapping { origin: pos2((origin.x * ppp).round() / ppp, (origin.y * ppp).round() / ppp), scale };
        }
        let shown = if self.tool == Tool::Crop { self.doc.bounds() } else { self.doc.visible() };
        let fit = Self::fit_rect(area);
        if self.view.fit {
            let avail = fit.size().max(Vec2::splat(16.0)) * ppp;
            self.view.zoom = (avail.x / shown.width() as f32).min(avail.y / shown.height() as f32).min(1.0);
            self.view.center = shown.to_rect().center();
        }
        let scale = self.view.zoom / ppp;
        let origin = fit.center() - self.view.center.to_vec2() * scale;
        // Snap to physical pixels so 100% zoom is perfectly crisp.
        let origin = pos2((origin.x * ppp).round() / ppp, (origin.y * ppp).round() / ppp);
        Mapping { origin, scale }
    }
}

const EDGE: f32 = 12.0;
const CHROME_LEFT: f32 = EDGE + 48.0 + 12.0;
const CHROME_TOP: f32 = EDGE + 48.0 + 16.0;
const CHROME_RIGHT: f32 = 20.0;
const CHROME_BOTTOM: f32 = EDGE + 32.0 + 12.0;

fn snap_angle(a: Pos2, p: Pos2) -> Pos2 {
    let d = p - a;
    let angle = d.y.atan2(d.x);
    let step = std::f32::consts::FRAC_PI_4;
    let snapped = (angle / step).round() * step;
    a + vec2(snapped.cos(), snapped.sin()) * d.length()
}

fn square(a: Pos2, p: Pos2) -> Pos2 {
    let d = p - a;
    let side = d.x.abs().max(d.y.abs());
    a + vec2(side.copysign(d.x), side.copysign(d.y))
}

// ---------------------------------------------------------------------------- input from the window

impl Editor {
    /// A key press. `key` is gpui's key name, `typed` what the key types (if anything).
    pub fn key_down(&mut self, key: &str, typed: Option<&str>, mods: Mods) {
        if key == "space" && self.editing.is_none() {
            self.space_down = true;
        }
        if self.editing.is_some() {
            if mods.ctrl && key == "v" {
                if let Ok(mut clipboard) = arboard::Clipboard::new()
                    && let Ok(text) = clipboard.get_text()
                {
                    self.type_text(&text);
                }
                return;
            }
            if mods.ctrl && matches!(key, "z" | "y" | "s" | "u" | "c" | "a") {
                // Shortcuts act on the document and end the text.
                self.shortcut(key, mods);
                return;
            }
            self.edit_key(key, mods);
            if !mods.ctrl && !mods.alt && let Some(typed) = typed {
                if !matches!(key, "enter" | "escape" | "backspace" | "delete" | "left" | "right" | "home" | "end" | "tab") {
                    self.type_text(typed);
                }
            }
            return;
        }
        if mods.ctrl {
            self.shortcut(key, mods);
            return;
        }
        if mods.alt {
            return;
        }
        let tool = match key {
            "v" => Some(Tool::Select),
            "p" => Some(Tool::Pen),
            "h" => Some(Tool::Marker),
            "l" => Some(Tool::Line),
            "a" => Some(Tool::Arrow),
            "r" => Some(Tool::Rect),
            "e" => Some(Tool::Ellipse),
            "t" => Some(Tool::Text),
            "n" => Some(Tool::Step),
            "b" => Some(Tool::Blur),
            "x" => Some(Tool::Pixelate),
            "s" => Some(Tool::Spotlight),
            "c" => Some(Tool::Crop),
            _ => None,
        };
        if let Some(tool) = tool
            && self.tools().iter().any(|(t, _, _)| *t == tool)
        {
            self.set_tool(tool);
            return;
        }
        if key == "f"
            && let Some(screen) = self.screen
        {
            self.set_live(!screen.live);
            return;
        }
        if let Some(i) = key.parse::<usize>().ok().and_then(|d| d.checked_sub(1)).filter(|i| *i < PALETTE.len()) {
            self.set_color(PALETTE[i]);
            return;
        }
        let nudge = if mods.shift { 10.0 } else { 1.0 };
        match key {
            "[" => self.set_size(self.style.size.saturating_sub(1)),
            "]" => self.set_size(self.style.size + 1),
            "delete" | "backspace" if self.selected.is_none() && self.screen.is_some() => self.clear_all(),
            "delete" | "backspace" => self.delete_selected(),
            "escape" => {
                if !matches!(self.drag, Drag::None) {
                    self.on_release();
                } else if self.selected.is_some() {
                    self.select(None);
                } else if self.screen.is_some() {
                    self.close_requested = true;
                }
            }
            "left" => self.modify_selected(|s| s.translate(vec2(-nudge, 0.0))),
            "right" => self.modify_selected(|s| s.translate(vec2(nudge, 0.0))),
            "up" => self.modify_selected(|s| s.translate(vec2(0.0, -nudge))),
            "down" => self.modify_selected(|s| s.translate(vec2(0.0, nudge))),
            _ => {}
        }
    }

    pub fn key_up(&mut self, key: &str) {
        if key == "space" {
            self.space_down = false;
        }
    }

    /// Ctrl+key.
    fn shortcut(&mut self, key: &str, mods: Mods) {
        match key {
            "z" if mods.shift => self.redo(),
            "z" => self.undo(),
            "y" => self.redo(),
            "a" if self.editing.is_none() => self.select_all(),
            "s" if mods.shift => self.save_as(),
            "s" => self.save(),
            "u" => self.upload(),
            "c" if mods.shift => self.copy_text(),
            "c" => self.copy(),
            "v" => self.paste(),
            "enter" => {
                self.copy();
                self.close_requested = true;
            }
            "0" | "1" | "=" | "+" | "-" if self.screen.is_some() => {}
            "0" => self.view.fit = true,
            "1" => self.zoom_to(1.0, None),
            "=" | "+" => self.zoom_by(1.25, None),
            "-" => self.zoom_by(0.8, None),
            _ => {}
        }
    }

    pub(crate) fn pointer_down(&mut self, pos: Pos2, area: Rect, ppp: f32, button: PointerButton, mods: Mods) {
        let map = self.mapping(area, ppp);
        let pan = button == PointerButton::Middle || (button == PointerButton::Primary && self.space_down);
        if pan {
            self.drag = Drag::Pan { last: pos };
        } else if button == PointerButton::Primary {
            self.on_press(map.to_image(pos), &map, mods.ctrl);
        }
    }

    pub(crate) fn pointer_move(&mut self, pos: Pos2, area: Rect, ppp: f32, mods: Mods) {
        let map = self.mapping(area, ppp);
        if let Drag::Pan { last } = &mut self.drag {
            let d = pos - *last;
            *last = pos;
            self.view.center -= d / map.scale;
            self.view.fit = false;
        } else {
            self.on_move(map.to_image(pos), mods.shift);
        }
    }

    pub(crate) fn pointer_up(&mut self) {
        if matches!(self.drag, Drag::Pan { .. }) {
            self.drag = Drag::None;
        } else {
            self.on_release();
        }
    }

    /// Double click with the select tool on a text starts editing it.
    pub(crate) fn double_click(&mut self, pos: Pos2, area: Rect, ppp: f32) {
        let map = self.mapping(area, ppp);
        if self.tool == Tool::Select
            && self.editing.is_none()
            && let Some(id) = self.doc.hit(map.to_image(pos), self.tolerance(&map))
            && matches!(self.doc.get(id).map(|s| &s.kind), Some(Kind::Text { .. }))
        {
            self.drag = Drag::None;
            let before = self.doc.snapshot();
            self.start_editing(id, before);
        }
    }

    /// Wheel: zoom with Ctrl (around the pointer), otherwise pan.
    pub(crate) fn scroll(&mut self, pos: Pos2, delta: Vec2, ctrl: bool, area: Rect, ppp: f32) {
        if self.screen.is_some() {
            return;
        }
        let map = self.mapping(area, ppp);
        if ctrl {
            let factor = (delta.y * 0.0025).exp();
            self.zoom_by(factor, Some((pos, map, Self::fit_rect(area).center())));
        } else if !self.view.fit {
            self.view.center -= delta / map.scale;
        }
    }

    pub(crate) fn cursor_at(&self, pos: Pos2, area: Rect, ppp: f32) -> CursorKind {
        let map = Mapping { ..self.peek_mapping(area, ppp) };
        let p = map.to_image(pos);
        let over_handle = self.handle_at(p, &map).is_some() || (self.tool == Tool::Crop && self.crop_handle_at(p, &map).is_some());
        if matches!(self.drag, Drag::Pan { .. }) || self.space_down {
            CursorKind::Grabbing
        } else if over_handle || matches!(self.drag, Drag::Handle { .. }) {
            CursorKind::Crosshair
        } else {
            match self.tool {
                Tool::Select if matches!(self.drag, Drag::Move { .. }) => CursorKind::Grabbing,
                Tool::Select if self.doc.hit(p, self.tolerance(&map)).is_some() => CursorKind::Grab,
                Tool::Select => CursorKind::Default,
                Tool::Text => CursorKind::Text,
                _ => CursorKind::Crosshair,
            }
        }
    }

    /// The mapping without the side effects of `mapping` (fit is not consumed).
    fn peek_mapping(&self, area: Rect, ppp: f32) -> Mapping {
        let mut copy = View { zoom: self.view.zoom, center: self.view.center, fit: self.view.fit };
        let _ = &mut copy;
        let fit = Self::fit_rect(area);
        let scale = self.view.zoom / ppp;
        let origin = fit.center() - self.view.center.to_vec2() * scale;
        Mapping { origin: pos2((origin.x * ppp).round() / ppp, (origin.y * ppp).round() / ppp), scale }
    }

    /// The current view mapping for painting.
    pub(crate) fn current_mapping(&mut self, area: Rect, ppp: f32) -> Mapping {
        self.mapping(area, ppp)
    }

    /// Something is in flight that the window must poll for.
    pub fn busy(&self) -> bool {
        !self.jobs.is_empty() || self.save_as_dialog.is_some() || self.pick_images.is_some() || self.toast.is_some() || self.editing.is_some()
    }

    pub(crate) fn toast_text(&mut self) -> Option<(String, f32)> {
        let (text, at) = self.toast.as_ref()?;
        let age = at.elapsed().as_secs_f32();
        if age > 2.2 {
            self.toast = None;
            return None;
        }
        Some((text.clone(), ((2.2 - age) / 0.3).clamp(0.0, 1.0)))
    }

    pub(crate) fn is_selected_pub(&self, id: u64) -> bool {
        self.is_selected(id)
    }

    pub(crate) fn select_only(&mut self, id: u64) {
        self.select(Some(id));
    }

    pub(crate) fn delete_selection(&mut self) {
        self.delete_selected();
    }

    pub(crate) fn selection_ids(&self) -> Vec<u64> {
        self.selection()
    }

    pub(crate) fn toggle_fit(&mut self) {
        if self.view.fit || (self.view.zoom - 1.0).abs() > 0.01 {
            self.zoom_to(1.0, None);
        } else {
            self.view.fit = true;
        }
    }

    /// Debug (`SNAPY_ZOOM`): show the picture at `zoom`, around its middle.
    pub(crate) fn set_zoom(&mut self, zoom: f32) {
        self.zoom_to(zoom, None);
    }

    pub(crate) fn zoom_to_actual(&mut self) {
        self.zoom_to(1.0, None);
    }

    pub(crate) fn tool_list(&self) -> &'static [(Tool, Icon, Tip)] {
        self.tools()
    }

    pub(crate) fn select_tool(&mut self, tool: Tool) {
        self.set_tool(tool);
    }

    pub(crate) fn apply_color(&mut self, color: [u8; 4]) {
        self.set_color(color);
    }

    pub(crate) fn apply_size(&mut self, size: u8) {
        self.set_size(size);
    }

    pub(crate) fn apply_fill(&mut self, fill: FillMode) {
        self.set_fill(fill);
    }

    pub(crate) fn apply_look(&mut self, look: Look) {
        self.set_look(look);
    }

    pub(crate) fn apply_text_style(&mut self, text: TextStyle) {
        self.set_text_style(text);
    }

    pub(crate) fn apply_font_px(&mut self, px: u16) {
        self.set_font_px(px);
    }

    pub(crate) fn apply_font(&mut self, font: Option<text::FontFile>) {
        self.set_font(font);
    }

    pub(crate) fn do_undo(&mut self) {
        self.undo();
    }

    pub(crate) fn do_redo(&mut self) {
        self.redo();
    }

    pub(crate) fn do_clear(&mut self) {
        self.clear_all();
    }

    pub(crate) fn do_save_as(&mut self) {
        self.save_as();
    }

    pub(crate) fn do_set_live(&mut self, live: bool) {
        self.set_live(live);
    }

    pub(crate) fn do_pick_images(&mut self) {
        self.pick_image_files();
    }

    pub(crate) fn do_reset_crop(&mut self) {
        let before = self.doc.snapshot();
        self.doc.crop = None;
        self.push_undo(before);
    }

    pub(crate) fn do_apply_preset(&mut self, style: Style) {
        self.apply_preset(style);
    }

    pub(crate) fn do_save_preset(&mut self) {
        self.save_preset();
    }

    pub(crate) fn shown(&self) -> [u8; 4] {
        self.shown_color()
    }

    pub(crate) fn style_now(&self) -> Style {
        self.current_style()
    }

    pub(crate) fn target(&self) -> Option<Tool> {
        self.style_target()
    }

    pub(crate) fn text_style_now(&self) -> TextStyle {
        self.text_style()
    }

    pub(crate) fn font_px_now(&self) -> u16 {
        self.selected.and_then(|id| self.doc.get(id)).map_or(self.style.font_px(), |s| s.style.font_px())
    }
}
