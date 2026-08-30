//! What the panel looks like. Form only — not a single colour, not a single
//! pixel.
//!
//! This is where it shows what the vocabulary of primitives was started for: a
//! file row is a `Stack` with a direction, a gap and a stretch, not a "node of
//! kind FileInList" that the host would have had to introduce separately. The
//! host knows nothing about git.

use molf_contract::{
    Align, Border, ButtonRole, Edges, Icon, Justify, Length, Node, Row, RowAction, Space, Style,
    Surface, Tone,
};

use crate::app::App;
use crate::git::{Change, Commit};

/// The tone for a status letter. Meaning, not colour: it is the theme that
/// makes "added" green.
fn tone_of(code: char) -> Tone {
    match code {
        'A' | '?' => Tone::Success,
        'D' => Tone::Danger,
        'U' => Tone::Warning,
        _ => Tone::Accent,
    }
}

fn icon_of(code: char) -> Icon {
    match code {
        'A' | '?' => Icon::Plus,
        'D' => Icon::Trash,
        'U' => Icon::Warning,
        _ => Icon::Dot,
    }
}

/// The file name and its path, in two different text roles, as in VSCode's
/// Source Control: the name is readable, the path is dimmed.
fn file_row_content(change: &Change) -> Node {
    let (dir, name) = match change.path.rfind('/') {
        Some(i) => (&change.path[..=i], &change.path[i + 1..]),
        None => ("", change.path.as_str()),
    };
    Node::stack(
        Style::row().gap(Space::Xs).align(Align::Baseline),
        vec![
            Node::icon(icon_of(change.code)).tone(tone_of(change.code)),
            Node::text(name).ellipsis(),
            Node::stack(
                Style::row().grow().justify(Justify::End).gap(Space::Xs),
                vec![
                    Node::caption(dir).ellipsis(),
                    Node::caption(change.label()).tone(tone_of(change.code)),
                ],
            ),
        ],
    )
}

fn commit_row_content(commit: &Commit) -> Node {
    Node::stack(
        Style::col().gap(Space::Hair),
        vec![
            Node::stack(
                Style::row().gap(Space::Xs).align(Align::Baseline),
                vec![
                    Node::icon(Icon::Commit).tone(Tone::Dim),
                    Node::text(&commit.subject).ellipsis(),
                ],
            ),
            Node::stack(
                Style::row().gap(Space::Xs),
                vec![
                    Node::mono(&commit.short).tone(Tone::Accent),
                    Node::caption(&commit.author),
                    Node::caption(&commit.when),
                ],
            ),
        ],
    )
}

/// The "show more" button, shown when the list did not fit into the window.
///
/// The window is not there for looks: a snapshot has to fit under the message
/// cap by construction. The first trial on this repository produced 137,848 B
/// against a cap of 131,072 — a hundred files and the whole history at once.
fn more_button(id: &str, total: usize, shown: usize) -> Option<Node> {
    if total <= shown {
        return None;
    }
    Some(Node::stack(
        Style::row().justify(Justify::Center).pad(Edges::all(Space::Hair)),
        vec![Node::Button {
            id: id.to_string(),
            label: Some(format!("Ещё {} из {}", total - shown, total)),
            icon: Some(Icon::ChevronDown),
            role: ButtonRole::Ghost,
            tone: Tone::Dim,
            enabled: true,
            tooltip: None,
        }],
    ))
}

