//! What the window draws from files: our own icons, drawn from the macOS
//! design, and the widget library's.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "assets/icons"]
#[prefix = "molf/"]
struct Own;

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match Own::get(path) {
            Some(file) => Ok(Some(file.data)),
            None => gpui_component_assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut listed: Vec<SharedString> =
            Own::iter().filter(|name| name.starts_with(path)).map(|name| name.to_string().into()).collect();
        listed.extend(gpui_component_assets::Assets.list(path)?);
        Ok(listed)
    }
}
