//! What the tray shows, made from what it knows (TR9, TR10; D410): the
//! counts beside the icon, and the menu — the sessions that need the
//! person, the agents at work, the turns finished while nobody looked, each
//! under its project; the Claude Code limits; what can be done. Nothing
//! here draws: `macos.rs` and `linux.rs` do, from the same `Menu`, so the
//! rules are tested once.

use std::time::{Duration, SystemTime};

use molf_core::accounts::{Level, level, rounded, stale_minutes};
use molf_proto::{AgentState, InWindow, UsageReport};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::t;

/// How many rows one section shows; the rest is a line that says how many
/// more, and a click on it opens the window, where the whole list is.
pub const ROWS: usize = 8;
/// How much of a session's name a row shows, in characters as a person
/// counts them: a menu as wide as the screen is a menu nobody reads.
pub const TITLE: usize = 44;
/// How much of a project's name its line shows.
pub const PROJECT: usize = 28;

/// An agent the tray lists: of this daemon, or of another host the
/// window knows (D411).
#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    /// What a click on its row shows.
    pub target: InWindow,
    /// The host's name when it is another one than this machine.
    pub host: Option<String>,
    /// The project's name as the window's list files it; empty for "Other".
    pub project: String,
    /// The session's name (S4).
    pub name: String,
    pub state: AgentState,
    pub seen: bool,
    pub background: u16,
    /// Since when it has been so, as far as anybody saw.
    pub since: Option<SystemTime>,
}

/// A host's Claude Code limits: the account new runs there start on, as
/// its daemon last had them.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    /// What the host is called (D218), this machine too: said only when
    /// several hosts have limits.
    pub host: String,
    pub report: UsageReport,
}

/// Everything the tray knows, as a platform is handed it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    /// This daemon's sessions, agents or not.
    pub sessions: usize,
    pub agents: Vec<Agent>,
    pub limits: Vec<Limits>,
    /// `tray.counts` (D413): the text beside the icon.
    pub counts: bool,
}

/// The three kinds of rows, in the order the menu shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Waiting for the person, seen or not: it waits for an answer, not a
    /// look (TR5).
    NeedsYou,
    Working,
    /// A turn finished nobody has looked at yet (S10).
    Finished,
}

impl Kind {
    fn of(agent: &Agent) -> Option<Kind> {
        match (agent.state, agent.seen) {
            (AgentState::Waiting, _) => Some(Kind::NeedsYou),
            (AgentState::Working, _) => Some(Kind::Working),
            (AgentState::Done | AgentState::Present, _) if agent.background > 0 => Some(Kind::Working),
            (AgentState::Done, false) => Some(Kind::Finished),
            _ => None,
        }
    }

    pub fn title(self) -> String {
        match self {
            Kind::NeedsYou => t!("tray-needs-you"),
            Kind::Working => t!("tray-working"),
            Kind::Finished => t!("tray-finished"),
        }
    }

    /// The mark a row of the kind starts with, and the count beside the
    /// icon: drawn, not said, so not a word of the catalogue.
    pub fn glyph(self) -> &'static str {
        match self {
            Kind::NeedsYou => "●",
            Kind::Working => "◌",
            Kind::Finished => "✓",
        }
    }
}

/// How many of each kind there are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub needs_you: usize,
    pub working: usize,
    pub finished: usize,
}

impl Counts {
    pub fn of(view: &View) -> Counts {
        let mut counts = Counts::default();
        for agent in &view.agents {
            match Kind::of(agent) {
                Some(Kind::NeedsYou) => counts.needs_you += 1,
                Some(Kind::Working) => counts.working += 1,
                Some(Kind::Finished) => counts.finished += 1,
                None => {}
            }
        }
        counts
    }

    /// Something wants a look (TR5): the dot when the counts are off.
    pub fn attention(&self) -> bool {
        self.needs_you > 0 || self.finished > 0
    }
}

/// One piece of the text beside the icon: a mark and its count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub kind: Kind,
    pub count: usize,
}

impl Part {
    /// "◌3": the platforms draw the mark and the count apart.
    #[cfg(test)]
    pub fn text(&self) -> String {
        format!("{}{}", self.kind.glyph(), self.count)
    }
}

/// The text beside the icon (D410): "◌3 ●1 ✓2" — at work, waiting for
/// the person, finished unseen — each only when there is one; nothing at
/// all when nothing goes on, and the icon is the icon alone.
pub fn bar(counts: Counts) -> Vec<Part> {
    [(Kind::Working, counts.working), (Kind::NeedsYou, counts.needs_you), (Kind::Finished, counts.finished)]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(kind, count)| Part { kind, count })
        .collect()
}

