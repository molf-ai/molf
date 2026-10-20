import SwiftUI

/// The line under a session's name: what its agent is doing, or where the
/// session is when no agent speaks for it.
enum Status: Equatable {
    case waiting(what: String?)
    case working
    case finished
    case background(UInt16)
    case folder(String)
}

func status(of row: SessionRow) -> Status {
    if let agent = row.agent, worksInBackground(agent) {
        return .background(agent.background)
    }
    return switch row.agent?.state {
    case .waiting: .waiting(what: row.agent?.what.flatMap { $0.isEmpty ? nil : $0 })
    case .working: .working
    case .done: .finished
    default: .folder(row.cwd)
    }
}

func worksInBackground(_ agent: AgentRow?) -> Bool {
    guard let agent else { return false }
    return agent.background > 0 && (agent.state == .done || agent.state == .present)
}

func needsYou(_ agent: AgentRow?) -> Bool {
    guard let agent else { return false }
    return agent.state == .waiting || (agent.state == .done && !agent.seen)
}

/// A session whose agent writes a conversation the chat can show (D292):
/// Claude Code is the one whose transcript the daemon reads.
func chats(_ row: SessionRow?) -> Bool {
    row?.agent?.name == "claude"
}

struct StatusText: View {
    let status: Status

    var body: some View {
        switch status {
        case .waiting(let what?): Text(.agentWaitingFor(what: what))
        case .waiting(nil): Text(.agentWaiting)
        case .working: Text(.agentWorking)
        case .finished: Text(.agentFinished)
        case .background(let count):
            if count == 1 { Text(.agentBackgroundOne) }
            else { Text(.agentBackgroundMany(count: Int(count))) }
        case .folder(let path): Text(verbatim: path)
        }
    }
}

/// A folder's last two names, the rest an ellipsis: the window's
/// `folder_tail`, what tells two checkouts apart in a narrow row.
func folderTail(_ path: String) -> String {
    let parts = path.split(separator: "/")
    if parts.count <= 2 || (parts.count == 3 && parts[0] == "~") {
        return path
    }
    return "…/" + parts.suffix(2).joined(separator: "/")
}

/// The row without the program's title, which no screen shows: a title
/// that changes with every command would redraw the list for nothing.
func untitled(_ row: SessionRow) -> SessionRow {
    var row = row
    row.title = ""
    return row
}

/// What a row says of its agent, strongest first: the window's `AgentLook`
/// (S8, D289), so a session looks the same on the desk and in the hand.
/// Each state has its own shape, and colour is never the only signal.
enum AgentLook: Equatable {
    /// The process could not start, or has ended.
    case failed
    /// Waiting for the person.
    case needsYou
    case working
    case background
    /// A turn finished that nobody has looked at yet.
    case done
    /// A turn finished and seen, or an agent with nothing to say.
    case quiet
    /// A plain shell.
    case shell

    init(_ row: SessionRow) {
        guard row.running else {
            self = .failed
            return
        }
        guard let agent = row.agent else {
            self = .shell
            return
        }
        if worksInBackground(agent) {
            self = .background
            return
        }
        switch agent.state {
        case .waiting: self = .needsYou
        case .working: self = .working
        case .done where !agent.seen: self = .done
        default: self = .quiet
        }
    }

    /// The ink of what is said about it: colour only where an agent wants
    /// something or is at work.
    var ink: Color {
        switch self {
        case .needsYou: Theme.needsYou
        case .working, .background: Theme.working
        case .done: Theme.done
        case .failed: Theme.error
        case .quiet, .shell: Theme.muted
        }
    }
}

/// The glyph before a row: a turning ring, a dot, a check, a cross, a
/// terminal — the window's, drawn with SF Symbols and a ring of our own.
struct AgentGlyph: View {
    let look: AgentLook
    var size: CGFloat = 16

    var body: some View {
        Group {
            switch look {
            case .working:
                WorkingRing(size: size)
            case .background:
                ZStack {
                    WorkingRing(size: size)
                    Image(systemName: "checkmark")
                        .font(.system(size: size * 0.45, weight: .bold))
                        .foregroundStyle(Theme.done)
                }
            case .needsYou:
                Circle()
                    .fill(Theme.needsYou)
                    .frame(width: size * 0.6, height: size * 0.6)
            case .done, .quiet:
                Image(systemName: "checkmark")
                    .font(.system(size: size * 0.78, weight: .bold))
                    .foregroundStyle(look.ink)
            case .failed:
                Image(systemName: "xmark.circle")
                    .font(.system(size: size * 0.9, weight: .medium))
                    .foregroundStyle(Theme.error)
            case .shell:
                Image(systemName: "apple.terminal")
                    .font(.system(size: size * 0.8, weight: .regular))
                    .foregroundStyle(Theme.muted)
            }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// Lucide's `loader-circle` turning once in 1.6 s, the window's one motion
/// (`WORKING_TURN`). A timeline rather than a repeating animation: inside a
/// list, a repeating animation set on appear is taken over by the list's
/// own changes and stops or jumps.
struct WorkingRing: View {
    let size: CGFloat

    var body: some View {
        TimelineView(.animation(minimumInterval: 1 / 30)) { context in
            let turn = context.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1.6) / 1.6
            Circle()
                .trim(from: 0, to: 0.8)
                .stroke(Theme.working, style: StrokeStyle(lineWidth: max(1.5, size * 0.13), lineCap: .round))
                .rotationEffect(.degrees(turn * 360))
                .padding(size * 0.1)
        }
    }
}
