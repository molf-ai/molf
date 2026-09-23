//! Context predicates as data: is the text well formed, which names does it
//! mention, and are two of them the same.
//!
//! The grammar is GPUI's (`KeyBindingContextPredicate::parse`): names, `!`,
//! `&&`, `||`, `==`, `!=`, `>` for "inside", and parentheses. Nothing is
//! evaluated here — GPUI does that against the focus path — so this is a
//! syntax check, not a second implementation of the matcher.

use molf_settings::problem::ContextError;

/// The contexts the window puts on the focus path (C9). Used for the schema's
/// suggestions and for catching a misspelt name; a name that is not here is
/// not an error, because the widget library has contexts of its own.
pub const CONTEXTS: &[&str] = &[
    "Terminal",
    "SearchBar",
    "SessionList",
    "SessionSwitcher",
    "CommandPalette",
    "Dragging",
];

/// Two predicates written differently only in whitespace are one context.
/// Nothing more is normalised: `A && B` and `B && A` stay two, which costs at
/// worst a missed "bound twice" problem, never a wrong one.
pub fn normalise(predicate: &str) -> String {
    predicate
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

/// Check the syntax; returns the names mentioned.
pub fn check(predicate: &str) -> Result<Vec<String>, ContextError> {
    let mut parser = Parser {
        rest: predicate.trim_start(),
        names: Vec::new(),
    };
    parser.expression()?;
    match parser.rest.chars().next() {
        None => Ok(parser.names),
        Some(character) => Err(ContextError::Unexpected { character }),
    }
}

struct Parser<'a> {
    rest: &'a str,
    names: Vec<String>,
}

impl Parser<'_> {
    fn expression(&mut self) -> Result<(), ContextError> {
        self.primary()?;
        while let Some(operator) = ["&&", "||", "==", "!=", ">"]
            .into_iter()
            .find(|operator| self.rest.starts_with(operator))
        {
            self.advance(operator.len());
            self.primary()?;
        }
        Ok(())
    }

    fn primary(&mut self) -> Result<(), ContextError> {
        let Some(next) = self.rest.chars().next() else {
            return Err(ContextError::Truncated);
        };
        match next {
            '(' => {
                self.advance(1);
                self.expression()?;
                if !self.rest.starts_with(')') {
                    return Err(ContextError::Unclosed);
                }
                self.advance(1);
                Ok(())
            }
            '!' if !self.rest.starts_with("!=") => {
                self.advance(1);
                self.primary()
            }
            _ if is_name_character(next) => {
                let length = self
                    .rest
                    .find(|character| !is_name_character(character))
                    .unwrap_or(self.rest.len());
                self.names.push(self.rest[..length].to_string());
                self.advance(length);
                Ok(())
            }
            character => Err(ContextError::Unexpected { character }),
        }
    }

    fn advance(&mut self, bytes: usize) {
        self.rest = self.rest[bytes..].trim_start();
    }
}

fn is_name_character(character: char) -> bool {
    character.is_alphanumeric() || character == '_' || character == '-'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn well_formed() {
        assert_eq!(check("Terminal").unwrap(), ["Terminal"]);
        assert_eq!(
            check("Terminal && mode == alt").unwrap(),
            ["Terminal", "mode", "alt"]
        );
        assert_eq!(
            check("!(Viewer || GitPanel) && os != macos").unwrap().len(),
            4
        );
        assert_eq!(
            check("Workspace > Terminal").unwrap(),
            ["Workspace", "Terminal"]
        );
    }

    #[test]
    fn malformed() {
        assert!(check("Terminal &&").is_err());
        assert!(check("(Terminal").is_err());
        assert!(check("Terminal)").is_err());
        assert!(check("Terminal & Viewer").is_err());
        assert!(check("").is_err());
    }

    #[test]
    fn whitespace_does_not_make_a_context() {
        assert_eq!(
            normalise("Terminal && mode == alt"),
            normalise("Terminal&&mode==alt")
        );
    }
}