/// What the bar's text says, as a sentence: for a tooltip and a screen
/// reader, which read "◌3" as nothing.
pub fn bar_sentence(counts: Counts) -> Option<String> {
    let parts: Vec<String> = [
        (counts.working > 0).then(|| t!("tray-count-working", count = counts.working)),
        (counts.needs_you > 0).then(|| t!("tray-count-needs-you", count = counts.needs_you)),
        (counts.finished > 0).then(|| t!("tray-count-finished", count = counts.finished)),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// The menu, as the platforms draw it.
#[derive(Debug, Clone, PartialEq)]
pub struct Menu {
    /// Only the kinds that have rows, in [`Kind`]'s order.
    pub sections: Vec<Section>,
    pub limits: Vec<LimitLine>,
    /// This daemon's sessions, for the line said when no agent is listed.
    pub sessions: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub kind: Kind,
    pub groups: Vec<Group>,
    /// Rows left out past [`ROWS`].
    pub more: usize,
}

/// A project's rows within a section.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub label: String,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub target: InWindow,
    pub title: String,
    pub background: bool,
    pub status: Option<String>,
    /// How long it has been so: "4m". `None` when nobody saw it begin.
    pub age: Option<String>,
}

impl Row {
    pub fn glyph(&self, kind: Kind) -> &'static str {
        if self.background { "✓◌" } else { kind.glyph() }
    }
}

/// A host's limits in one line.
#[derive(Debug, Clone, PartialEq)]
pub struct LimitLine {
    pub text: String,
    /// The fuller of the two, for the colour.
    pub level: Level,
    /// "As of 40 min ago" for an answer that old.
    pub stale: Option<String>,
}

/// The menu for `view` at `now`.
pub fn menu(view: &View, now: SystemTime) -> Menu {
    let mut sections = Vec::new();
    for kind in [Kind::NeedsYou, Kind::Working, Kind::Finished] {
        let mut agents: Vec<&Agent> = view.agents.iter().filter(|agent| Kind::of(agent) == Some(kind)).collect();
        if agents.is_empty() {
            continue;
        }
        // The newest news first: the one the notification just named is
        // the one the person opens the menu for. Unknown ages last, then
        // by name, so that equal news keeps its place between two looks.
        agents.sort_by(|a, b| b.since.cmp(&a.since).then_with(|| a.name.cmp(&b.name)));
        let more = agents.len().saturating_sub(ROWS);
        agents.truncate(ROWS);
        let mut groups: Vec<(Option<&str>, &str, Group)> = Vec::new();
        for agent in agents {
            let background = agent.background > 0 && matches!(agent.state, AgentState::Done | AgentState::Present);
            let row = Row {
                target: agent.target.clone(),
                title: shorten(&agent.name, TITLE),
                background,
                status: background.then(|| t!("agent-state-background", count = agent.background)),
                age: agent.since.map(|since| ago(now.duration_since(since).unwrap_or_default())),
            };
            let place = (agent.host.as_deref(), agent.project.as_str());
            match groups.iter_mut().find(|(host, project, _)| (*host, *project) == place) {
                Some((_, _, group)) => group.rows.push(row),
                None => groups.push((place.0, place.1, Group { label: group_label(place), rows: vec![row] })),
            }
        }
        sections.push(Section { kind, groups: groups.into_iter().map(|(_, _, group)| group).collect(), more });
    }
    let several = view.limits.len() > 1;
    let limits = view.limits.iter().filter_map(|limits| limit_line(limits, several, now)).collect();
    Menu { sections, limits, sessions: view.sessions }
}

/// A project's line: its name, and the host's when it is another one.
fn group_label((host, project): (Option<&str>, &str)) -> String {
    let project = shorten(project, PROJECT);
    match (host, project.is_empty()) {
        (None, false) => project,
        (None, true) => t!("tray-other"),
        (Some(host), false) => t!("tray-project-on", project = project, host = host),
        (Some(host), true) => t!("tray-other-on", host = host),
    }
}

/// "Claude · 5h 12% · Week 31%", naming the host when several have
/// limits; `None` when the service has said nothing of either.
fn limit_line(limits: &Limits, several: bool, now: SystemTime) -> Option<LimitLine> {
    let report = &limits.report;
    let (five_hour, week) = (report.five_hour.map(|l| l.percent), report.seven_day.map(|l| l.percent));
    let (five, week_used) = (five_hour.map(rounded), week.map(rounded));
    let host = limits.host.as_str();
    let text = match (several, five, week_used) {
        (false, Some(five), Some(week)) => t!("tray-limits", five = five, week = week),
        (false, Some(five), None) => t!("tray-limits-five-hour", five = five),
        (false, None, Some(week)) => t!("tray-limits-week", week = week),
        (true, Some(five), Some(week)) => t!("tray-limits-on", host = host, five = five, week = week),
        (true, Some(five), None) => t!("tray-limits-five-hour-on", host = host, five = five),
        (true, None, Some(week)) => t!("tray-limits-week-on", host = host, week = week),
        (_, None, None) => return None,
    };
    let fullest = five_hour.into_iter().chain(week).reduce(f32::max).unwrap_or(0.0);
    let seconds = now.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |since| since.as_secs());
    let stale = stale_minutes(report, seconds).map(|minutes| t!("accounts-stale", minutes = minutes));
    Some(LimitLine { text, level: level(fullest), stale })
}

