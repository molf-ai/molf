# Instructions for agents

## What this project is

molf is a native terminal workspace for coding agents: Rust, GPUI, a single
binary, no Electron. The motivation is in [`README.md`](README.md).

## What stage we are at

**The project is being designed, not written.** There is no product code in
this repository yet — the tree is documents and experiments. Design happens two
ways and only two: by reading the references, and by running experiments in
[`research/`](research/). A question that cannot be answered by reading gets a
spike, measurements and a written record of what was tried.

**`docs/` holds what has been settled.** A decision or a requirement is written
there once it has been earned — by an experiment, by a survey of references, or
by something set at the start of the project — and from that moment it is the
thing an implementation is measured against.

**`docs/spec/` is the specification of the first version.** It says what is
built and how it behaves, subsystem by subsystem, and every statement in it is
marked «закреплено», «допущение» or «фаза 2». Implementation follows the spec
and its order of work (`docs/spec/architecture.md`); each spec file has a table
of what is taken from `research/` and what is not — nothing outside those
tables is taken. An assumption («допущение») that turns out wrong is raised
with the project owner, not silently replaced in code.

**An experiment has its own documents, and they bind nothing.** A research
folder carries its README, `log.md`, `measurements.md`, sometimes a design
document for its spike. All of that describes the state of that experiment:
what was tried, what it cost, what looked right on the day. It is not a target
to build to — that is precisely what makes it an experiment. What survives
moves into `docs/` as a decision or a requirement; the rest stays in
`research/` as the record of what was ruled out and why.

## Language rules

**The product and the code are English. Documentation is Russian.**

- **English**: everything inside source files — comments (`//`, `///`, `//!`),
  identifiers, test names, commit-facing error messages, log strings meant for
  developers — and everything a user of the app reads: labels, menus, errors,
  notifications, command names, the settings schema. Neither a reader of the
  code nor a user of the product should ever need Russian.
- **Russian**: [`docs/`](docs/), [`research/`](research/) and the top-level
  [`README.md`](README.md) — vision, requirements, the decision journal,
  research notes. These are written for the project owner and read like prose,
  not like reference material.
- **User-facing strings live in catalogues, never as literals at the point of
  display.** A string a person reads is written in `i18n/<lang>/<crate>.ftl` and
  named in the code by its key: `t!("tab-close")`, `t!("agent-exited", code =
  code)`. A typo in the key is a compile error. The interface stays English;
  other catalogues may or may not exist, and an untranslated message falls back
  to English on its own. See
  [D11](docs/decisions.md#d11--локализация-на-i18n-embed-проверки-своим-гейтом) and
  [D8](docs/decisions.md#d8--локализация-заводится-сразу-каталогами-i18n-embed),
  which revise the second half of
  [D3](docs/decisions.md#d3--интерфейс-приложения-на-английском-локализация-позже).

  What the compiler checks is that the key exists. Everything else is checked
  by the catalogue gate (`tests/catalogue.rs` in the spike): a message nothing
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

  Strings that cross the plugin boundary are not covered by this rule — a
  plugin owns its own text. See `research/i18n/`.
- The plugin-contract spike in [`research/`](research/) predates this rule and
  keeps its Russian strings. It is the record of an investigation, not the
  product — do not retrofit it.

Write comments that explain **why**, not what. The code already says what it
does; a comment earns its place by recording the reason a decision was made,
the alternative that was rejected, or the trap that was hit.

## Where things live

| Document | About |
|---|---|
| [`docs/spec/`](docs/spec/README.md) | Specification of the first version: architecture, daemon, protocol, terminal, windowing, projects, git, viewing, settings, keymap, state, i18n, plugins, testing, phase 2. Start with its `README.md` |
| [`docs/vision.md`](docs/vision.md) | Vision, principles, what we build and what we refuse, open questions |
| [`docs/requirements/`](docs/requirements/) | Requirements per subsystem: [`windowing.md`](docs/requirements/windowing.md) — the window model; [`projects.md`](docs/requirements/projects.md) — projects and sessions |
| [`docs/decisions.md`](docs/decisions.md) | Decision journal: what was decided, why, and which alternatives fell away |
| [`docs/references.md`](docs/references.md) | A survey of the eight projects in `references/`: what is solved where, and where to look |
| [`research/`](research/) | Investigations: the question, every option considered, measurements, spike code. The code is disposable; the record is not. Its own documents describe an experiment, not a target — see "What stage we are at". Rules are in the folder's README |

## How to work

**Three principles outrank the rest: minimalism, customisability,
extensibility.** The core does little but closes no doors. The default answer
to a new feature is "no" until proven otherwise; and a feature that passes
arrives together with the knobs that move, rebind and disable it. What belongs
in the core and what belongs in a plugin — see "Граница ядра и плагина" in
[`docs/vision.md`](docs/vision.md).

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
whole folder. No clones live in this repository; the clone commands are in
`docs/references.md`.

**Open questions are not settled silently.** The list is at the end of
[`docs/vision.md`](docs/vision.md) and in the "Риски" section of every
requirement. If you hit one, take it to the project owner instead of choosing
yourself.

**A settled question goes straight into the journal.** As soon as a question is
closed, add an entry to [`docs/decisions.md`](docs/decisions.md) using the
template there: what was decided, why, which alternatives fell away, what it
rests on, and what it drags along. The question is removed from the open list at
the same time.

**A journal entry is a dated hypothesis, not a law.** Entries are never deleted
— the history is the point — but nothing in the journal is settled merely
because it is written down. Two rules follow, and they outrank the comfort of a
closed question:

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

**Measure before you diagnose.** "It lags" is a symptom, not a diagnosis. Take a
stack sample or a timing breakdown first; hypotheses come after. This has
already cost a day of chasing the wrong layer.

**Do not blame the platform until you reproduce it on the platform's own
example.** If a framework looks guilty, build the smallest example from its own
repository and reproduce the problem there. If it does not reproduce, the bug is
ours.
