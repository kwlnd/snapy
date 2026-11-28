//! Toolbar icons: one line-icon family on a 24-unit grid. They are rasterized
//! with tiny-skia — round caps and joins, sized to the exact device pixels —
//! cached as white textures and tinted per state.
//!
//! Most shapes are Lucide icons (https://lucide.dev, ISC license; copyright Lucide
//! Contributors 2022, portions Cole Bemis 2013–2022 as part of Feather, MIT).

use super::document::FillMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Select,
    Pen,
    Marker,
    Line,
    Arrow,
    Rect,
    Ellipse,
    Text,
    Step,
    Blur,
    Pixelate,
    Spotlight,
    Crop,
    Undo,
    Redo,
    Save,
    Copy,
    Trash,
    Close,
    More,
    Upload,
    ImagePlus,
    Image,
    Folder,
    FolderPlus,
    Eye,
    EyeOff,
    ChevronRight,
    ChevronDown,
    Layers,
    Pause,
    Play,
    Stop,
    Sketch,
    Clean,
    Palette,
    Pipette,
    Fill(FillMode),
}

const FOLDER: &str = "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z";

enum Part {
    /// Outlined SVG path data.
    Line(&'static str),
    Circle(f32, f32, f32),
    Oval(f32, f32, f32, f32),
    /// x, y, w, h, corner radius.
    Box(f32, f32, f32, f32, f32),
    /// Filled shapes; the alpha is for tints.
    Dot(f32, f32, f32),
    FilledBox(f32, f32, f32, f32, f32, f32),
}

fn parts(icon: Icon) -> Vec<Part> {
    use Part::*;
    match icon {
        Icon::Select => vec![Line(
            "M4.037 4.688a.495.495 0 0 1 .651-.651l16 6.5a.5.5 0 0 1-.063.947l-6.124 1.58a2 2 0 0 0-1.438 1.435\
             l-1.579 6.126a.5.5 0 0 1-.947.063z",
        )],
        Icon::Pen => vec![
            Line(
                "M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622\
                 l4.353-1.32a2 2 0 0 0 .83-.497z",
            ),
            Line("m15 5 4 4"),
        ],
        Icon::Marker => vec![Line("m9 11-6 6v3h9l3-3"), Line("m22 12-4.6 4.6a2 2 0 0 1-2.8 0l-5.2-5.2a2 2 0 0 1 0-2.8L14 4")],
        Icon::Line => vec![Line("M4 20 20 4")],
        Icon::Arrow => vec![Line("M8 5h11v11"), Line("M5 19 19 5")],
        Icon::Rect => vec![Box(2.0, 5.0, 20.0, 14.0, 2.0)],
        Icon::Ellipse => vec![Oval(12.0, 12.0, 10.0, 7.5)],
        Icon::Text => vec![Line("M12 4v16"), Line("M4 7V5a1 1 0 0 1 1-1h14a1 1 0 0 1 1 1v2"), Line("M9 20h6")],
        Icon::Step => vec![Circle(12.0, 12.0, 10.0), Line("M10 9.5 12.5 7.5v9")],
        Icon::Blur => vec![Line(
            "M12 22a7 7 0 0 0 7-7c0-2-1-3.9-3-5.5s-3.5-4-4-6.5c-.5 2.5-2 4.9-4 6.5C6 11.1 5 13 5 15a7 7 0 0 0 7 7z",
        )],
        Icon::Pixelate => vec![Box(3.0, 3.0, 18.0, 18.0, 2.0), Line("M3 9h18"), Line("M3 15h18"), Line("M9 3v18"), Line("M15 3v18")],
        Icon::Spotlight => vec![
            Circle(12.0, 12.0, 4.0),
            Line("M12 2v2"),
            Line("M12 20v2"),
            Line("m4.93 4.93 1.41 1.41"),
            Line("m17.66 17.66 1.41 1.41"),
            Line("M2 12h2"),
            Line("M20 12h2"),
            Line("m6.34 17.66-1.41 1.41"),
            Line("m19.07 4.93-1.41 1.41"),
        ],
        Icon::Crop => vec![Line("M6 2v14a2 2 0 0 0 2 2h14"), Line("M18 22V8a2 2 0 0 0-2-2H2")],
        Icon::Undo => vec![Line("M9 14 4 9l5-5"), Line("M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11")],
        Icon::Redo => vec![Line("m15 14 5-5-5-5"), Line("M20 9H9.5A5.5 5.5 0 0 0 4 14.5A5.5 5.5 0 0 0 9.5 20H13")],
        Icon::Save => vec![Line("M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"), Line("m7 10 5 5 5-5"), Line("M12 15V3")],
        Icon::Upload => vec![Line("M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"), Line("m17 8-5-5-5 5"), Line("M12 3v12")],
        Icon::Image => vec![Box(3.0, 3.0, 18.0, 18.0, 2.0), Circle(9.0, 9.0, 2.0), Line("m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21")],
        Icon::Folder => vec![Line(FOLDER)],
        Icon::FolderPlus => vec![Line(FOLDER), Line("M12 10v6"), Line("M9 13h6")],
        Icon::Eye => vec![
            Line("M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"),
            Circle(12.0, 12.0, 3.0),
        ],
        Icon::EyeOff => vec![
            Line("M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49"),
            Line("M14.084 14.158a3 3 0 0 1-4.242-4.242"),
            Line("M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143"),
            Line("m2 2 20 20"),
        ],
        Icon::ChevronRight => vec![Line("m9 18 6-6-6-6")],
        Icon::ChevronDown => vec![Line("m6 9 6 6 6-6")],
        Icon::Layers => vec![
            Line("M12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83z"),
            Line("M2 12a1 1 0 0 0 .58.91l8.6 3.91a2 2 0 0 0 1.65 0l8.58-3.9A1 1 0 0 0 22 12"),
            Line("M2 17a1 1 0 0 0 .58.91l8.6 3.91a2 2 0 0 0 1.65 0l8.58-3.9A1 1 0 0 0 22 17"),
        ],
        Icon::ImagePlus => vec![
            Line("M16 5h6"),
            Line("M19 2v6"),
            Line("M21 11.5V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7.5"),
            Line("m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"),
            Circle(9.0, 9.0, 2.0),
        ],
        Icon::Copy => vec![Box(8.0, 8.0, 14.0, 14.0, 2.0), Line("M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2")],
        Icon::Trash => vec![
            Line("M3 6h18"),
            Line("M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"),
            Line("M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"),
            Line("M10 11v6"),
            Line("M14 11v6"),
        ],
        Icon::Close => vec![Line("M18 6 6 18"), Line("m6 6 12 12")],
        Icon::More => vec![Dot(5.0, 12.0, 1.6), Dot(12.0, 12.0, 1.6), Dot(19.0, 12.0, 1.6)],
        Icon::Pause => vec![Box(14.0, 4.0, 4.0, 16.0, 1.0), Box(6.0, 4.0, 4.0, 16.0, 1.0)],
        Icon::Play => vec![Line("M5 5a2 2 0 0 1 3.008-1.728l11.997 6.998a2 2 0 0 1 .003 3.458l-12 7A2 2 0 0 1 5 19z")],
        Icon::Stop => vec![FilledBox(5.0, 5.0, 14.0, 14.0, 2.5, 1.0)],
        Icon::Sketch => vec![Line("M3 15c1.5-5 3.5-7 5-4s1.5 6 3.5 4 2-8 4.5-8 2 7 4.5 6.5")],
        Icon::Clean => vec![
            Line("M21.3 15.3a2.4 2.4 0 0 1 0 3.4l-2.6 2.6a2.4 2.4 0 0 1-3.4 0L2.7 8.7a2.41 2.41 0 0 1 0-3.4l2.6-2.6a2.41 2.41 0 0 1 3.4 0Z"),
            Line("m14.5 12.5 2-2"),
            Line("m11.5 9.5 2-2"),
            Line("m8.5 6.5 2-2"),
            Line("m17.5 15.5 2-2"),
        ],
        Icon::Palette => vec![
            Line("M12 22a1 1 0 0 1 0-20 10 9 0 0 1 10 9 5 5 0 0 1-5 5h-2.25a1.75 1.75 0 0 0-1.4 2.8l.3.4a1.75 1.75 0 0 1-1.4 2.8z"),
            Dot(13.5, 6.5, 1.3),
            Dot(17.5, 10.5, 1.3),
            Dot(6.5, 12.5, 1.3),
            Dot(8.5, 7.5, 1.3),
        ],
        Icon::Pipette => vec![
            Line("m2 22 1-1h3l9-9"),
            Line("M3 21v-3l9-9"),
            Line("m15 6 3.4-3.4a2.1 2.1 0 1 1 3 3L18 9l.4.4a2.1 2.1 0 1 1-3 3l-3.8-3.8a2.1 2.1 0 1 1 3-3l.4.4Z"),
        ],
        Icon::Fill(mode) => {
            let mut v = Vec::new();
            match mode {
                FillMode::Outline => {}
                FillMode::Tinted => v.push(FilledBox(4.0, 4.0, 16.0, 16.0, 3.0, 0.35)),
                FillMode::Solid => v.push(FilledBox(4.0, 4.0, 16.0, 16.0, 3.0, 1.0)),
            }
            v.push(Box(4.0, 4.0, 16.0, 16.0, 3.0));
            v
        }
    }
}

impl Icon {
    pub const ALL: &'static [Icon] = &[
        Icon::Select, Icon::Pen, Icon::Marker, Icon::Line, Icon::Arrow, Icon::Rect, Icon::Ellipse, Icon::Text, Icon::Step, Icon::Blur,
        Icon::Pixelate, Icon::Spotlight, Icon::Crop, Icon::Undo, Icon::Redo, Icon::Save, Icon::Copy, Icon::Trash, Icon::Close, Icon::More,
        Icon::Upload, Icon::ImagePlus, Icon::Image, Icon::Folder, Icon::FolderPlus, Icon::Eye, Icon::EyeOff, Icon::ChevronRight,
        Icon::ChevronDown, Icon::Layers, Icon::Pause, Icon::Play, Icon::Stop, Icon::Sketch, Icon::Clean, Icon::Palette,
        Icon::Pipette, Icon::Fill(FillMode::Outline), Icon::Fill(FillMode::Tinted), Icon::Fill(FillMode::Solid),
    ];

