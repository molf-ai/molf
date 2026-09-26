---
description: Run the iOS client spike from docs/plan/ios.md in a fresh subagent session
agent: build
subtask: true
---

You are continuing the molf iOS client plan. Read `docs/plan/ios.md` first,
then `AGENTS.md` if not already loaded, and the spec files it names.

Rules:

- Work step by step, in the plan's order (MBiOS0 → MBiOS3). Each step ends
  in its own verified vertical slice; do not start the next until the
  current one is green by its acceptance list.
- Report green/red per acceptance item, not per effort.
- An assumption that turns out wrong goes back to the owner as a question —
  never silently replaced in code.
- A settled question gets a dated entry in `docs/decisions.md` in the same
  commit as its code.

Start at MBiOS0. If its acceptance fails, report the failure and stop.
