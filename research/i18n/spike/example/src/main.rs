//! A demo of what the localisation layer actually does.
//!
//! Run it: every line printed is a claim about the mechanism, and the last
//! section proves the part that made us pick this crate — a translation
//! arriving from disk, with no rebuild.

pub mod i18n;
pub mod plugin_example;
pub mod plugin_l10n;

/// What a tab puts on its close button and in the status line.
fn tab_labels(exit_code: Option<i32>, open_tabs: usize) -> Vec<String> {
    vec![
        t!("tab-close"),
        t!("tab-close-tooltip"),
        // Branching lives here, in the code — never inside a string.
        match exit_code {
            Some(code) => t!("agent-exited", code = code),
            None => t!("agent-running"),
        },
        // The plural form is chosen by the catalogue, not by the caller.
        t!("tabs-open", count = open_tabs),
    ]
}

fn show(title: &str) {
    println!("\n── {title} ──");
    for line in tab_labels(Some(130), 5) {
        println!("  {line}");
    }
    println!("  {}", t!("plugin-not-responding", plugin = "scm"));
    // Present only in the English catalogue: everything else falls back to it.
    println!("  {}", t!("pane-split-right"));
}

fn main() {
    println!("(в сборке есть языки: {:?})", i18n::available_languages());
    i18n::follow_system_language();
    show("system language");

    let loaded = i18n::set_language("ru");
    println!("\n(запрошен ru, загружено: {loaded:?})");
    show("после переключения на ru");

    let loaded = i18n::set_language("de");
    println!("\n(запрошен de, которого в сборке нет; загружено: {loaded:?})");
    show("немецкого нет — остаётся английский");

    i18n::set_language("en");
    show("обратно на en");

    // Заодно доказательство про размер: панель плагина реально вызывается,
    // значит её ключи в бинарник попадают — а тексты каталога нет.
    println!("\n── панель плагина (ключи, не текст) ──");
    for label in plugin_example::status_panel("main", 2, false) {
        println!("  {label:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every test here reads strings in a language it just selected, so they
    /// cannot run against each other — see the note on `SWITCHING`.
    pub(crate) fn in_language(tag: &str) -> std::sync::MutexGuard<'static, ()> {
        let guard = i18n::READING.lock().expect("reading lock");
        i18n::set_language(tag);
        guard
    }

    /// The property the whole mechanism is bought for: a typo in the key is a
    /// build error. Uncomment to see
    /// "Perhaps you are looking for: tab-close".
    #[test]
    fn a_missing_key_would_not_compile() {
        // let _ = t!("tab-closee");
        let _english = in_language("en");
        assert_eq!(t!("tab-close"), "Close tab");
    }

    #[test]
    fn plural_forms_come_from_the_catalogue() {
        let _english = in_language("en");
        assert_eq!(t!("tabs-open", count = 1), "1 tab open");
        assert_eq!(t!("tabs-open", count = 5), "5 tabs open");
    }

    #[test]
    fn switching_language_switches_the_strings() {
        let _russian = in_language("ru");
        assert_eq!(t!("tab-close"), "Закрыть вкладку");

        // Russian has three plural forms where English has two, and the
        // catalogue — not the code — is what knows that.
        assert_eq!(t!("tabs-open", count = 1), "1 вкладка открыта");
        assert_eq!(t!("tabs-open", count = 3), "3 вкладки открыты");
        assert_eq!(t!("tabs-open", count = 7), "7 вкладок открыто");
    }

    #[test]
    fn a_missing_translation_falls_back_to_english() {
        let _russian = in_language("ru");
        // `pane-split-right` exists only in the English catalogue.
        assert_eq!(t!("pane-split-right"), "Split right");
    }

    #[test]
    fn substitutions_carry_no_invisible_characters() {
        let _english = in_language("en");
        let line = t!("plugin-not-responding", plugin = "scm");
        assert_eq!(line, "scm is not responding");
        assert!(!line.contains('\u{2068}'), "directional isolate leaked into the string");
    }
}

#[cfg(test)]
mod plugin_tests {
    use std::collections::HashMap;

    use crate::plugin_l10n::{PluginCatalogue, PluginStrings};

    /// What a plugin ships inside its artefact: its own catalogue, in its own
    /// namespace, with English mandatory.
    fn scm() -> PluginCatalogue {
        let mut languages = HashMap::new();
        languages.insert(
            "en".to_string(),
            "commit = Commit staged changes\nrefresh = Refresh\n".to_string(),
        );
        languages.insert("ru".to_string(), "commit = Закоммитить\n".to_string());
        PluginCatalogue { plugin: "scm".to_string(), languages }
    }

    #[test]
    fn the_host_translates_a_plugins_manifest() {
        let mut strings = PluginStrings::default();
        strings.install(&scm(), "ru").expect("install");

        // The command title the palette shows — rendered by the host, while the
        // plugin has not been started at all.
        assert_eq!(strings.manifest_value("scm", "%commit%"), "Закоммитить");
        // Not translated by this plugin → English, per message.
        assert_eq!(strings.manifest_value("scm", "%refresh%"), "Refresh");
        // A literal stays a literal: no schema needed to tell them apart.
        assert_eq!(strings.manifest_value("scm", "Source Control"), "Source Control");
        // A key the plugin forgot to declare is visibly wrong and names itself.
        assert_eq!(strings.manifest_value("scm", "%missing%"), "%missing%");
    }

    #[test]
    fn a_plugin_without_english_is_refused() {
        let mut languages = HashMap::new();
        languages.insert("ru".to_string(), "commit = Закоммитить\n".to_string());
        let broken = PluginCatalogue { plugin: "bad".to_string(), languages };

        let mut strings = PluginStrings::default();
        assert!(strings.install(&broken, "ru").is_err(), "English is the fallback, so it is mandatory");
    }

    #[test]
    fn plugins_cannot_collide_with_each_other_or_with_the_host() {
        let mut other = HashMap::new();
        other.insert("en".to_string(), "commit = Commit to the wiki\n".to_string());
        let wiki = PluginCatalogue { plugin: "wiki".to_string(), languages: other };

        let mut strings = PluginStrings::default();
        strings.install(&scm(), "en").expect("install");
        strings.install(&wiki, "en").expect("install");

        // Same key, two plugins, two answers: the namespace is the plugin id.
        assert_eq!(strings.manifest_value("scm", "%commit%"), "Commit staged changes");
        assert_eq!(strings.manifest_value("wiki", "%commit%"), "Commit to the wiki");
    }
}

#[cfg(test)]
mod plugin_message_tests {
    use std::collections::HashMap;

    use crate::plugin_l10n::{ArgValue, Message, PluginCatalogue, PluginStrings};

    fn scm_with_messages() -> PluginCatalogue {
        let mut languages = HashMap::new();
        languages.insert(
            "en".to_string(),
            concat!(
                "commit = Commit staged changes\n",
                "staged-count = { $count ->\n",
                "    [one] { $count } file staged\n",
                "   *[other] { $count } files staged\n",
                "}\n",
                "on-branch = On branch { $branch }\n",
            )
            .to_string(),
        );
        languages.insert(
            "ru".to_string(),
            concat!(
                "commit = Закоммитить\n",
                "staged-count = { $count ->\n",
                "    [one] { $count } файл подготовлен\n",
                "    [few] { $count } файла подготовлено\n",
                "   *[many] { $count } файлов подготовлено\n",
                "}\n",
                "on-branch = Ветка { $branch }\n",
            )
            .to_string(),
        );
        PluginCatalogue { plugin: "scm".to_string(), languages }
    }

    fn message(key: &str, args: Vec<(&str, ArgValue)>) -> Message {
        Message {
            key: key.to_string(),
            args: args.into_iter().map(|(name, value)| (name.to_string(), value)).collect(),
        }
    }

    #[test]
    fn a_plugin_sends_keys_and_the_host_renders_them() {
        let mut strings = PluginStrings::default();
        strings.install(&scm_with_messages(), "ru").expect("install");

        assert_eq!(strings.render("scm", &message("commit", vec![])), "Закоммитить");

        // The plural form is chosen by the plugin's catalogue in the user's
        // language — three forms in Russian where English has two, and neither
        // the plugin nor the host knows or cares.
        assert_eq!(
            strings.render("scm", &message("staged-count", vec![("count", ArgValue::Number(1.0))])),
            "1 файл подготовлен"
        );
        assert_eq!(
            strings.render("scm", &message("staged-count", vec![("count", ArgValue::Number(3.0))])),
            "3 файла подготовлено"
        );

        // Data — a branch name — passes through untranslated, as data should.
        assert_eq!(
            strings.render(
                "scm",
                &message("on-branch", vec![("branch", ArgValue::Text("main".into()))])
            ),
            "Ветка main"
        );
    }

    #[test]
    fn a_key_a_plugin_never_declared_names_the_culprit() {
        let mut strings = PluginStrings::default();
        strings.install(&scm_with_messages(), "en").expect("install");
        assert_eq!(strings.render("scm", &message("nope", vec![])), "scm:nope");
    }
}

#[cfg(test)]
mod label_tests {
    use std::collections::HashMap;

    use crate::plugin_l10n::{ArgValue, Label, Message, PluginCatalogue, PluginStrings, Standard};

    fn scm() -> PluginCatalogue {
        let mut languages = HashMap::new();
        languages.insert("en".to_string(), "on-branch = On branch { $branch }\n".to_string());
        languages.insert("ru".to_string(), "on-branch = Ветка { $branch }\n".to_string());
        PluginCatalogue { plugin: "scm".to_string(), languages }
    }

    #[test]
    fn three_kinds_of_text_are_told_apart() {
        let _russian = super::tests::in_language("ru");

        let mut strings = PluginStrings::default();
        strings.install(&scm(), "ru").expect("install");

        // 1. The plugin's own message: rendered from the plugin's catalogue.
        let message = Label::Message(Message {
            key: "on-branch".to_string(),
            args: vec![("branch".to_string(), ArgValue::Text("main".to_string()))],
        });
        assert_eq!(strings.render_label("scm", &message), "Ветка main");

        // 2. Data: crosses untouched, in any language.
        let data = Label::Data("feature/wasm-plugins".to_string());
        assert_eq!(strings.render_label("scm", &data), "feature/wasm-plugins");

        // 3. A standard label: the plugin names the role, the host supplies the
        //    word — from the host's catalogue, not the plugin's.
        let cancel = Label::Standard(Standard::Cancel);
        assert_eq!(strings.render_label("scm", &cancel), "Отмена");
    }
}

#[cfg(test)]
mod plugin_language_tests {
    use std::collections::HashMap;

    use crate::plugin_l10n::{Message, PluginCatalogue, PluginStrings};

    fn catalogue() -> PluginCatalogue {
        let mut languages = HashMap::new();
        languages.insert("en".to_string(), "commit = Commit\n".to_string());
        languages.insert("ru".to_string(), "commit = Закоммитить\n".to_string());
        PluginCatalogue { plugin: "scm".to_string(), languages }
    }

    /// The language belongs to the moment of rendering, not to the message —
    /// the lesson Pumpkin pays for by baking a locale into every component.
    #[test]
    fn plugins_follow_the_language_the_application_switches_to() {
        let key = Message { key: "commit".to_string(), args: Vec::new() };

        let mut strings = PluginStrings::default();
        strings.install(&catalogue(), "en").expect("install");
        assert_eq!(strings.render("scm", &key), "Commit");

        strings.set_language("ru").expect("switch");
        assert_eq!(strings.render("scm", &key), "Закоммитить");
        assert_eq!(strings.language(), "ru");

        strings.set_language("en").expect("switch back");
        assert_eq!(strings.render("scm", &key), "Commit");
    }
}

#[cfg(test)]
mod validation_tests {
    use std::collections::HashMap;

    use crate::plugin_l10n::{Fault, PluginCatalogue, validate};

    fn catalogue(entries: &[(&str, &str)]) -> PluginCatalogue {
        let languages: HashMap<String, String> = entries
            .iter()
            .map(|(language, source)| (language.to_string(), source.to_string()))
            .collect();
        PluginCatalogue { plugin: "scm".to_string(), languages }
    }

    #[test]
    fn a_catalogue_without_english_is_refused() {
        let (faults, _) = validate(&catalogue(&[("ru", "commit = Закоммитить\n")]));
        assert_eq!(faults, vec![Fault::NoEnglish]);
    }

    #[test]
    fn a_broken_catalogue_is_refused_whole() {
        let (faults, _) = validate(&catalogue(&[
            ("en", "commit = Commit\n"),
            ("ru", "commit = { $\n"),
        ]));
        assert!(
            matches!(faults.as_slice(), [Fault::Unparsable { language, .. }] if language == "ru"),
            "{faults:?}"
        );
    }

    #[test]
    fn a_translation_that_substitutes_differently_is_a_fault() {
        // The failure this catches: Russian says { $file } where English says
        // { $count }, so the sentence renders with a hole in it — and nothing
        // else in the stack would notice.
        let (faults, _) = validate(&catalogue(&[
            ("en", "staged = { $count } staged\n"),
            ("ru", "staged = { $file } подготовлено\n"),
        ]));
        assert!(
            matches!(faults.as_slice(), [Fault::ArgumentsDiffer { key, .. }] if key == "staged"),
            "{faults:?}"
        );
    }

    #[test]
    fn a_translation_of_a_message_that_is_gone_is_a_fault() {
        let (faults, _) = validate(&catalogue(&[
            ("en", "commit = Commit\n"),
            ("ru", "commit = Закоммитить\npush = Отправить\n"),
        ]));
        assert!(
            matches!(faults.as_slice(), [Fault::Orphaned { key, .. }] if key == "push"),
            "{faults:?}"
        );
    }

    /// An incomplete translation is not a fault — falling back per message is
    /// the normal mode of the whole design, not an exception. Every platform
    /// surveyed relies on it, and none blocks publishing over it.
    #[test]
    fn an_incomplete_translation_is_reported_not_refused() {
        let (faults, untranslated) = validate(&catalogue(&[
            ("en", "commit = Commit\npush = Push\n"),
            ("ru", "commit = Закоммитить\n"),
        ]));
        assert!(faults.is_empty(), "{faults:?}");
        assert_eq!(untranslated.len(), 1);
        assert_eq!(untranslated[0].language, "ru");
        assert_eq!(untranslated[0].keys, vec!["push".to_string()]);
    }
}

#[cfg(test)]
mod author_view_tests {
    use std::collections::HashMap;

    use crate::{plugin_example, plugin_l10n::{PluginCatalogue, PluginStrings, validate}};

    /// The plugin's artefact carries its catalogues; here they are read from
    /// the same files the SDK generated the message functions from.
    fn scm_catalogue() -> PluginCatalogue {
        let mut languages = HashMap::new();
        languages.insert(
            "en".to_string(),
            include_str!("../plugin-example/i18n/en.ftl").to_string(),
        );
        languages.insert(
            "ru".to_string(),
            include_str!("../plugin-example/i18n/ru.ftl").to_string(),
        );
        PluginCatalogue { plugin: "scm".to_string(), languages }
    }

    #[test]
    fn the_authors_panel_renders_in_the_users_language() {
        let _russian = super::tests::in_language("ru");

        // 1. The host checks the catalogue at install time.
        let catalogue = scm_catalogue();
        let (faults, untranslated) = validate(&catalogue);
        assert!(faults.is_empty(), "{faults:?}");
        assert!(untranslated.is_empty(), "this plugin translated everything");

        let mut strings = PluginStrings::default();
        strings.install(&catalogue, "ru").expect("install");

        // 2. The author's code names messages; the host renders them.
        let panel = plugin_example::status_panel("main", 3, false);
        let rendered: Vec<String> =
            panel.iter().map(|label| strings.render_label("scm", label)).collect();

        assert_eq!(
            rendered,
            vec![
                "Ветка main".to_string(),               // своё сообщение + данные
                "3 файла подготовлено".to_string(),      // форма выбрана каталогом
                "main".to_string(),                      // данные, не переведены
                "Сначала напишите сообщение коммита".to_string(),
                "Отмена".to_string(),                    // слово хоста, не плагина
            ]
        );
    }

    #[test]
    fn the_same_panel_in_english() {
        let _english = super::tests::in_language("en");

        let mut strings = PluginStrings::default();
        strings.install(&scm_catalogue(), "en").expect("install");

        let panel = plugin_example::status_panel("main", 1, true);
        let rendered: Vec<String> =
            panel.iter().map(|label| strings.render_label("scm", label)).collect();

        assert_eq!(
            rendered,
            vec![
                "On branch main".to_string(),
                "1 file staged".to_string(),   // singular, chosen by the catalogue
                "main".to_string(),
                "Cancel".to_string(),
            ]
        );
    }
}

#[cfg(test)]
mod standard_with_arguments_tests {
    use std::collections::HashMap;

    use crate::plugin_l10n::{Label, PluginCatalogue, PluginStrings, Standard};

    fn strings(language: &str) -> PluginStrings {
        let mut languages = HashMap::new();
        languages.insert("en".to_string(), "noop = noop\n".to_string());
        let catalogue = PluginCatalogue { plugin: "scm".to_string(), languages };
        let mut strings = PluginStrings::default();
        strings.install(&catalogue, language).expect("install");
        strings
    }

    /// A standard label with an argument: the plugin supplies the data, the
    /// host supplies the sentence — including its grammar.
    #[test]
    fn the_host_owns_the_sentence_the_plugin_owns_the_data() {
        let _russian = super::tests::in_language("ru");
        let strings = strings("ru");

        let delete = Label::Standard(Standard::DeleteItem("README.md".to_string()));
        assert_eq!(strings.render_label("scm", &delete), "Удалить README.md?");

        // Three forms in Russian, two in English, and the plugin knows about
        // neither: it sent a number.
        assert_eq!(
            strings.render_label("scm", &Label::Standard(Standard::CloseTabs(1.0))),
            "Закрыть 1 вкладку?"
        );
        assert_eq!(
            strings.render_label("scm", &Label::Standard(Standard::CloseTabs(3.0))),
            "Закрыть 3 вкладки?"
        );
        assert_eq!(
            strings.render_label("scm", &Label::Standard(Standard::CloseTabs(7.0))),
            "Закрыть 7 вкладок?"
        );
    }

    #[test]
    fn the_same_calls_in_english() {
        let _english = super::tests::in_language("en");
        let strings = strings("en");

        assert_eq!(
            strings.render_label("scm", &Label::Standard(Standard::DeleteItem("README.md".into()))),
            "Delete README.md?"
        );
        assert_eq!(
            strings.render_label("scm", &Label::Standard(Standard::CloseTabs(1.0))),
            "Close 1 tab?"
        );
        assert_eq!(
            strings.render_label("scm", &Label::Standard(Standard::CloseTabs(4.0))),
            "Close 4 tabs?"
        );
    }
}
