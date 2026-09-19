//! Embed the measured font families so the fixture does not depend on host fonts.

use gpui::App;

pub const UI_FAMILY: &str = "IBM Plex Sans";
pub const MONO_FAMILY: &str = "Lilex";

const UI_REGULAR: &[u8] = include_bytes!("../assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf");
const UI_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/ibm-plex-sans/IBMPlexSans-SemiBold.ttf");
const MONO_REGULAR: &[u8] = include_bytes!("../assets/fonts/lilex/Lilex-Regular.ttf");

pub fn register(cx: &App) {
    let fonts = vec![
        std::borrow::Cow::Borrowed(UI_REGULAR),
        std::borrow::Cow::Borrowed(UI_SEMIBOLD),
        std::borrow::Cow::Borrowed(MONO_REGULAR),
    ];
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        eprintln!("embedded fonts failed to register: {err}");
    }
}
