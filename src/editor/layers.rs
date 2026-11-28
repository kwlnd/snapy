//! Layers of a board: the model operations behind the outliner (selecting rows,
//! hiding, grouping into collections, reordering). The panel is in `views::editor`.

use super::document::Kind;
use super::icons::Icon;
use super::{Editor, Tool};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Row {
    Collection(u64),
    Shape(u64),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Drop {
    /// Just above this shape in drawing order, into its collection.
    Above(u64),
    Into(u64),
    /// Out of any collection.
    Root,
    BeforeCollection(u64),
}

pub(crate) fn kind_icon(kind: &Kind) -> Icon {
    match kind {
        Kind::Pen(_) | Kind::Highlighter(_) => Icon::Pen,
        Kind::Line { .. } => Icon::Line,
        Kind::Arrow { .. } => Icon::Arrow,
        Kind::Rect(_) => Icon::Rect,
        Kind::Ellipse(_) => Icon::Ellipse,
        Kind::Marker(_) => Icon::Marker,
        Kind::Text { .. } => Icon::Text,
        Kind::Step { .. } => Icon::Step,
        Kind::Blur(_) => Icon::Blur,
        Kind::Pixelate(_) => Icon::Pixelate,
        Kind::Spotlight(_) => Icon::Spotlight,
        Kind::Image { .. } => Icon::Image,
    }
}

impl Editor {
    /// Rows top to bottom: each collection with its shapes, then shapes outside any.
    pub(crate) fn outliner_rows(&self) -> Vec<(Row, usize)> {
        let top_first = || self.doc.shapes.iter().rev();
        let mut rows = Vec::new();
        for c in &self.doc.collections {
            rows.push((Row::Collection(c.id), 0));
            if !c.collapsed {
                rows.extend(top_first().filter(|s| s.collection == Some(c.id)).map(|s| (Row::Shape(s.id), 1)));
            }
        }
        rows.extend(
            top_first()
                .filter(|s| s.collection.is_none_or(|c| self.doc.collection(c).is_none()))
                .map(|s| (Row::Shape(s.id), 0)),
        );
        rows
    }

    pub(crate) fn select_row(&mut self, row: Row, additive: bool) {
        self.commit_text();
        self.tool = Tool::Select;
        match row {
            Row::Shape(id) => {
                if additive {
                    self.toggle_selected(id);
                } else {
                    self.select(Some(id));
                }
            }
            Row::Collection(id) => {
                let members: Vec<u64> =
                    self.doc.shapes.iter().rev().filter(|s| s.collection == Some(id) && self.doc.shown(s)).map(|s| s.id).collect();
                if !additive {
                    self.select(None);
                }
                for m in members {
                    if !self.is_selected(m) {
                        self.toggle_selected(m);
                    }
                }
            }
        }
    }

    pub(crate) fn toggle_hidden(&mut self, row: Row) {
        let before = self.doc.snapshot();
        match row {
            Row::Collection(id) => {
                if let Some(c) = self.doc.collection_mut(id) {
                    c.hidden = !c.hidden;
                }
            }
            Row::Shape(id) => {
                if let Some(s) = self.doc.get_mut(id) {
                    s.hidden = !s.hidden;
                }
            }
        }
        // Hidden shapes cannot stay selected: they would move unseen.
        let visible: Vec<u64> = self.selection().into_iter().filter(|id| self.doc.get(*id).is_some_and(|s| self.doc.shown(s))).collect();
        self.select(None);
        for id in visible {
            self.toggle_selected(id);
        }
        self.push_undo(before);
    }

    /// Shapes a row action applies to: the whole selection when the row is part of it.
    pub(crate) fn row_targets(&self, id: u64) -> Vec<u64> {
        if self.is_selected(id) {
            let mut ids = self.selection();
            ids.sort_by_key(|id| self.doc.index_of(*id));
            ids
        } else {
            vec![id]
        }
    }

    /// A collection from the selection (or an empty one); returns its row to rename.
    pub(crate) fn new_collection(&mut self) -> Option<Row> {
        let before = self.doc.snapshot();
        let id = self.doc.add_collection();
        for s in self.selection() {
            if let Some(shape) = self.doc.get_mut(s) {
                shape.collection = Some(id);
            }
        }
        self.push_undo(before);
        Some(Row::Collection(id))
    }

    /// The name shown for a row.
    pub(crate) fn row_name(&self, row: Row) -> String {
        match row {
            Row::Collection(id) => self.doc.collection(id).map(|c| c.name.clone()).unwrap_or_default(),
            Row::Shape(id) => self.doc.get(id).map(|s| self.doc.display_name(s)).unwrap_or_default(),
        }
    }

    pub(crate) fn rename_row(&mut self, row: Row, text: String) {
        let text = text.trim().to_string();
        let before = self.doc.snapshot();
        match row {
            Row::Collection(id) => {
                if let Some(c) = self.doc.collection_mut(id)
                    && !text.is_empty()
                {
                    c.name = text;
                }
            }
            Row::Shape(id) => {
                if let Some(s) = self.doc.get_mut(id) {
                    s.name = (!text.is_empty()).then_some(text);
                }
            }
        }
        self.push_undo(before);
    }

    pub(crate) fn toggle_collapsed(&mut self, id: u64) {
        let before = self.doc.snapshot();
        if let Some(c) = self.doc.collection_mut(id) {
            c.collapsed = !c.collapsed;
        }
        self.push_undo(before);
    }

    pub(crate) fn remove_collection(&mut self, id: u64) {
        let before = self.doc.snapshot();
        self.doc.remove_collection(id);
        self.push_undo(before);
    }

    pub(crate) fn apply_drop(&mut self, dragged: Row, drop: Drop) {
        let before = self.doc.snapshot();
        match (dragged, drop) {
            (Row::Shape(id), Drop::Above(target)) => {
                let collection = self.doc.get(target).and_then(|t| t.collection);
                let mut anchor = target;
                for id in self.row_targets(id).into_iter().filter(|i| *i != target) {
                    if let Some(s) = self.doc.get_mut(id) {
                        s.collection = collection;
                    }
                    // Remove first, then insert right above the anchor.
                    if let Some(from) = self.doc.index_of(id) {
                        let shape = self.doc.shapes.remove(from);
                        let at = self.doc.index_of(anchor).map_or(self.doc.shapes.len(), |i| i + 1);
                        self.doc.shapes.insert(at, shape);
                    }
                    anchor = id;
                }
            }
            (Row::Shape(id), Drop::Into(c)) => {
                for id in self.row_targets(id) {
                    if let Some(s) = self.doc.get_mut(id) {
                        s.collection = Some(c);
                    }
                }
            }
            (Row::Shape(id), Drop::Root) => {
                for id in self.row_targets(id) {
                    if let Some(s) = self.doc.get_mut(id) {
                        s.collection = None;
                    }
                }
            }
            (Row::Collection(id), Drop::BeforeCollection(target)) => {
                if let Some(from) = self.doc.collections.iter().position(|c| c.id == id) {
                    let c = self.doc.collections.remove(from);
                    let at = self.doc.collections.iter().position(|c| c.id == target).unwrap_or(self.doc.collections.len());
                    self.doc.collections.insert(at, c);
                }
            }
            _ => {}
        }
        self.push_undo(before);
    }

    /// Moves the shape (or the selection it is part of) `step` layers up (+) or down (−).
    pub(crate) fn shift_layers(&mut self, id: u64, step: i64) {
        let before = self.doc.snapshot();
        let ids = self.row_targets(id);
        self.doc.shift_layers(&ids, step);
        self.push_undo(before);
    }
}
