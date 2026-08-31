//! What a plugin author actually writes against.
//!
//! The generated bindings are an arena of nodes and a raw component export;
//! this crate turns them into a tree builder and a trait. Nothing here is
//! clever — it is exactly the layer that keeps the contract's shape out of the
//! author's way, and it is the reason the contract may stay flat.

wit_bindgen::generate!({
    path: "../wit",
    world: "plugin",
});

pub use molf::plugin::host;
pub use molf::plugin::ui::{
    Border, Button, Direction, Group, Icon, Input, Kind, Node, Row, RowAction, Snapshot, Space,
    StatusItem, Style, Text, TextRole, Tone,
};
pub use molf::plugin::events::{ActionEvent, ExpandEvent, InputValue, RowEvent, ToggleEvent};

/// The single instance, built on first use. A plugin is a singleton by nature:
/// there is one panel and one conversation with the host.
static mut PLUGIN: Option<Box<dyn Plugin>> = None;

unsafe extern "Rust" {
    /// Defined by the `plugin!` macro in the author's crate. Linking against a
    /// name is what lets the export live here while the type lives there — and
    /// a plugin that forgets the macro fails to link, not at runtime.
    fn __molf_build_plugin() -> Box<dyn Plugin>;
}

fn instance() -> &'static mut dyn Plugin {
    #[allow(static_mut_refs)]
    unsafe {
        if PLUGIN.is_none() {
            PLUGIN = Some(__molf_build_plugin());
        }
        PLUGIN.as_deref_mut().unwrap()
    }
}

struct Component;

impl Guest for Component {
    /// The whole export, written once for every plugin there will ever be:
    /// hand the event over, then ask for the panel. The author cannot forget
    /// to redraw, because redrawing is not their call to make.
    fn handle(event: Event) -> View {
        let plugin = instance();
        plugin.on(event);
        let mut ui = Ui::new();
        let root = plugin.view(&mut ui);
        View { panel: ui.finish(root), status: plugin.status() }
    }
}

export!(Component);

/// A panel under construction.
///
/// The author writes a tree; the arena is filled in as a side effect, and
/// indices never leave this file.
#[derive(Default)]
pub struct Ui {
    nodes: Vec<Node>,
}

/// A node already placed in the arena.
#[derive(Clone, Copy)]
pub struct At(u32);

impl Ui {
    pub fn new() -> Self {
        Self::default()
    }

    fn push(&mut self, kind: Kind, children: Vec<u32>) -> At {
        self.nodes.push(Node { kind, children });
        At((self.nodes.len() - 1) as u32)
    }

    fn ids(children: impl IntoIterator<Item = At>) -> Vec<u32> {
        children.into_iter().map(|a| a.0).collect()
    }

    // --- text ---

    pub fn text(&mut self, value: impl Into<String>) -> At {
        self.styled_text(value, TextRole::Body, Tone::Normal)
    }

    pub fn caption(&mut self, value: impl Into<String>) -> At {
        self.styled_text(value, TextRole::Caption, Tone::Dim)
    }

    pub fn mono(&mut self, value: impl Into<String>) -> At {
        self.styled_text(value, TextRole::Mono, Tone::Accent)
    }

    pub fn toned(&mut self, value: impl Into<String>, tone: Tone) -> At {
        self.styled_text(value, TextRole::Body, tone)
    }

    pub fn styled_text(&mut self, value: impl Into<String>, role: TextRole, tone: Tone) -> At {
        self.push(
            Kind::Label(Text { value: value.into(), role, tone, ellipsis: true }),
            vec![],
        )
    }

    // --- ornament ---

    pub fn glyph(&mut self, icon: Icon, tone: Tone) -> At {
        self.push(Kind::Glyph((icon, tone)), vec![])
    }

    pub fn divider(&mut self) -> At {
        self.push(Kind::Divider, vec![])
    }

    // --- controls ---

    pub fn icon_button(&mut self, id: impl Into<String>, icon: Icon) -> At {
        self.push(
            Kind::Press(Button {
                id: id.into(),
                label: None,
                glyph: Some(icon),
                tone: Tone::Normal,
                enabled: true,
                tooltip: None,
            }),
            vec![],
        )
    }

    pub fn button(&mut self, id: impl Into<String>, label: impl Into<String>) -> At {
        self.push(
            Kind::Press(Button {
                id: id.into(),
                label: Some(label.into()),
                glyph: None,
                tone: Tone::Normal,
                enabled: true,
                tooltip: None,
            }),
            vec![],
        )
    }

    pub fn field(&mut self, id: impl Into<String>, placeholder: impl Into<String>) -> At {
        self.push(
            Kind::Field(Input {
                id: id.into(),
                placeholder: Some(placeholder.into()),
                multiline: false,
                submit: None,
            }),
            vec![],
        )
    }

    // --- rows and sections ---

    /// A plain row: id plus whatever it shows.
    pub fn row(&mut self, id: impl Into<String>, children: impl IntoIterator<Item = At>) -> At {
        self.row_full(RowSpec::new(id), children)
    }

    /// A row with checkbox, actions or expansion.
    pub fn row_full(&mut self, spec: RowSpec, children: impl IntoIterator<Item = At>) -> At {
        let kids = Self::ids(children);
        self.push(
            Kind::Item(Row {
                id: spec.id,
                actions: spec.actions,
                checked: spec.checked,
                expandable: spec.expandable,
                open: spec.open,
            }),
            kids,
        )
    }

