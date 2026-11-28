//! Where the board panels sit: draggable, sticking to nine anchors (corners,
//! edge middles, centre). The layout is shared by every board and kept in the
//! config (`editor.board_layout`), so it survives a restart.

use std::sync::Mutex;

use emath::{Pos2, Rect, Vec2, pos2};
use serde::{Deserialize, Serialize};

pub const EDGE: f32 = 12.0;
pub const TOOLS: usize = 0;
pub const BAR: usize = 1;
pub const OUTLINER: usize = 2;
pub const ZOOM: usize = 3;
pub const COUNT: usize = 4;

/// Dropped this close (points) to an anchor, a panel sticks to it.
pub const SNAP: f32 = 90.0;

/// 0 = left/top, 1 = centre, 2 = right/bottom on each axis.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Anchor {
    pub x: u8,
    pub y: u8,
}

pub const ANCHORS: [Anchor; 9] = [
    Anchor { x: 0, y: 0 },
    Anchor { x: 1, y: 0 },
    Anchor { x: 2, y: 0 },
    Anchor { x: 0, y: 1 },
    Anchor { x: 1, y: 1 },
    Anchor { x: 2, y: 1 },
    Anchor { x: 0, y: 2 },
    Anchor { x: 1, y: 2 },
    Anchor { x: 2, y: 2 },
];

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Placement {
    pub anchor: Anchor,
    pub offset: Vec2,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Layout {
    pub panels: [Placement; COUNT],
    #[serde(default)]
    pub outliner_collapsed: bool,
}

impl Default for Layout {
    fn default() -> Self {
        let at = |x, y| Placement { anchor: Anchor { x, y }, offset: Vec2::ZERO };
        Self { panels: [at(0, 1), at(1, 0), at(2, 1), at(2, 2)], outliner_collapsed: false }
    }
}

static LAST: Mutex<Option<Layout>> = Mutex::new(None);

pub fn load() -> Layout {
    LAST.lock().ok().and_then(|l| *l).unwrap_or_default()
}

pub fn save(layout: Layout) {
    if let Ok(mut last) = LAST.lock() {
        *last = Some(layout);
    }
}

/// Seeds the shared layout from the config (None: the defaults).
pub fn restore(layout: Option<Layout>) {
    if let Ok(mut last) = LAST.lock() {
        *last = layout.map(Layout::valid);
    }
}

impl Layout {
    /// A layout read from a hand-edited or damaged config: anchors out of
    /// range go back to the defaults, absurd offsets to zero.
    pub fn valid(mut self) -> Self {
        let defaults = Layout::default();
        for (p, d) in self.panels.iter_mut().zip(defaults.panels) {
            if p.anchor.x > 2 || p.anchor.y > 2 {
                *p = d;
            }
            if !p.offset.x.is_finite() || !p.offset.y.is_finite() || p.offset.length() > 20_000.0 {
                p.offset = Vec2::ZERO;
            }
        }
        self
    }
}

/// The offset to draw a panel with in `area`: a free panel dragged far out
/// in a big window stays reachable when the window is smaller. The panel
/// grows from its anchor point away from the anchor's edge (right of a left
/// anchor, around a centre one), so that point may reach the anchor's own
/// edge but keeps `MARGIN` from the far one. The stored offset is not changed.
pub fn clamped_offset(p: Placement, area: Rect) -> Vec2 {
    const MARGIN: f32 = 48.0;
    let bounds = |side: u8, lo: f32, hi: f32| {
        let m = MARGIN.min((hi - lo) / 2.0).max(0.0);
        match side {
            0 => (lo, hi - m),
            1 => (lo + m, hi - m),
            _ => (lo + m, hi),
        }
    };
    let at = anchor_point(p.anchor, area);
    let point = at + p.offset;
    let (x0, x1) = bounds(p.anchor.x, area.min.x, area.max.x);
    let (y0, y1) = bounds(p.anchor.y, area.min.y, area.max.y);
    pos2(point.x.clamp(x0, x1.max(x0)), point.y.clamp(y0, y1.max(y0))) - at
}

pub fn anchor_point(anchor: Anchor, area: Rect) -> Pos2 {
    let a = area.shrink(EDGE);
    pos2(a.min.x + a.width() * anchor.x as f32 / 2.0, a.min.y + a.height() * anchor.y as f32 / 2.0)
}

pub fn nearest(p: Pos2, area: Rect) -> (Anchor, f32) {
    ANCHORS
        .iter()
        .map(|a| (*a, anchor_point(*a, area).distance(p)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((ANCHORS[0], f32::MAX))
}

/// Tools lie in a row when docked to the middle of the top or bottom edge.
pub fn horizontal(layout: &Layout, i: usize) -> bool {
    let a = layout.panels[i].anchor;
    a.x == 1 && a.y != 1
}

