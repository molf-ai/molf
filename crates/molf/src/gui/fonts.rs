//! Fonts shipped inside the binary (D2). These two families are the ones
//! GPUI's own fallback chain starts with, so an unknown name from the settings
//! costs one miss and one hit, never nine probes per text measurement.

use gpui_kit::App;

pub const UI_FAMILY: &str = "IBM Plex Sans";

/// The interface's face: on macOS the system's own (SF Pro), which every
/// other app there speaks in and which the system always has (D289);
/// elsewhere the one that travels inside the binary, as the desktops'
/// faces vary too much to rely on.
pub fn ui_family() -> &'static str {
    if cfg!(target_os = "macos") { ".SystemUIFont" } else { UI_FAMILY }
}
pub const MONO_FAMILY: &str = "Lilex";

const UI_REGULAR: &[u8] = include_bytes!("../../assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf");
const UI_SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/ibm-plex-sans/IBMPlexSans-SemiBold.ttf");
// All four cuts of the terminal face: bold and italic are attributes a
// program sets (PR9), and the text system does not synthesise them.
const MONO_REGULAR: &[u8] = include_bytes!("../../assets/fonts/lilex/Lilex-Regular.ttf");
const MONO_BOLD: &[u8] = include_bytes!("../../assets/fonts/lilex/Lilex-Bold.ttf");
const MONO_ITALIC: &[u8] = include_bytes!("../../assets/fonts/lilex/Lilex-Italic.ttf");
const MONO_BOLD_ITALIC: &[u8] = include_bytes!("../../assets/fonts/lilex/Lilex-BoldItalic.ttf");

pub fn register(cx: &App) {
    let fonts = vec![
        std::borrow::Cow::Borrowed(UI_REGULAR),
        std::borrow::Cow::Borrowed(UI_SEMIBOLD),
        std::borrow::Cow::Borrowed(MONO_REGULAR),
        std::borrow::Cow::Borrowed(MONO_BOLD),
        std::borrow::Cow::Borrowed(MONO_ITALIC),
        std::borrow::Cow::Borrowed(MONO_BOLD_ITALIC),
    ];
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        tracing::warn!("embedded fonts failed to register: {err}");
    }
}
