import SwiftUI

/// The line under a session's name: what its agent is doing, or where the
/// session is when no agent speaks for it.
enum Status: Equatable {
    case waiting(what: String?)
    case working
    case finished
    case folder(String)
}

func status(of row: SessionRow) -> Status {
    switch row.agent?.state {
    case .waiting: .waiting(what: row.agent?.what.flatMap { $0.isEmpty ? nil : $0 })
    case .working: .working
    case .done: .finished
    default: .folder(row.cwd)
    }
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
        case .folder(let path): Text(verbatim: path)
        }
    }
}

enum Signal: Int, Comparable {
    case quiet
    case working
    case finished
    case waiting

    static func < (lhs: Signal, rhs: Signal) -> Bool { lhs.rawValue < rhs.rawValue }
}

func signal(_ agent: AgentRow?) -> Signal {
    switch agent?.state {
    case .waiting: .waiting
    case .working: .working
    case .done where agent?.seen == false: .finished
    default: .quiet
    }
}

/// The row without the program's title, which no screen shows: a title
/// that changes with every command would redraw the list for nothing.
func untitled(_ row: SessionRow) -> SessionRow {
    var row = row
    row.title = ""
    return row
}

struct AgentBadge: View {
    let signal: Signal
    var size: CGFloat = 14

    var body: some View {
        Group {
            switch signal {
            case .waiting:
                Image(systemName: "exclamationmark.circle.fill")
                    .resizable()
                    .foregroundStyle(.white, .orange)
                    .symbolEffect(.pulse, options: .repeating)
            case .working:
                Image(systemName: "progress.indicator")
                    .resizable()
                    .foregroundStyle(.secondary)
                    .symbolEffect(.variableColor.iterative, options: .repeating)
            case .finished:
                Circle().fill(Palette.dot).padding(size / 6)
            case .quiet:
                Color.clear
            }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}
