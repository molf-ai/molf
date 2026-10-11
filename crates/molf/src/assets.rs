//! What GPUI loads by path: the widget library's icons, and ours on top of
//! them — the few the settings window draws that the library does not ship
//! (lucide, as the library's own are).

use std::borrow::Cow;

use gpui_kit::component::IconNamed;
use gpui_kit::{AssetSource, Result, SharedString};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "assets"]
#[include = "icons/**/*.svg"]
struct Own;

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match Own::get(path) {
            Some(file) => Ok(Some(file.data)),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut all = gpui_kit::assets::Assets.list(path)?;
        all.extend(Own::iter().filter(|p| p.starts_with(path)).map(|p| SharedString::from(p.to_string())));
        Ok(all)
    }
}

/// Our icons, by name; `icons/molf/<name>.svg`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Alert,
    Bell,
    Braces,
    Check,
    ChevronDown,
    ChevronRight,
    Keyboard,
    Mic,
    Monitor,
    More,
    Palette,
    Pencil,
    Play,
    Plus,
    RotateCcw,
    Search,
    Server,
    Smartphone,
    Terminal,
    X,
}

impl IconNamed for Glyph {
    fn path(self) -> SharedString {
        let name = match self {
            Glyph::Alert => "alert",
            Glyph::Bell => "bell",
            Glyph::Braces => "braces",
            Glyph::Check => "check",
            Glyph::ChevronDown => "chevron-down",
            Glyph::ChevronRight => "chevron-right",
            Glyph::Keyboard => "keyboard",
            Glyph::Mic => "mic",
            Glyph::Monitor => "monitor",
            Glyph::More => "more",
            Glyph::Palette => "palette",
            Glyph::Pencil => "pencil",
            Glyph::Play => "play",
            Glyph::Plus => "plus",
            Glyph::RotateCcw => "rotate-ccw",
            Glyph::Search => "search",
            Glyph::Server => "server",
            Glyph::Smartphone => "smartphone",
            Glyph::Terminal => "terminal",
            Glyph::X => "x",
        };
        format!("icons/molf/{name}.svg").into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_glyph_is_shipped() {
        use Glyph::*;
        for glyph in [
            Alert,
            Bell,
            Braces,
            Check,
            ChevronDown,
            ChevronRight,
            Keyboard,
            Mic,
            Monitor,
            More,
            Palette,
            Pencil,
            Play,
            Plus,
            RotateCcw,
            Search,
            Server,
            Smartphone,
            Terminal,
            X,
        ] {
            assert!(Assets.load(&glyph.path()).unwrap().is_some(), "{glyph:?}");
        }
        assert!(Assets.load(&gpui_kit::component::IconName::Bell.path()).unwrap().is_some(), "the library's own");
    }
}
