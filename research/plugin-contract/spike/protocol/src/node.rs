//! The node vocabulary: form primitives and behavioural nodes.
//!
//! The split does not run along "simple against complex" but along a single
//! trait: **does the node have state the host is responsible for?**
//!
//! `Stack`, `Text`, `Icon` are pure form. They can be nested inside each other
//! as much as one likes, and the vocabulary does not grow from that:
//! expressiveness lives in the style, not in the number of node kinds.
//!
//! `List`, `Group`, `Input`, `Button` are behaviour. Each of them has
//! something that has to answer faster than a round trip to the plugin can
//! complete: scrolling and selection, expansion, the buffer of text being
//! typed, the response to a press. All of that is owned by the host, which is
//! why there are few such nodes and why every new kind is work for the host,
//! not for the plugin.
//!
//! Hence the identity rule: **everything that has state has an `id` assigned
//! by its author.** A position in the tree cannot serve as an id — otherwise
//! inserting a row above an input field moves the focus and the caret in the
//! middle of typing.

use serde::{Deserialize, Serialize};

use crate::style::Style;

/// The semantic role of a piece of text. Size and weight are supplied by the
/// theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TextRole {
    #[default]
    Body,
    /// A section heading.
    Heading,
    /// Small supporting text.
    Caption,
    /// Monospaced: paths, hashes, command output.
    Mono,
}

/// A tone is meaning, not colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    #[default]
    Normal,
    /// Secondary.
    Dim,
    /// The application's accent.
    Accent,
    /// Added, succeeded.
    Success,
    /// Modified, wants attention.
    Warning,
    /// Deleted, irreversible, dangerous.
    Danger,
}

/// Icons are a closed list. A plugin does not bring its own file: otherwise
/// theme, density and alignment stop being the host's concern, and the
/// plugin's panel starts to look alien.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Icon {
    Plus,
    Minus,
    Check,
    Cross,
    Dot,
    Circle,
    Branch,
    Commit,
    File,
    Folder,
    Refresh,
    Undo,
    ChevronRight,
    ChevronDown,
    Warning,
    Trash,
}

/// The kind of a button. Again a role, not a presentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ButtonRole {
    /// The block's main action.
    #[default]
    Primary,
    /// An ordinary one.
    Normal,
    /// Frameless — for dense toolbars.
    Ghost,
}

/// A node of the interface tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Node {
    /// A container. The only layout primitive — everything else is done by the
    /// style.
    Stack {
        #[serde(default, skip_serializing_if = "Style::is_default")]
        style: Style,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        children: Vec<Node>,
    },

    /// Text.
    Text {
        value: String,
        #[serde(default, skip_serializing_if = "TextRole::is_default")]
        role: TextRole,
        #[serde(default, skip_serializing_if = "Tone::is_default")]
        tone: Tone,
        /// Truncate with an ellipsis instead of wrapping.
        #[serde(default, skip_serializing_if = "is_false")]
        ellipsis: bool,
    },

    /// An icon from the host's set.
    Icon {
        icon: Icon,
        #[serde(default, skip_serializing_if = "Tone::is_default")]
        tone: Tone,
    },

    /// A button. A press is an event at human pace, so the plugin takes part
    /// in it; the hover highlight is not, the host draws that itself.
    Button {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<Icon>,
        #[serde(default, skip_serializing_if = "ButtonRole::is_default")]
        role: ButtonRole,
        #[serde(default, skip_serializing_if = "Tone::is_default")]
        tone: Tone,
        #[serde(default = "yes", skip_serializing_if = "is_true")]
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tooltip: Option<String>,
    },

    /// An input field.
    ///
    /// The snapshot **carries no value** — deliberately. The buffer belongs to
    /// the host: a plugin that sends the value along with the tree inevitably
    /// clobbers the character typed while the snapshot was in flight. The
    /// value reaches the plugin inside the action event, and setting it from
    /// outside is possible only through an explicit effect.
    Input {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        multiline: bool,
        /// Which action to invoke on Enter. Without it the field is mute.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        submit: Option<String>,
    },

    /// A collapsible section with a counter and actions in its header.
    ///
    /// Expansion is host state: the plugin learns about it through an event
    /// but does not drive it from the snapshot, otherwise the section would
    /// collapse on every data refresh.
    Group {
        id: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        badge: Option<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        actions: Vec<RowAction>,
        #[serde(default = "yes", skip_serializing_if = "is_true")]
        open_by_default: bool,
        #[serde(default)]
        children: Vec<Node>,
    },

    /// A list of rows. Scrolling, selection and cell reuse belong to the host.
    List {
        id: String,
        #[serde(default)]
        rows: Vec<Row>,
        /// What to show instead of empty space.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        empty: Option<String>,
    },

    /// A divider.
    Divider,
}

