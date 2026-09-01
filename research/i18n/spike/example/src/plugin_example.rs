//! What the plugin author actually writes.
//!
//! Everything below is the author's code. Note what is *not* in it: no
//! catalogue loading, no language, no localisation library, no strings. The
//! author names messages; the host renders them.

/// The author's entire localisation setup: one line.
///
/// The macro reads `i18n/*.ftl` while the compiler expands it, checks the
/// translations against English, and emits one typed function per message.
/// A typo stops being a runtime surprise: `messages::staged_conut(3.0)` is a
/// missing function and `messages::staged_count("three")` is a type error.
pub mod messages {
    use crate::plugin_l10n::{ArgValue, Message};

    molf_messages_macro::messages!("plugin-example/i18n");
}

use crate::plugin_l10n::{Label, Standard};

/// The panel this plugin draws: a branch line, a count, a warning, and two
/// buttons — one of them a word the host already owns.
pub fn status_panel(branch: &str, staged: usize, message_written: bool) -> Vec<Label> {
    let mut panel = vec![
        // The plugin's own message, with data substituted into it.
        Label::Message(messages::on_branch(branch)),
        // A count: the plural form is picked by the catalogue in the user's
        // language, and the author writes nothing about grammar.
        Label::Message(messages::staged_count(staged as f64)),
        // Raw data — a branch name is not a sentence and is never translated.
        Label::Data(branch.to_string()),
    ];

    if !message_written {
        panel.push(Label::Message(messages::commit_empty()));
    }

    // A word the host owns. The author names the role, not the text — the same
    // way they already name a tone instead of a colour.
    panel.push(Label::Standard(Standard::Cancel));
    panel
}
