//! Colours of a screen as they travel (T11): what the program asked for,
//! turned into RGB by whoever draws it, with its own theme. The daemon used
//! to send RGB made with the one palette its engine holds, and two desktops
//! watching a session repainted each other's tabs (D283).

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// A colour of a [`Span`](super::Span).
///
/// On the wire one number: `0..16` an ANSI colour, `16` the default text
/// colour, `17` the default background, `0x1RRGGBB` an RGB the program
/// chose. The sixteen are the commonest colours on a screen, and the
/// smallest numbers MessagePack has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Colour {
    /// One of the sixteen ANSI colours, `0..16`, while the program has left
    /// it the theme's.
    Ansi(u8),
    /// The default text colour or background standing where the other one
    /// is wanted: what inverse video and hidden text are made of.
    Foreground,
    Background,
    /// `0xRRGGBB`, chosen by the program: true colour, the 256-colour cube
    /// and grey ramp, and any of the sixteen it redefined (OSC 4).
    Rgb(u32),
}

const FOREGROUND: u32 = 16;
const BACKGROUND: u32 = 17;
const RGB: u32 = 0x100_0000;

impl Colour {
    fn code(self) -> u32 {
        match self {
            Colour::Ansi(index) => u32::from(index & 15),
            Colour::Foreground => FOREGROUND,
            Colour::Background => BACKGROUND,
            Colour::Rgb(rgb) => RGB | (rgb & 0xff_ffff),
        }
    }

    fn from_code(code: u32) -> Option<Self> {
        Some(match code {
            0..FOREGROUND => Colour::Ansi(code as u8),
            FOREGROUND => Colour::Foreground,
            BACKGROUND => Colour::Background,
            RGB..=0x1ff_ffff => Colour::Rgb(code & 0xff_ffff),
            _ => return None,
        })
    }
}

impl Serialize for Colour {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(self.code())
    }
}

impl<'de> Deserialize<'de> for Colour {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = u32::deserialize(deserializer)?;
        Colour::from_code(code)
            .ok_or_else(|| de::Error::invalid_value(de::Unexpected::Unsigned(code.into()), &"a colour code"))
    }
}

/// What a client paints a screen with: the text colour, the background
/// and the sixteen ANSI colours of its theme, `0xRRGGBB` (T11). A window
/// has the one of the theme it shows; the phone has one for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Theme {
    pub fg: u32,
    pub bg: u32,
    pub ansi: [u32; 16],
}

impl Theme {
    /// This theme under one screen: its own default colours, where the
    /// program set them (OSC 10/11, [`Screen::fg`](super::Screen::fg)), win.
    pub fn under(self, fg: Option<u32>, bg: Option<u32>) -> Self {
        Self { fg: fg.unwrap_or(self.fg), bg: bg.unwrap_or(self.bg), ..self }
    }

    pub fn rgb(&self, colour: Colour) -> u32 {
        match colour {
            Colour::Ansi(index) => self.ansi[usize::from(index & 15)],
            Colour::Foreground => self.fg,
            Colour::Background => self.bg,
            Colour::Rgb(rgb) => rgb,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_colour_is_one_number_and_back() {
        let colours = [
            Colour::Ansi(0),
            Colour::Ansi(15),
            Colour::Foreground,
            Colour::Background,
            Colour::Rgb(0),
            Colour::Rgb(0xff_ffff),
        ];
        for colour in colours {
            let code = serde_json::to_value(colour).unwrap();
            assert_eq!(serde_json::from_value::<Colour>(code).unwrap(), colour);
        }
        assert_eq!(serde_json::to_value(Colour::Ansi(3)).unwrap(), serde_json::json!(3));
        assert_eq!(serde_json::to_value(Colour::Rgb(0x102030)).unwrap(), serde_json::json!(0x110_2030));
        for wrong in [18, 0xff_ffff, 0x200_0000] {
            assert!(serde_json::from_value::<Colour>(serde_json::json!(wrong)).is_err(), "{wrong:#x}");
        }
    }

    #[test]
    fn a_theme_resolves_names_and_yields_to_the_programs_own_defaults() {
        let theme = Theme { fg: 0xeeeeee, bg: 0x111111, ansi: std::array::from_fn(|i| i as u32) };
        assert_eq!(theme.rgb(Colour::Ansi(4)), 4);
        assert_eq!(theme.rgb(Colour::Background), 0x111111);
        assert_eq!(theme.rgb(Colour::Rgb(0xabcdef)), 0xabcdef);
        let screen = theme.under(None, Some(0x222222));
        assert_eq!((screen.fg, screen.bg), (0xeeeeee, 0x222222));
        assert_eq!(screen.rgb(Colour::Background), 0x222222, "inverse stands on the program's background");
    }
}