fn yes() -> bool {
    true
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

impl TextRole {
    fn is_default(&self) -> bool {
        matches!(self, TextRole::Body)
    }
}

impl Tone {
    fn is_default(&self) -> bool {
        matches!(self, Tone::Normal)
    }
}

impl ButtonRole {
    fn is_default(&self) -> bool {
        matches!(self, ButtonRole::Primary)
    }
}

/// A list row.
///
/// A row is not "just another container": it has selection, expansion, a
/// checkbox and actions that appear on hover, and all of that is driven by the
/// host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Row {
    /// The row's id within the list. Stable between snapshots — the host uses
    /// it to preserve selection and expansion.
    pub id: String,
    /// The row's content. Usually a `Stack` of an icon and some text.
    pub content: Node,
    /// The checkbox. `None` means there is no checkbox; `Some` means the
    /// plugin owns the state, because this is not interface state but its own
    /// data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    /// The actions shown when the row is hovered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<RowAction>,
    /// Nested rows. An empty list means the row does not expand.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Row>,
    /// The row is expandable but its children have not been sent yet: the host
    /// will ask for them with an event once the user expands it. That is how
    /// the commit history avoids dragging along the files of every commit at
    /// once.
    #[serde(default, skip_serializing_if = "is_false")]
    pub lazy: bool,
    /// The indentation depth. The plugin computes it, because the tree may be
    /// a flat list with visual nesting.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub indent: u8,
}

impl Row {
    pub fn new(id: impl Into<String>, content: Node) -> Self {
        Self {
            id: id.into(),
            content,
            checked: None,
            actions: Vec::new(),
            children: Vec::new(),
            lazy: false,
            indent: 0,
        }
    }

    pub fn checked(mut self, v: bool) -> Self {
        self.checked = Some(v);
        self
    }

    pub fn action(mut self, a: RowAction) -> Self {
        self.actions.push(a);
        self
    }

    pub fn lazy(mut self) -> Self {
        self.lazy = true;
        self
    }

    pub fn children(mut self, rows: Vec<Row>) -> Self {
        self.children = rows;
        self
    }

    pub fn indent(mut self, n: u8) -> Self {
        self.indent = n;
        self
    }
}

/// An action in a row or in a section header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowAction {
    pub id: String,
    pub icon: Icon,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    #[serde(default, skip_serializing_if = "Tone::is_default")]
    pub tone: Tone,
}

impl RowAction {
    pub fn new(id: impl Into<String>, icon: Icon) -> Self {
        Self { id: id.into(), icon, tooltip: None, tone: Tone::Normal }
    }

    pub fn tooltip(mut self, t: impl Into<String>) -> Self {
        self.tooltip = Some(t.into());
        self
    }

    pub fn tone(mut self, t: Tone) -> Self {
        self.tone = t;
        self
    }
}

// Shorthands for building the tree. A plugin writes with these rather than
// with enum literals — otherwise the description of a panel drowns in curly
// braces.
impl Node {
    pub fn stack(style: Style, children: Vec<Node>) -> Self {
        Node::Stack { style, children }
    }

    pub fn text(value: impl Into<String>) -> Self {
        Node::Text {
            value: value.into(),
            role: TextRole::Body,
            tone: Tone::Normal,
            ellipsis: false,
        }
    }

    pub fn heading(value: impl Into<String>) -> Self {
        Node::Text {
            value: value.into(),
            role: TextRole::Heading,
            tone: Tone::Normal,
            ellipsis: false,
        }
    }

    pub fn caption(value: impl Into<String>) -> Self {
        Node::Text {
            value: value.into(),
            role: TextRole::Caption,
            tone: Tone::Dim,
            ellipsis: false,
        }
    }

    pub fn mono(value: impl Into<String>) -> Self {
        Node::Text {
            value: value.into(),
            role: TextRole::Mono,
            tone: Tone::Normal,
            ellipsis: false,
        }
    }

    pub fn tone(mut self, t: Tone) -> Self {
        if let Node::Text { tone, .. } | Node::Icon { tone, .. } = &mut self {
            *tone = t;
        }
        self
    }

    pub fn ellipsis(mut self) -> Self {
        if let Node::Text { ellipsis, .. } = &mut self {
            *ellipsis = true;
        }
        self
    }

    pub fn icon(i: Icon) -> Self {
        Node::Icon { icon: i, tone: Tone::Normal }
    }
}
