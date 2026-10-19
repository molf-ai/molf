//! The model and the effort a chat's agent runs at, as its controls offer
//! them (D362): what Claude Code's `/model` and `/effort` take, how the model
//! it names is called, and which choice is the current one. Shared by the
//! window and the phone, so both say the same thing about the same run.
//!
//! What it rests on: `claude --help` and the command definitions of Claude
//! Code 2.1.302 — `/model [model]` takes an alias for the latest model of a
//! family (`opus`, `sonnet`, `haiku`, `fable`) or `default`; `/effort
//! [low|medium|high|xhigh|max|auto]`, the levels a model allows being a
//! subset. A later version may add a family or a level: the lists are here
//! once, and a word not in them is still shown as the CLI wrote it.

/// The short names `/model` takes, in the order a menu offers them.
pub const MODELS: &[&str] = &["opus", "sonnet", "haiku", "fable"];
/// What `/model` takes to go back to the configured model.
pub const DEFAULT_MODEL: &str = "default";
/// The levels `/effort` takes, lowest first.
pub const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
/// What `/effort` takes to let the CLI choose by the model.
pub const AUTO_EFFORT: &str = "auto";

/// A word the agent's input box gets after `/`: plain lowercase letters,
/// digits and the few marks a model's name has, and nothing that could end
/// the line or start another command.
fn plain(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= 64
        && word.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b'_'))
}

/// What sets the model: `/model sonnet`. `None` for a word that is not a
/// model's name.
pub fn model_command(alias: &str) -> Option<String> {
    plain(alias).then(|| format!("/model {alias}"))
}

/// What sets the effort: `/effort high`. `None` for a word that is not a
/// level.
pub fn effort_command(level: &str) -> Option<String> {
    (EFFORTS.contains(&level) || level == AUTO_EFFORT).then(|| format!("/effort {level}"))
}

/// The family of a model's id, as `/model` names it: `claude-opus-5-5` is
/// `opus`, `claude-3-5-sonnet-20241022` is `sonnet`. `None` for an id of no
/// family in [`MODELS`].
pub fn family(id: &str) -> Option<&'static str> {
    let id = id.split('[').next().unwrap_or(id);
    id.split('-').find_map(|part| MODELS.iter().copied().find(|family| *family == part))
}

/// What a model is called, from its id, where the CLI has not written its
/// product name down: `claude-opus-5-5` is `Opus 5.5`, `claude-sonnet-4-5-
/// 20250929` is `Sonnet 4.5`. A product's name, not a word of the
/// interface: it is the same in every language (D362). An id this does not
/// know the shape of is shown as it is.
pub fn model_label(id: &str) -> String {
    let base = id.split('[').next().unwrap_or(id).trim();
    let Some(family) = family(base) else { return id.to_string() };
    let name = match family {
        "opus" => "Opus",
        "sonnet" => "Sonnet",
        "haiku" => "Haiku",
        "fable" => "Fable",
        _ => return id.to_string(),
    };
    // The version is the numbers around the family's name, without a
    // release date (eight digits).
    let version: Vec<&str> = base
        .trim_start_matches("claude-")
        .split('-')
        .filter(|part| *part != family && !part.is_empty())
        .filter(|part| part.bytes().all(|b| b.is_ascii_digit()) && part.len() < 8)
        .collect();
    if version.is_empty() { name.to_string() } else { format!("{name} {}", version.join(".")) }
}

/// What the chat calls the model it runs on: the product name the CLI wrote
/// down, else one read from the id.
pub fn current_label(model: Option<&str>, name: Option<&str>) -> Option<String> {
    name.map(str::to_string).or_else(|| model.map(model_label))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_models_id_reads_as_its_product_name() {
        assert_eq!(model_label("claude-opus-5-5"), "Opus 5.5");
        assert_eq!(model_label("claude-sonnet-4-5-20250929"), "Sonnet 4.5", "the date dropped");
        assert_eq!(model_label("claude-3-5-sonnet-20241022"), "Sonnet 3.5", "the old order");
        assert_eq!(model_label("claude-haiku-4-5-20251001"), "Haiku 4.5");
        assert_eq!(model_label("claude-opus-5-5[1m]"), "Opus 5.5", "the context's mark");
        assert_eq!(model_label("claude-fable-5-1"), "Fable 5.1");
        assert_eq!(model_label("claude-opus-5"), "Opus 5");
        assert_eq!(model_label("gpt-5.6-sol"), "gpt-5.6-sol", "not ours to name");
        assert_eq!(model_label("<synthetic>"), "<synthetic>");
    }

    #[test]
    fn the_cli_s_own_name_wins() {
        assert_eq!(
            current_label(Some("claude-opus-5-5[1m]"), Some("Opus 5.5 (1M context)")).as_deref(),
            Some("Opus 5.5 (1M context)")
        );
        assert_eq!(current_label(Some("claude-opus-5-5"), None).as_deref(), Some("Opus 5.5"));
        assert_eq!(current_label(None, None), None);
    }

    #[test]
    fn a_family_is_found_wherever_the_id_puts_it() {
        assert_eq!(family("claude-opus-5-5"), Some("opus"));
        assert_eq!(family("claude-3-5-sonnet-20241022"), Some("sonnet"));
        assert_eq!(family("claude-haiku-4-5[1m]"), Some("haiku"));
        assert_eq!(family("claude-instant-1"), None);
    }

    #[test]
    fn commands_take_only_plain_words() {
        assert_eq!(model_command("sonnet").as_deref(), Some("/model sonnet"));
        assert_eq!(model_command("claude-opus-4-8").as_deref(), Some("/model claude-opus-4-8"));
        assert_eq!(model_command("opus\n/clear"), None, "a second command cannot ride along");
        assert_eq!(model_command("Opus"), None);
        assert_eq!(model_command(""), None);
        assert_eq!(effort_command("xhigh").as_deref(), Some("/effort xhigh"));
        assert_eq!(effort_command("auto").as_deref(), Some("/effort auto"));
        assert_eq!(effort_command("turbo"), None);
    }
}
