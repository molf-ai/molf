//! What GPUI loads by path: our own icons — the window's, drawn from the
//! macOS design, under `molf/`, and the settings window's lucide ones under
//! `icons/molf/` — and the widget library's.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};
use gpui_component::IconNamed;
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "assets/icons"]
#[prefix = "molf/"]
struct Drawn;

#[derive(RustEmbed)]
#[folder = "assets"]
#[include = "icons/**/*.svg"]
struct Own;

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match Drawn::get(path).or_else(|| Own::get(path)) {
            Some(file) => Ok(Some(file.data)),
            None => gpui_component_assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut all = gpui_component_assets::Assets.list(path)?;
        all.extend(Drawn::iter().chain(Own::iter()).filter(|p| p.starts_with(path)).map(|p| SharedString::from(p.to_string())));
        Ok(all)
    }
}

/// Our icons, by name; `icons/molf/<name>.svg`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Alert,
    AudioLines,
    Bell,
    Bot,
    Braces,
    ChevronDown,
    ChevronRight,
    Keyboard,
    List,
    Mic,
    More,
    Palette,
    Pencil,
    Play,
    Power,
    RotateCcw,
    Search,
    Smartphone,
    Terminal,
    Wifi,
    X,
}

impl IconNamed for Glyph {
    fn path(self) -> SharedString {
        let name = match self {
            Glyph::Alert => "alert",
            Glyph::AudioLines => "audio-lines",
            Glyph::Bell => "bell",
            Glyph::Bot => "bot",
            Glyph::Braces => "braces",
            Glyph::ChevronDown => "chevron-down",
            Glyph::ChevronRight => "chevron-right",
            Glyph::Keyboard => "keyboard",
            Glyph::List => "list",
            Glyph::Mic => "mic",
            Glyph::More => "more",
            Glyph::Palette => "palette",
            Glyph::Pencil => "pencil",
            Glyph::Play => "play",
            Glyph::Power => "power",
            Glyph::RotateCcw => "rotate-ccw",
            Glyph::Search => "search",
            Glyph::Smartphone => "smartphone",
            Glyph::Terminal => "terminal",
            Glyph::Wifi => "wifi",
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
            AudioLines,
            Bell,
            Bot,
            Braces,
            ChevronDown,
            ChevronRight,
            Keyboard,
            List,
            Mic,
            More,
            Palette,
            Pencil,
            Play,
            Power,
            RotateCcw,
            Search,
            Smartphone,
            Terminal,
            Wifi,
            X,
        ] {
            assert!(Assets.load(&glyph.path()).unwrap().is_some(), "{glyph:?}");
        }
        assert!(Assets.load(&gpui_component::IconName::Bell.path()).unwrap().is_some(), "the library's own");
    }
}
