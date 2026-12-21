# molf

A native terminal workspace for coding agents. Rust and GPUI, one binary,
no Electron.

> **Heads-up: this project is vibe-coded.** Almost all of the code was
> written by AI agents under human direction and review. It works and is
> used every day, but read it the way you would read any code you did not
> write yourself.

## Why another one

There are already plenty of tools for working with coding agents. To me
they all feel overloaded. Each new feature — projects, workflows, boards,
built-in chat panels — comes with an opinion about how you and your agent
should work, and over time those opinions turn into walls. The more such a
tool does, the narrower the box the agent ends up in.

So instead of adding yet another layer, molf goes the other way: it asks
what you actually need to work with agents day to day, and stops there.

The answer turned out to be short:

- **terminals** that are fast and never lose your agents;
- **a layout** — tabs, splits, windows — that stays out of the way;
- **a list of sessions** that tells you which agent is working, which is
  waiting for you, and which is done;
- **reaching the same sessions** from another computer or from your phone.

Everything an agent does happens in its own terminal, with its own CLI.
molf does not wrap it, replace it, or tell it how to work.

## A base to build on

molf is meant as a minimal base: the core that every agent workspace needs,
done properly, and nothing on top. If you want a git panel, a project tree,
a chat view, a different way to organise sessions — **fork it and add your
own.** The architecture is split so that this is possible: the terminal
lives in a daemon, the rules live in pure crates without a UI, and the
window and the phone are just clients of the same protocol.

## What is there

**Terminals in a daemon.** PTYs, the terminal engine (Ghostty's VT) and
scrollback live in `molf-server`; the window is only a client. Closing or
crashing the window does not touch your terminals. After a daemon restart,
a logout or a reboot, the same tabs come back with their last output and
fresh shells in the same folders (the saved output is encrypted on disk).

**The terminal.** Selection and clipboard, scrollback, search, links, mouse
reporting, shell integration (current directory), OSC 52 copy, kitty
graphics — pictures right in the terminal, opened in a viewer on click.

**Layout.** Tabs, splits, several windows; drag a tab into a group, onto an
edge, out into a new window and back — and all of it from the keyboard.

**Sessions and agents.** A session list with each agent's state — working,
waiting for you, done — on the list and on the tab. Agents report
themselves over a small terminal escape (OSC 7501); Claude Code, Codex and
opencode are supported, and any program can speak it. System notifications
go to the device you used last.

**Other computers.** Hosts are plain `ssh` names. molf reaches them with
your system `ssh` (your keys, agent, `~/.ssh/config`), starts its server
there, and shows their sessions in the same list.

**Phone.** An Android client for the same daemon: pair by QR code, see
your sessions and agent status, open a terminal with extra key rows, start
and stop sessions, get notifications, dictate. The daemon listens only on
the interfaces you name (Tailscale works well), with mutual TLS 1.3. There
is no iPhone app yet.

**Voice.** Dictation straight into the terminal, from the desktop or the
phone (speech recognition via Gemini, off by default).

**Files.** Send files and pictures into a session from any computer or from
the phone.

**Activity.** Everything molf has to tell you besides the terminal itself —
in one place, in the window, on the phone and in the tray.

**Settings.** `settings.json`, `daemon.json` and `keymap.json`, reloaded
live, plus a settings window, a command palette, a session switcher and
themes. Every key binding can be changed or removed.

**Platforms.** Linux (X11 and Wayland), macOS, Windows 11, Android.

## To do

- **Automatic resume.** After a reboot, agents should continue their
  conversations by themselves, not only come back as restored output.
  Blocked for now by problems with Codex.
- **Protocol versioning.** Today the window, the daemon and the phone must
  come from the same build; clients and servers of different versions
  should be able to talk to each other.
- **iPhone app.**

## Building

With Nix:

```sh
nix develop      # toolchain and dependencies
nix build        # the package; on macOS, molf.app
```

Diagnostics go through `tracing`; raise the level with
`MOLF_LOG=molf_server=debug`.

## Tests

```sh
cargo test --workspace --exclude live   # the crates, and the window on GPUI's test platform
cargo xtask live [filter]               # the built application on a display of its own (Linux)
cargo xtask mobile-live                 # the Android app in an emulator
```

The window's own tests are in `crates/molf/src/gui/tests`. They press and
read elements by id: GPUI Kit's controls are found by theirs, an element of
ours by `.id(..).test_support()`. The live scenarios are in
`crates/live/tests/live`. They click with a real pointer on what the
accessibility tree names, so a control needs a role and a name there.
`MOLF_LIVE_SHOTS=<dir>` leaves pictures of the display.

To look at a change, or let an agent look, drive a running window by
commands, one a line, each answered with a line of JSON
([the protocol](https://github.com/longbridge/gpui-kit/blob/main/website/docs/driver.md)):

```sh
printf 'find role:button\nclick label:Settings\nwindows\n' |
  GPUI_KIT_DRIVER=stdin cargo run -p molf --features driver
```

Its `screenshot` works on macOS and Windows: GPUI 0.3 does not read a window
back on Linux.

## Layout of the code

| Crate | What it is |
|---|---|
| `molf` | the window (GPUI), the tray, the CLI |
| `molf-server` | the daemon: PTYs, sessions, network, voice |
| `molf-hold` | the per-session holder that keeps a terminal alive across daemon restarts |
| `molf-session` | a session: a PTY, the terminal engine and the events they produce |
| `molf-restore` | sessions on disk, so they come back after a reboot |
| `molf-core` | the client's decisions as pure state machines, no UI and no IO |
| `molf-layout` | the layout of every window — groups, splits, tabs — without GPUI |
| `molf-keymap` | how a keystroke becomes a command |
| `molf-settings` | the settings files and their schema |
| `molf-voice` | dictation |
| `molf-platform` | what the operating system offers, behind one interface |
| `molf-tls` | device identities and mutual TLS for the phone |
| `ghostty-vt` | bindings to Ghostty's terminal engine |
| `molf-proto` | the wire: messages and their encodings (MessagePack or JSON over WebSocket) |
| `molf-client` | the connection code shared by the window and the phone |
| `molf-mobile` | the phone's core, used by the Android app through UniFFI |
| `android/` | the Android app |

## Contributing

Issues and pull requests are welcome, but remember the spirit: the core
stays small. A feature that most people would want is a candidate for the
core; anything else is a great candidate for your fork.
