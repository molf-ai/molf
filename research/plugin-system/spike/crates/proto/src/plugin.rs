//! Experimental public surface, independent of GPUI and the component runtime.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginRequest {
    Open {
        plugin: String,
        root: String,
    },
    Context {
        view: u64,
        epoch: u64,
        root: String,
    },
    Poll {
        view: u64,
    },
    Action {
        view: u64,
        epoch: u64,
        nonce: u64,
        action: String,
        value: String,
        revision: u64,
    },
    Close {
        view: u64,
    },
    Reload {
        view: u64,
    },
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct PluginSnapshot {
    pub view: u64,
    pub epoch: u64,
    pub root: String,
    pub generation: u64,
    pub title: String,
    pub subtitle: String,
    pub input: Option<String>,
    pub buttons: Vec<PluginButton>,
    pub rows: Vec<PluginRow>,
    pub clear: Option<FieldClear>,
    pub reveal: Option<crate::SessionInfo>,
    pub error: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct FieldClear {
    pub epoch: u64,
    pub revision: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct PluginButton {
    pub action: String,
    pub label: String,
    pub enabled: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct PluginRow {
    pub text: String,
    pub detail: String,
    pub buttons: Vec<PluginButton>,
}
