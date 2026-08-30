# Instructions for agents

## What this project is

molf is a native terminal workspace for coding agents: Rust, GPUI, a single
binary, no Electron. The motivation is in [`README.md`](README.md).

## Language rules

**Code is English. Documentation is Russian.**

- **English**: everything inside source files — comments (`//`, `///`, `//!`),
  identifiers, test names, commit-facing error messages, log strings meant for
  developers. A reader of the code should never need Russian.
- **Russian**: [`docs/`](docs/), [`research/`](research/) and the top-level
  [`README.md`](README.md) — vision, requirements, the decision journal,
  research notes. These are written for the project owner and read like prose,
  not like reference material.
- User-facing strings in the product are a separate question and are not
  covered by this rule; decide them per feature.

Write comments that explain **why**, not what. The code already says what it
does; a comment earns its place by recording the reason a decision was made,
the alternative that was rejected, or the trap that was hit.

## Where things live

| Document | About |
|---|---|
| [`docs/vision.md`](docs/vision.md) | Vision, principles, what we build and what we refuse, open questions |
| [`docs/requirements/`](docs/requirements/) | Requirements per subsystem. Currently one: [`windowing.md`](docs/requirements/windowing.md) — the window model |
| [`docs/decisions.md`](docs/decisions.md) | Decision journal: what was decided, why, and which alternatives fell away |
| [`docs/references.md`](docs/references.md) | A survey of the eight projects in `references/`: what is solved where, and where to look |
| [`research/`](research/) | Investigations: the question, every option considered, measurements, spike code. The code is disposable; the record is not. Rules are in the folder's README |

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
template there: what was decided, why, which alternatives fell away, and what
it drags along. The question is removed from the open list at the same time.
Journal entries are never rewritten: if you change your mind, add a new entry
and mark the old one superseded. Before proposing a decision, check the
journal — the question may already be closed, and the refusal may have a
reason.

**Measure before you diagnose.** "It lags" is a symptom, not a diagnosis. Take a
stack sample or a timing breakdown first; hypotheses come after. This has
already cost a day of chasing the wrong layer.

**Do not blame the platform until you reproduce it on the platform's own
example.** If a framework looks guilty, build the smallest example from its own
repository and reproduce the problem there. If it does not reproduce, the bug is
ours.
