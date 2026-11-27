# Instructions for agents

## What this project is

molf is a native terminal workspace for coding agents: Rust, GPUI, a single
binary, no Electron. The motivation is in [`README.md`](README.md).

## What stage we are at

**The first version is built and described in [`docs/spec/`](docs/spec/README.md).**
It says how molf works today — terminals in a daemon, tabs, splits and
windows, a session list, agent status, settings, dictation, tray, the
Android client, macOS — and, per
file, how each behaviour was verified. The spec describes the code: a change
in behaviour changes the spec in the same commit. Where code and text
disagree on purpose, the spot is marked «Расхождение» — and the question is
settled soon, not kept: the owner does not want a backlog of open questions.

**What does not exist yet is in [`docs/plan/`](docs/plan/README.md):** one
file per step — notifications, the Android release build, side panels on both
edges, and what may come later; its README lists them and, under «Ждут
владельца», the live checks only the owner can make. Each step ends in a verified vertical slice; the next step does
not start before the previous one is verified; a finished step moves from the
plan into the spec. Every statement in spec and plan is either settled
(«решено») or an assumption («допущение»). An assumption that turns out wrong
is raised with the project owner, not silently replaced in code. The dated
history of the work is [`docs/log.md`](docs/log.md).

**Everything earlier lives on the branch `archive/v1-full`:** its own
specification (`docs/spec/` there — ours points into it as «архив T6»),
decisions D1–D78, the research (`research/`) and the first, unfinished
implementation (`crates/`). Keep it at hand as a worktree:
`git worktree add ../molf-archive archive/v1-full`. **Only what the spec and
the plan name is taken from it** — every file ends with a table of what comes
from the archive. A requirement number such as «архив T6» or «D62» is a
pointer to details, not an import of the whole chapter.

## Language rules

**The product and the code are English. Documentation is Russian.**

- **English**: everything inside source files — comments (`//`, `///`, `//!`),
  identifiers, test names, commit-facing error messages, log strings meant for
  developers — and everything a user of the app reads: labels, menus, errors,
  notifications, command names, the settings schema. Neither a reader of the
  code nor a user of the product should ever need Russian.
- **Russian**: [`docs/`](docs/), `research/` and the top-level
  [`README.md`](README.md). These are written for the project owner and read
  like prose, not like reference material.
- **User-facing strings live in catalogues, never as literals at the point of
  display.** A string a person reads is written in `i18n/<lang>/<crate>.ftl` and
  named in the code by its key: `t!("tab-close")`, `t!("agent-exited", code =
  code)`. A typo in the key is a compile error. The interface stays English;
  other catalogues may or may not exist, and an untranslated message falls back
  to English on its own (D8, D11 in the archive).

  What the compiler checks is that the key exists. Everything else is checked
  by the catalogue gate (`crates/molf/tests/catalogue.rs`): a message nothing
  displays, a translation of a message that is gone, a translation that
  substitutes different variables. **Keep the gate green** — without it the
  catalogue rots quietly, and it is the only reason this arrangement is worth
  more than plain literals.

  Six things a translatable string must never do — each of them was found in
  real code, ours or a reference's, and each one makes translation impossible
  rather than merely awkward:

  1. no case transformation of visible text (`to_uppercase()`) — case is a
     property of presentation, and in Turkish `i` does not uppercase to `I`;
  2. a label is never derived from an identifier — it is declared where the
     command is declared;
  3. no words or ready-made fragments substituted into a format slot: every
     variant of a sentence is written whole, and the branching happens outside;
  4. no countable noun assembled from a number and a suffix — each grammatical
     form is a separate whole string;
  5. no padding, alignment or status glyphs inside the literal;
  6. slots are named (`{count}`, never `{}`).

Diagnostics are `tracing` events (D102) — `warn!(session = id.0, "state file
not written: {error}")`, never `eprintln!`. What says which thing the event
is about — a session, a host, a peer — is a named field, so that a log can be
searched by it; the reason reads better inside the message. The target is the
module, and `MOLF_LOG=molf_server=debug` is how a developer turns a level up. `eprintln!` is left to what the CLI answers a person and to tests.

Write comments that explain **why**, not what. The code already says what it
does; a comment earns its place by recording the reason a decision was made,
the alternative that was rejected, or the trap that was hit.

## Where things live

| Document | About |
|---|---|
| [`docs/spec/`](docs/spec/README.md) | How molf works today, per subsystem — architecture, daemon and protocol, terminal, windowing, sessions and agents, settings, voice, tray, testing — each with its acceptance list and what was verified. Start with its `README.md` |
| [`docs/plan/`](docs/plan/README.md) | What does not exist yet: the Android release build, side panels, later ideas; and the live checks only the owner can make |
| [`docs/log.md`](docs/log.md) | Dated journal: how the first version was built, what was added after |
| [`docs/decisions.md`](docs/decisions.md) | Decision journal from D79 on; D1–D78 are on `archive/v1-full` |
| [`docs/references.md`](docs/references.md) | A survey of the projects in `references/`: what is solved where, and where to look |
| `archive/v1-full` | Full spec, research, first implementation — material, not a target |

