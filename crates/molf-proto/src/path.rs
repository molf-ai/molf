//! Paths on the wire.
//!
//! A path is bytes, not text: git tracks names that are not UTF-8, and a Stage
//! that round-trips such a name through a lossy string acts on a different
//! file (A17, G4). So a path travels as a plain string when it is valid UTF-8
//! — which keeps captures readable and costs nothing — and as raw bytes only
//! when it is not.

use std::{
    ffi::OsString,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct WirePath(pub PathBuf);

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Repr {
    Text(String),
    Bytes {
        #[serde(with = "serde_bytes")]
        #[schemars(with = "Vec<u8>")]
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

impl JsonSchema for WirePath {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "WirePath".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        Repr::json_schema(generator)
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
}
