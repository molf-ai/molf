//! A run of cells, the unit a row is made of.

use std::fmt;

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, IgnoredAny, SeqAccess, Visitor},
    ser::SerializeTuple,
};

/// A run of cells that look alike.
///
/// Colours are `0xRRGGBB`, and `None` for "the screen default" — the default
/// travels once per delta instead of once per run, which on a plain shell
/// prompt is most of the row.
///
/// On the wire a span is a positional tuple, `[text, fg, bg, attrs, link]`,
/// with a sixth element `cells` when it is not [`Cells::Narrow`]. A row of a
/// terminal is not a place where fields get added over time, and this is the
/// message that goes out sixty times a second; the names are for the code.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Span {
    pub text: String,
    pub fg: Option<u32>,
    pub bg: Option<u32>,
    /// Bits of [`attrs`].
    pub attrs: u8,
    /// The OSC 8 address the run belongs to, which only a client that named
    /// `screen.links` ever sees (T9).
    pub link: Option<String>,
    /// How the text maps onto columns. Only a client that named
    /// `screen.cells` ever sees anything but [`Cells::Narrow`].
    pub cells: Cells,
}

/// How the text of a [`Span`] lies on the grid — the engine's answer, and the
/// only one: a window that measured characters itself would disagree with it
/// on every emoji sequence and variation selector, and everything to the
/// right of such a character would be drawn, selected and clicked one or
/// four columns off.
///
/// Stated, never inferred from the text: `❤️` is two characters in two
/// columns and still one cell, and only the engine knows that.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Cells {
    /// Every character is a cell one column wide. Nearly every span there is.
    #[default]
    Narrow,
    /// Every character is a cell two columns wide: a run of CJK.
    Wide,
    /// The whole text is one grapheme cluster in one cell — a letter with
    /// combining marks, an emoji sequence — two columns wide if `wide`.
    Cluster { wide: bool },
}

impl Cells {
    /// Columns one cell of this span takes.
    pub fn width(self) -> u16 {
        match self {
            Cells::Narrow | Cells::Cluster { wide: false } => 1,
            Cells::Wide | Cells::Cluster { wide: true } => 2,
        }
    }

    /// The wire's number. Zero is never sent: it is what an absent sixth
    /// element means.
    fn code(self) -> u8 {
        match self {
            Cells::Narrow => 0,
            Cells::Wide => 1,
            Cells::Cluster { wide: false } => 2,
            Cells::Cluster { wide: true } => 3,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Cells::Narrow,
            1 => Cells::Wide,
            2 => Cells::Cluster { wide: false },
            3 => Cells::Cluster { wide: true },
            _ => return None,
        })
    }
}

/// Attribute bits of a [`Span`]. Inverse video is not here: the engine has
/// already swapped the colours by the time a span exists.
pub mod attrs {
    pub const BOLD: u8 = 1;
    pub const ITALIC: u8 = 2;
    pub const UNDERLINE: u8 = 4;
    pub const STRIKETHROUGH: u8 = 8;
    pub const FAINT: u8 = 16;
}

impl Span {
    pub fn plain(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }

    /// Columns the span covers.
    pub fn width(&self) -> u16 {
        let cells = match self.cells {
            Cells::Cluster { .. } => 1,
            Cells::Narrow | Cells::Wide => self.text.chars().count(),
        };
        (cells as u16).saturating_mul(self.cells.width())
    }
}

impl Serialize for Span {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // The sixth element only when it says something: an older window
        // reads five and would refuse a sixth, and it is never sent one — the
        // tracker narrows spans for a client that did not name `screen.cells`.
        let narrow = self.cells == Cells::Narrow;
        let mut tuple = serializer.serialize_tuple(if narrow { 5 } else { 6 })?;
        tuple.serialize_element(&self.text)?;
        tuple.serialize_element(&self.fg)?;
        tuple.serialize_element(&self.bg)?;
        tuple.serialize_element(&self.attrs)?;
        tuple.serialize_element(&self.link)?;
        if !narrow {
            tuple.serialize_element(&self.cells.code())?;
        }
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for Span {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SpanVisitor;

        impl<'de> Visitor<'de> for SpanVisitor {
            type Value = Span;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a span: [text, fg, bg, attrs, link, cells?]")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Span, A::Error> {
                let missing = |at| de::Error::invalid_length(at, &self);
                let text = seq.next_element()?.ok_or_else(|| missing(0))?;
                let fg = seq.next_element()?.ok_or_else(|| missing(1))?;
                let bg = seq.next_element()?.ok_or_else(|| missing(2))?;
                let attrs = seq.next_element()?.ok_or_else(|| missing(3))?;
                let link = seq.next_element()?.ok_or_else(|| missing(4))?;
                // Absent from an older daemon, which knew no better than one
                // column per character.
                let cells = match seq.next_element::<u8>()? {
                    None => Cells::Narrow,
                    Some(code) => Cells::from_code(code).ok_or_else(|| {
                        de::Error::invalid_value(de::Unexpected::Unsigned(code as u64), &"a cell geometry 0..=3")
                    })?,
                };
                // Whatever a newer peer appends is not ours to understand.
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Span { text, fg, bg, attrs, link, cells })
            }
        }

        deserializer.deserialize_seq(SpanVisitor)
    }
}
