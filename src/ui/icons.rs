//! The icon family as gpui assets: `icons/<name>.svg`, generated from the same
//! shape tables the egui toolbar used (`editor::icons`), tinted by the text colour.

use std::borrow::Cow;

use anyhow::Result;
use gpui::{AssetSource, Pixels, SharedString, Svg, svg};

use super::theme::c;
use crate::editor::icons::{Icon, svg_source};

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let Some(key) = path.strip_prefix("icons/").and_then(|p| p.strip_suffix(".svg")) else { return Ok(None) };
        Ok(Icon::from_key(key).map(|icon| Cow::Owned(svg_source(icon).into_bytes())))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        if path.trim_end_matches('/') != "icons" {
            return Ok(Vec::new());
        }
        Ok(Icon::ALL.iter().map(|i| format!("icons/{}.svg", i.key()).into()).collect())
    }
}

/// An icon of `size` in the colour `color` (0xRRGGBB).
pub fn icon(icon: Icon, size: Pixels, color: u32) -> Svg {
    svg().path(format!("icons/{}.svg", icon.key())).size(size).flex_none().text_color(c(color))
}

use gpui::Styled;