/// The panel as a whole.
pub fn panel(app: &App) -> Node {
    let staged: Vec<&Change> = app.changes.iter().filter(|c| c.staged).collect();
    let unstaged: Vec<&Change> = app.changes.iter().filter(|c| !c.staged).collect();

    let mut sections: Vec<Node> = Vec::new();

    // The header: the branch and the refresh.
    sections.push(Node::stack(
        Style::row()
            .gap(Space::Xs)
            .align(Align::Center)
            .pad(Edges::xy(Space::Sm, Space::Xs))
            .border(Border::Bottom),
        vec![
            Node::icon(Icon::Branch).tone(Tone::Accent),
            Node::text(&app.branch),
            Node::stack(
                Style::row().grow().justify(Justify::End),
                vec![Node::Button {
                    id: "refresh".into(),
                    label: None,
                    icon: Some(Icon::Refresh),
                    role: ButtonRole::Ghost,
                    tone: Tone::Normal,
                    enabled: !app.busy,
                    tooltip: Some("Обновить".into()),
                }],
            ),
        ],
    ));

    // The message field and the commit button.
    //
    // The snapshot carries no value, deliberately: the buffer belongs to the
    // host, and the plugin learns the text only from the press event. That is
    // why the button does not grey out on an empty field — instead the plugin
    // answers with a message. This is an honest contract boundary and not an
    // omission: a snapshot carrying the value would clobber the character
    // typed while it was in flight.
    let checked = app.checked.len();
    let commit_label = if checked > 0 {
        format!("Закоммитить отмеченные ({checked})")
    } else if !staged.is_empty() {
        format!("Закоммитить проиндексированные ({})", staged.len())
    } else {
        "Закоммитить".to_string()
    };
    sections.push(Node::stack(
        Style::col().gap(Space::Xs).pad(Edges::all(Space::Sm)),
        vec![
            Node::Input {
                id: "message".into(),
                placeholder: Some("Сообщение коммита".into()),
                multiline: true,
                submit: Some("commit".into()),
            },
            Node::Button {
                id: "commit".into(),
                label: Some(commit_label),
                icon: Some(Icon::Check),
                role: ButtonRole::Primary,
                tone: Tone::Normal,
                enabled: !app.busy && (checked > 0 || !staged.is_empty()),
                tooltip: Some("Enter в поле сообщения делает то же самое".into()),
            },
        ],
    ));

    if let Some(err) = &app.error {
        sections.push(Node::stack(
            Style::row()
                .gap(Space::Xs)
                .pad(Edges::all(Space::Sm))
                .surface(Surface::Sunken)
                .radius(molf_contract::Radius::Sm),
            vec![
                Node::icon(Icon::Warning).tone(Tone::Danger),
                Node::text(err).tone(Tone::Danger),
            ],
        ));
    }

    // The staged files.
    sections.push(Node::Group {
        id: "g-staged".into(),
        title: "Проиндексировано".into(),
        badge: Some(staged.len() as u32),
        actions: if staged.is_empty() {
            vec![]
        } else {
            vec![RowAction::new("unstage-all", Icon::Minus).tooltip("Убрать всё из индекса")]
        },
        open_by_default: true,
        children: vec![Node::List {
            id: "staged".into(),
            rows: staged
                .iter()
                .take(app.shown_staged)
                .map(|c| {
                    Row::new(format!("s:{}", c.path), file_row_content(c))
                        .checked(app.checked.contains(&c.path))
                        .action(RowAction::new("unstage", Icon::Minus).tooltip("Убрать из индекса"))
                })
                .collect(),
            empty: Some("Нет проиндексированных изменений".into()),
        }]
        .into_iter()
        .chain(more_button(
            "more-staged",
            staged.len(),
            app.shown_staged,
        ))
        .collect(),
    });

    // The changes.
    sections.push(Node::Group {
        id: "g-changes".into(),
        title: "Изменения".into(),
        badge: Some(unstaged.len() as u32),
        actions: if unstaged.is_empty() {
            vec![]
        } else {
            vec![RowAction::new("stage-all", Icon::Plus).tooltip("Проиндексировать всё")]
        },
        open_by_default: true,
        children: vec![Node::List {
            id: "changes".into(),
            rows: unstaged
                .iter()
                .take(app.shown_unstaged)
                .map(|c| {
                    Row::new(format!("u:{}", c.path), file_row_content(c))
                        .checked(app.checked.contains(&c.path))
                        .action(RowAction::new("stage", Icon::Plus).tooltip("Проиндексировать"))
                        .action(
                            RowAction::new("discard", Icon::Undo)
                                .tooltip("Откатить изменения файла")
                                .tone(Tone::Danger),
                        )
                })
                .collect(),
            empty: Some("Рабочее дерево чистое".into()),
        }]
        .into_iter()
        .chain(more_button(
            "more-unstaged",
            unstaged.len(),
            app.shown_unstaged,
        ))
        .collect(),
    });

    // The history. The rows are marked lazy: a commit's files are requested
    // when the row is expanded rather than up front — otherwise the snapshot
    // would grow to the size of the whole history.
    sections.push(Node::Group {
        id: "g-commits".into(),
        title: "История".into(),
        badge: Some(app.commits.len() as u32),
        actions: vec![],
        open_by_default: true,
        children: vec![Node::List {
            id: "commits".into(),
            rows: app
                .commits
                .iter()
                .take(app.shown)
                .map(|c| {
                    let mut row = Row::new(c.sha.clone(), commit_row_content(c));
                    match app.commit_files.get(&c.sha) {
                        Some(files) => {
                            row = row.children(
                                files
                                    .iter()
                                    .map(|f| {
                                        Row::new(
                                            format!("{}:{}", c.sha, f.path),
                                            file_row_content(f),
                                        )
                                        .indent(1)
                                    })
                                    .collect(),
                            );
                        }
                        None => row = row.lazy(),
                    }
                    row
                })
                .collect(),
            empty: Some("Истории нет".into()),
        }],
    });

    // The window button. While the history does not fit whole, we show it in
    // portions — the simplest form of paging, and it is honestly visible to
    // the human instead of being hidden inside a truncated snapshot.
    if app.commits.len() > app.shown {
        sections.push(Node::stack(
            Style::row().justify(Justify::Center).pad(Edges::all(Space::Xs)),
            vec![Node::Button {
                id: "more".into(),
                label: Some(format!(
                    "Показать ещё ({} из {})",
                    app.shown,
                    app.commits.len()
                )),
                icon: Some(Icon::ChevronDown),
                role: ButtonRole::Ghost,
                tone: Tone::Dim,
                enabled: true,
                tooltip: None,
            }],
        ));
    }

    Node::stack(
        Style::col().gap(Space::Xs).width(Length::Fill).scroll(),
        sections,
    )
}

/// The line in the status bar: the branch and how much has changed in total.
pub fn status(app: &App) -> molf_contract::StatusItem {
    molf_contract::StatusItem {
        text: if app.changes.is_empty() {
            app.branch.clone()
        } else {
            format!("{} · {}", app.branch, app.changes.len())
        },
        icon: Some(Icon::Branch),
        tone: if app.error.is_some() { Tone::Danger } else { Tone::Normal },
        action: Some("refresh".into()),
    }
}