    pub fn section(&mut self, spec: SectionSpec, children: impl IntoIterator<Item = At>) -> At {
        let kids = Self::ids(children);
        self.push(
            Kind::Section(Group {
                id: spec.id,
                title: spec.title,
                badge: spec.badge,
                actions: spec.actions,
                open: spec.open,
            }),
            kids,
        )
    }

    // --- layout ---

    pub fn column(&mut self, gap: Space, children: impl IntoIterator<Item = At>) -> At {
        self.stack(Direction::Column, gap, children)
    }

    pub fn line(&mut self, gap: Space, children: impl IntoIterator<Item = At>) -> At {
        self.stack(Direction::Row, gap, children)
    }

    fn stack(
        &mut self,
        dir: Direction,
        gap: Space,
        children: impl IntoIterator<Item = At>,
    ) -> At {
        let kids = Self::ids(children);
        self.push(
            Kind::Stack(Style {
                dir,
                gap,
                grow: false,
                pad: Space::None,
                border: Border::None,
            }),
            kids,
        )
    }

    /// A row that takes the remaining width — for pushing things to the right.
    pub fn spread(&mut self, gap: Space, children: impl IntoIterator<Item = At>) -> At {
        let kids = Self::ids(children);
        self.push(
            Kind::Stack(Style {
                dir: Direction::Row,
                gap,
                grow: true,
                pad: Space::None,
                border: Border::None,
            }),
            kids,
        )
    }

    pub fn header(&mut self, gap: Space, children: impl IntoIterator<Item = At>) -> At {
        let kids = Self::ids(children);
        self.push(
            Kind::Stack(Style {
                dir: Direction::Row,
                gap,
                grow: false,
                pad: Space::Sm,
                border: Border::Bottom,
            }),
            kids,
        )
    }

    /// Finish the panel. Anything not reachable from `root` is dropped.
    pub fn finish(self, root: At) -> Snapshot {
        Snapshot { nodes: self.nodes, root: root.0 }
    }
}

/// How a row is put together. A builder, because a row has six knobs and
/// naming them at the call site is what keeps the code readable.
pub struct RowSpec {
    id: String,
    actions: Vec<RowAction>,
    checked: Option<bool>,
    expandable: bool,
    open: bool,
}

impl RowSpec {
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into(), actions: Vec::new(), checked: None, expandable: false, open: false }
    }

    pub fn action(mut self, id: impl Into<String>, glyph: Icon, tooltip: &str) -> Self {
        self.actions.push(RowAction {
            id: id.into(),
            glyph,
            tooltip: Some(tooltip.to_string()),
        });
        self
    }

    pub fn checkbox(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    pub fn expandable(mut self, open: bool) -> Self {
        self.expandable = true;
        self.open = open;
        self
    }
}

/// The same for a section header.
pub struct SectionSpec {
    id: String,
    title: String,
    badge: Option<u32>,
    actions: Vec<RowAction>,
    open: bool,
}

impl SectionSpec {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self { id: id.into(), title: title.into(), badge: None, actions: Vec::new(), open: true }
    }

    pub fn badge(mut self, count: usize) -> Self {
        self.badge = Some(count as u32);
        self
    }

    pub fn action(mut self, id: impl Into<String>, glyph: Icon, tooltip: &str) -> Self {
        self.actions.push(RowAction {
            id: id.into(),
            glyph,
            tooltip: Some(tooltip.to_string()),
        });
        self
    }
}

// --- talking to the host ---

/// Run a program and get its output, or the first line of its complaint.
pub fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let out = host::run(program, &args)?;
    if out.code != 0 {
        return Err(out.stderr.lines().next().unwrap_or("command failed").to_string());
    }
    Ok(out.stdout)
}

pub fn notify(text: &str, tone: Tone) {
    host::notify(text, tone);
}

/// Clear or pre-fill one of this plugin's fields.
pub fn set_input(id: &str, value: &str) {
    host::set_input(id, value);
}

/// Pull one field's value out of an event.
pub fn input_value(inputs: &[InputValue], id: &str) -> String {
    inputs
        .iter()
        .find(|i| i.id == id)
        .map(|i| i.value.trim().to_string())
        .unwrap_or_default()
}

/// What every plugin implements.
pub trait Plugin {
    fn new() -> Self
    where
        Self: Sized;

    /// React to an event. The panel is asked for separately, so a handler that
    /// changes nothing does not have to think about drawing.
    fn on(&mut self, event: Event);

    /// Describe the panel as it is now.
    fn view(&self, ui: &mut Ui) -> At;

    /// Contribute a line to the status bar. Optional.
    fn status(&self) -> Option<StatusItem> {
        None
    }
}

/// Register a type as this module's plugin.
///
/// Everything else — the component export, keeping the instance between calls,
/// asking for a fresh panel after each event — already lives in the SDK.
#[macro_export]
macro_rules! plugin {
    ($ty:ty) => {
        #[unsafe(no_mangle)]
        fn __molf_build_plugin() -> ::std::boxed::Box<dyn $crate::Plugin> {
            ::std::boxed::Box::new(<$ty as $crate::Plugin>::new())
        }
    };
}
