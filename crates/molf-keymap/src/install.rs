//! Putting loaded bindings into a GPUI application (K3).
//!
//! This is the whole of the host's share of the keymap: GPUI owns the matcher,
//! the chord state and the dispatch tree. What is decided here is only how our
//! bindings live next to the widget library's.

use std::rc::Rc;

use gpui::{
    App, KeyBinding, KeyBindingContextPredicate, KeyBindingMetaIndex, NoAction, SharedString,
};
use molf_settings::problem::{Problem, ProblemKind};

use crate::load::{Binding, Loaded, Source};

/// Replace the bindings this function installed earlier with `loaded`, leaving
/// everybody else's alone. Returns what GPUI refused.
///
/// The widget library binds keys of its own before us — an input field's
/// editing keys, a menu's arrows, `tab` on the window root — and clearing them
/// leaves a dead text field (D14). GPUI can only clear everything, so
/// everything is cleared and the bindings that are not ours are put straight
/// back, in their order, underneath ours. "Ours" is every binding carrying a
/// meta: the library sets none, and we always set one.
///
/// Reinstalling from scratch rather than adding on top is what makes deleting
/// a row of `keymap.json` give the default back without a restart.
pub fn install(cx: &mut App, loaded: &Loaded) -> Vec<Problem> {
    let foreign: Vec<KeyBinding> = cx
        .key_bindings()
        .borrow()
        .bindings()
        .filter(|binding| binding.meta().is_none())
        .cloned()
        .collect();

    let mut problems = Vec::new();
    let mut ours = Vec::new();
    for binding in &loaded.bindings {
        match build(cx, binding) {
            Ok(built) => ours.push(built),
            Err(detail) => problems.push(Problem {
                file: binding.source.file(loaded.platform),
                place: Some(binding.place),
                kind: ProblemKind::Refused { detail },
            }),
        }
    }

    cx.clear_key_bindings();
    cx.bind_keys(foreign);
    cx.bind_keys(ours);
    problems
}

/// `Err` is GPUI's own account, shown verbatim: this crate checked the same
/// things first, so reaching it means the two disagree, and GPUI's words are
/// the useful ones.
fn build(cx: &App, binding: &Binding) -> Result<KeyBinding, String> {
    let action = match &binding.command {
        // GPUI's spelling of "this key does nothing here": it silences
        // bindings of equal or weaker precedence, which the meta below names.
        None => Box::new(NoAction),
        Some(name) => cx
            .build_action(name, binding.args.clone())
            .map_err(|error| format!("{name}: {error}"))?,
    };
    let predicate = binding
        .context
        .as_deref()
        .map(KeyBindingContextPredicate::parse)
        .transpose()
        .map_err(|error| error.to_string())?
        .map(Rc::new);
    let input = binding
        .args
        .as_ref()
        .map(|args| SharedString::from(args.to_string()));

    KeyBinding::load(
        &binding.written,
        action,
        predicate,
        false,
        input,
        cx.keyboard_mapper().as_ref(),
    )
    .map(|built| built.with_meta(meta(binding.source)))
    .map_err(|error| format!("{}: {error}", binding.written))
}

/// GPUI compares metas when a `null` decides what it silences, and there
/// **smaller wins** (`gpui/src/keymap.rs`), so the order of `Source::rank` is
/// turned around.
fn meta(source: Source) -> KeyBindingMetaIndex {
    KeyBindingMetaIndex(Source::User.rank() - source.rank())
}