## How to work

**Three principles outrank the rest: minimalism, customisability,
extensibility.** The core does little but closes no doors. The default answer
to a new feature is "no" until proven otherwise; and a feature that passes
arrives together with the knobs that move, rebind and disable it.

**Code from the archive is carried over, not trusted.** Move it, run its tests
in the new workspace, then remove what has no consumer in the spec or the plan. It is not
"verified" until its tests pass here.

**References are reading material, not a source to copy from.** While
implementing, the order is: state the task → look at how others solved it and
where they stumbled → **invent your own variant and compare**. A simpler
solution often wins: we carry neither their history nor their obligations to
users. If you propose someone else's solution, say which alternative you
considered and why it is worse.

The map of references is in [`docs/references.md`](docs/references.md). Do not
read it end to end: it has a "where to go for what" table — use that.

**References are read-only.** Nothing inside `references/` is edited or
committed — those are separate git repositories, and `.gitignore` excludes the
whole folder. The clone commands are in `docs/references.md`.

**Open questions are not settled silently.** If the spec or the plan leaves a choice open
or an assumption fails, take it to the project owner instead of choosing
yourself.

**A settled question goes straight into the journal.** As soon as a question is
closed, add an entry to [`docs/decisions.md`](docs/decisions.md) using the
template there: what was decided, why, which alternatives fell away, what it
rests on, and what it drags along.

**A journal entry is a dated hypothesis, not a law.** Entries are never deleted
— the history is the point — but nothing in the journal is settled merely
because it is written down.

- **Every entry names what it rests on.** A decision holds only while its
  premises hold: a version, a measurement, a limitation of some tool, another
  decision. Write them down, and write down how to re-check them.
- **Before leaning on a past conclusion, re-check its premises.** If one has
  moved, the conclusion is void until it is earned again — start from the
  question, not from the old answer. An entry whose ground has shifted gets a
  note saying so, right where a reader will trip over it; the reasoning below is
  left untouched.

Rejections are the entries to distrust most. "Impossible", "unsupported", "does
not fit" closes a door that nobody looks behind again, so it needs a stronger
proof than a choice between two workable options — at minimum, a look at how the
people who use that thing in production live with it. We have already paid for
skipping that: a whole line of work was built on "WIT cannot express our tree",
which was true about the naive form and false about the problem.

**Whoever keeps a rule keeps the state it is about.** A type with an
invariant — "a changed name is written to disk", "this counter moves only
under that lock" — keeps its fields private and offers operations named by
what happened: `entry.rename(name)`, not `entry.meta.lock().unwrap().user_name
= …` followed by a `kept_changed()` that the next caller forgets. We had
exactly that: a session's `Entry` in the daemon was a bag of public fields, a
dozen files locked its metadata and set its flags, and each had to remember
what follows from a change. Plain data stays plain: a record, a settings
struct, a protocol message has public fields and no getters — hiding fields
that guard nothing is noise, not structure. Three things follow from the same
idea:

- **One lock per decision.** Ask and act under the same lock. `if
  x.lock().a() { x.lock().b() }` is two decisions with a gap between them,
  and a change that lands in the gap makes the second one wrong — the look at
  processes asked "has the agent's process died?" and then, under a new lock,
  declared gone whichever agent was there by then. Two locks are right only
  when time is meant to pass between them, and then something carries across
  the gap what the second must check, as the report number in `CwdTrack`
  does.
- **Sibling modules do not depend on each other in a circle.** If `a` reads
  a constant of `b` while `b` calls `a`, one of them is taking what the other
  should hand it: pass it as an argument, or move it below both. `entry` read
  the pump's frame time while the pump called `entry`; now the pump passes
  its pace. The large circle among the window's views through `shell` is
  known, and is not a model to follow.
- **Rules take time and IO from outside; a shell may call the clock.**
  `molf-core` and the holder's core never call `Instant::now`: time arrives
  as an event or an argument, which is why their tests do not sleep. A
  thread's loop, a connection, the hub are shells: they read the clock and
  hand it in. `Instant::now()` in a shell is not a finding; inside a rule it
  is.

Tools that count such things were tried and are not part of the build
(D358): their numbers found a few real spots and far more noise, and none of
them replaces reading the code.

**Measure before you diagnose.** "It lags" is a symptom, not a diagnosis. Take a
stack sample or a timing breakdown first; hypotheses come after. This has
already cost a day of chasing the wrong layer.

**Do not blame the platform until you reproduce it on the platform's own
example.** If a framework looks guilty, build the smallest example from its own
repository and reproduce the problem there. If it does not reproduce, the bug is
ours.