    /// Asset name, e.g. `select` for `icons/select.svg`.
    pub fn key(self) -> String {
        match self {
            Icon::Fill(FillMode::Outline) => "fill-outline".into(),
            Icon::Fill(FillMode::Tinted) => "fill-tinted".into(),
            Icon::Fill(FillMode::Solid) => "fill-solid".into(),
            other => format!("{other:?}").to_lowercase(),
        }
    }

    pub fn from_key(key: &str) -> Option<Icon> {
        Icon::ALL.iter().copied().find(|i| i.key() == key)
    }
}

/// The icon as SVG on the 24-unit grid: white strokes, tinted by the text colour in gpui.
pub fn svg_source(icon: Icon) -> String {
    let mut out = String::from(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"white\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\">",
    );
    for part in parts(icon) {
        match part {
            Part::Line(d) => out.push_str(&format!("<path d=\"{d}\"/>")),
            Part::Circle(x, y, r) => out.push_str(&format!("<circle cx=\"{x}\" cy=\"{y}\" r=\"{r}\"/>")),
            Part::Oval(x, y, rx, ry) => out.push_str(&format!("<ellipse cx=\"{x}\" cy=\"{y}\" rx=\"{rx}\" ry=\"{ry}\"/>")),
            Part::Box(x, y, w, h, r) => out.push_str(&format!("<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"{r}\"/>")),
            Part::Dot(x, y, r) => out.push_str(&format!("<circle cx=\"{x}\" cy=\"{y}\" r=\"{r}\" fill=\"white\" stroke=\"none\"/>")),
            Part::FilledBox(x, y, w, h, r, a) => {
                out.push_str(&format!("<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"{r}\" fill=\"white\" fill-opacity=\"{a}\" stroke=\"none\"/>"))
            }
        }
    }
    out.push_str("</svg>");
    out
}
