//! Paths on the wire.
//!
//! A path is bytes, not text: a folder name need not be UTF-8, and a cwd that
//! round-trips through a lossy string names a folder that does not exist
//! (A11). So a path travels as a plain string when it is valid UTF-8
//! — which keeps captures readable and costs nothing — and as raw bytes only
//! when it is not.

use std::{
    ffi::OsString,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct WirePath(pub PathBuf);

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Repr {
    Text(String),
    Bytes {
        #[serde(with = "serde_bytes")]
        b: Vec<u8>,
    },
}

impl WirePath {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.as_os_str().is_empty()
    }

    /// For showing to a person. Never for a file operation.
    pub fn display(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }

    /// For showing to a person, from `~` when it is under `home` — the home
    /// of the daemon the path came from, not of whoever shows it: on a
    /// phone the two differ. The path itself stays whole on the wire.
    pub fn display_from(&self, home: Option<&Path>) -> String {
        match home.map(|home| self.0.strip_prefix(home)) {
            Some(Ok(rest)) if rest.as_os_str().is_empty() => "~".to_string(),
            Some(Ok(rest)) => format!("~/{}", rest.to_string_lossy()),
            _ => self.display(),
        }
    }
}

impl From<PathBuf> for WirePath {
    fn from(path: PathBuf) -> Self {
        Self(path)
    }
}

impl From<&Path> for WirePath {
    fn from(path: &Path) -> Self {
        Self(path.to_path_buf())
    }
}

impl From<&str> for WirePath {
    fn from(path: &str) -> Self {
        Self(PathBuf::from(path))
    }
}

impl From<WirePath> for PathBuf {
    fn from(path: WirePath) -> Self {
        path.0
    }
}

impl Serialize for WirePath {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let repr = match self.0.to_str() {
            Some(text) => Repr::Text(text.to_string()),
            None => Repr::Bytes { b: self.0.as_os_str().as_bytes().to_vec() },
        };
        repr.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for WirePath {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match Repr::deserialize(deserializer)? {
            Repr::Text(text) => Self(PathBuf::from(text)),
            Repr::Bytes { b } => Self(PathBuf::from(OsString::from_vec(b))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Encoding;

    #[test]
    fn a_name_that_is_not_utf8_survives_both_encodings_byte_for_byte() {
        let odd = WirePath(PathBuf::from(OsString::from_vec(b"caf\xe9/\xff.txt".to_vec())));
        let plain = WirePath::from("src/main.rs");
        for encoding in [Encoding::Json, Encoding::MessagePack] {
            for path in [&odd, &plain] {
                let bytes = encoding.encode(path).unwrap();
                let back: WirePath = encoding.decode(&bytes).unwrap();
                assert_eq!(&back, path, "{}", encoding.name());
            }
        }
        assert_eq!(serde_json::to_string(&plain).unwrap(), "\"src/main.rs\"");
    }

    #[test]
    fn a_folder_under_home_is_shown_from_the_tilde() {
        let home = Some(Path::new("/home/ada"));
        let shown = |path: &str, home| WirePath::from(path).display_from(home);
        assert_eq!(shown("/home/ada", home), "~");
        assert_eq!(shown("/home/ada/src/molf", home), "~/src/molf");
        // A prefix of the name is not a parent folder.
        assert_eq!(shown("/home/adam", home), "/home/adam");
        assert_eq!(shown("/home/ada/x", None), "/home/ada/x");
    }
}