/// A relative time, short: "now", "4m", "2h", "3d" — the list's words.
pub fn ago(elapsed: Duration) -> String {
    let minutes = elapsed.as_secs() / 60;
    let (hours, days): (u64, u64) = (minutes / 60, minutes / 1440);
    match minutes {
        0 => t!("time-now"),
        1..60 => t!("time-minutes", n = minutes),
        60..1440 => t!("time-hours", n = hours),
        _ => t!("time-days", n = days),
    }
}

/// `text` on one line, at most `max` characters as a person counts them
/// — grapheme clusters, so an emoji or a letter with its accent is never
/// cut in half — the cut marked with an ellipsis.
pub fn shorten(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.graphemes(true).count() <= max {
        return line;
    }
    let kept: String = line.graphemes(true).take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use molf_proto::SessionId;

    use super::*;

    const T0: u64 = 1_790_000_000;

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    fn agent(id: u64, project: &str, state: AgentState, seen: bool, since: Option<u64>) -> Agent {
        Agent {
            target: InWindow::Session { host: None, session: SessionId(id) },
            host: None,
            project: project.into(),
            name: format!("session {id}"),
            state,
            background: 0,
            seen,
            since: since.map(at),
        }
    }

    fn far(mut agent: Agent, host: &str) -> Agent {
        let InWindow::Session { session, .. } = agent.target else { unreachable!() };
        agent.target = InWindow::Session { host: Some(host.into()), session };
        agent.host = Some(host.into());
        agent
    }

    fn titles(section: &Section) -> Vec<(String, Vec<String>)> {
        section
            .groups
            .iter()
            .map(|group| (group.label.clone(), group.rows.iter().map(|row| row.title.clone()).collect()))
            .collect()
    }

    #[test]
    fn finished_background_shells_count_as_work_and_stay_after_a_look() {
        let mut background = agent(1, "app", AgentState::Done, true, None);
        background.background = 2;
        let view = View { agents: vec![background], ..Default::default() };
        assert_eq!(Counts::of(&view), Counts { working: 1, needs_you: 0, finished: 0 });
        let built = menu(&view, at(T0));
        assert_eq!(built.sections[0].kind, Kind::Working);
        let row = &built.sections[0].groups[0].rows[0];
        assert_eq!(row.glyph(Kind::Working), "✓◌");
        assert_eq!(row.status.as_deref(), Some("Done · 2 background shells running"));
    }

    /// D410: needs you, then working, then finished unseen; a finished
    /// turn somebody saw and an idle agent are not listed; within a
    /// section the newest first, under its project, the project placed
    /// by its newest row; another host's project says the host.
    #[test]
    fn the_menu_sorts_by_kind_then_news_and_files_rows_under_their_project() {
        use AgentState::*;
        let view = View {
            sessions: 9,
            agents: vec![
                agent(1, "flof", Working, false, Some(T0)),
                agent(2, "flof", Waiting, true, Some(T0 + 10)),
                agent(3, "api", Waiting, false, Some(T0 + 50)),
                agent(4, "flof", Waiting, false, Some(T0 + 30)),
                agent(5, "flof", Done, true, Some(T0)),
                agent(6, "", Done, false, None),
                agent(7, "flof", Present, false, None),
                far(agent(8, "api", Waiting, false, Some(T0 + 40)), "opolelink"),
                far(agent(9, "", Working, false, None), "opolelink"),
            ],
            limits: Vec::new(),
            counts: true,
        };
        let menu = menu(&view, at(T0 + 120));
        let kinds: Vec<Kind> = menu.sections.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, [Kind::NeedsYou, Kind::Working, Kind::Finished]);
        let names = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            titles(&menu.sections[0]),
            [
                ("api".to_string(), names(&["session 3"])),
                ("api · opolelink".to_string(), names(&["session 8"])),
                ("flof".to_string(), names(&["session 4", "session 2"])),
            ]
        );
        assert_eq!(
            titles(&menu.sections[1]),
            [("flof".to_string(), names(&["session 1"])), ("Other · opolelink".to_string(), names(&["session 9"]))]
        );
        assert_eq!(titles(&menu.sections[2]), [("Other".to_string(), names(&["session 6"]))]);
        let ages: Vec<Option<String>> = menu.sections[0].groups[2].rows.iter().map(|r| r.age.clone()).collect();
        assert_eq!(ages, [Some("1m".to_string()), Some("1m".to_string())]);
        assert_eq!(menu.sections[2].groups[0].rows[0].age, None, "nobody saw it begin");
        assert_eq!(
            menu.sections[0].groups[1].rows[0].target,
            InWindow::Session { host: Some("opolelink".into()), session: SessionId(8) },
            "a click names the host by the window's key"
        );
        assert_eq!(Counts::of(&view), Counts { needs_you: 4, working: 2, finished: 1 });
    }

    /// A section shows [`ROWS`] rows, the newest, and says how many more.
    #[test]
    fn a_long_section_is_cut_and_says_how_many_more() {
        let view = View {
            agents: (0..ROWS as u64 + 3)
                .map(|id| agent(id, "flof", AgentState::Working, false, Some(T0 + id)))
                .collect(),
            ..View::default()
        };
        let menu = menu(&view, at(T0 + 100));
        let section = &menu.sections[0];
        assert_eq!(section.more, 3);
        assert_eq!(section.groups[0].rows.len(), ROWS);
        assert_eq!(section.groups[0].rows[0].title, format!("session {}", ROWS + 2), "the newest");
    }

    /// Names are one line and cut by what a person counts as a
    /// character: Cyrillic, an accent that is a mark of its own, an emoji
    /// of several code points — never half of one.
    #[test]
    fn a_long_name_is_cut_on_a_whole_character() {
        assert_eq!(shorten("fix\nthe   tests", 44), "fix the tests");
        assert_eq!(shorten("почини логин", 6), "почин…");
        let family = "👨‍👩‍👧";
        let cut = shorten(&format!("ab{family}{family}cd"), 4);
        assert_eq!(cut, format!("ab{family}…"));
        let accented = "e\u{301}e\u{301}e\u{301}";
        assert_eq!(shorten(accented, 2), "e\u{301}…");
        assert_eq!(shorten("exactly", 7), "exactly");
        assert_eq!(shorten("a b", 2), "a…", "no space before the ellipsis");
        let long = "x".repeat(200);
        assert_eq!(shorten(&long, TITLE).chars().count(), TITLE);
    }

    /// D410: the bar's text names only what there is, working first; the
    /// sentence says the same in words.
    #[test]
    fn the_bar_says_only_what_there_is() {
        assert!(bar(Counts::default()).is_empty());
        assert_eq!(bar_sentence(Counts::default()), None);
        let counts = Counts { needs_you: 1, working: 3, finished: 0 };
        let parts = bar(counts);
        let texts: Vec<String> = parts.iter().map(Part::text).collect();
        assert_eq!(texts, ["◌3", "●1"]);
        assert_eq!(parts[1].kind, Kind::NeedsYou, "the part that takes the colour");
        assert_eq!(bar_sentence(counts).as_deref(), Some("3 agents working\n1 needs you"));
        assert_eq!(bar(Counts { needs_you: 0, working: 0, finished: 12 })[0].text(), "✓12");
        assert!(!Counts { needs_you: 0, working: 2, finished: 0 }.attention());
    }

    /// The limits: one host, no name; several, each named; a host with
    /// one limit says that one; none says nothing; an old answer says how
    /// old.
    #[test]
    fn the_limits_name_their_host_only_among_several() {
        let now = at(T0 + 60);
        let limits = |host: &str, five: Option<f32>, week: Option<f32>, at: u64| Limits {
            host: host.into(),
            report: UsageReport {
                at,
                five_hour: five.map(|percent| molf_proto::Limit { percent, resets_at: None }),
                seven_day: week.map(|percent| molf_proto::Limit { percent, resets_at: None }),
                scoped: Vec::new(),
            },
        };
        let here = limits("macbook", Some(12.4), Some(31.0), T0);
        let view = View { limits: vec![here.clone()], ..View::default() };
        let line = &menu(&view, now).limits[0];
        assert_eq!(line.text, "Claude · 5h 12% · Week 31%");
        assert_eq!((line.level, line.stale.as_deref()), (Level::Fine, None));

        let far = limits("opolelink", Some(91.0), None, T0 - 3600);
        let none = limits("devbox", None, None, T0);
        let view = View { limits: vec![here, far, none], ..View::default() };
        let lines = menu(&view, now).limits;
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["macbook · Claude · 5h 12% · Week 31%", "opolelink · Claude · 5h 91%"]);
        assert_eq!(lines[1].level, Level::Full);
        assert_eq!(lines[1].stale.as_deref(), Some("As of 61 min ago"));
    }

    #[test]
    fn an_age_reads_as_the_list_writes_it() {
        assert_eq!(ago(Duration::from_secs(59)), "now");
        assert_eq!(ago(Duration::from_secs(4 * 60 + 5)), "4m");
        assert_eq!(ago(Duration::from_secs(2 * 3600)), "2h");
        assert_eq!(ago(Duration::from_secs(3 * 86_400)), "3d");
    }
}
