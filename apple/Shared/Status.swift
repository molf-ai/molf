import SwiftUI

enum Status: Equatable {
    case asksToEdit(file: String)
    case asksToRun(command: String)
    case waiting
    case working
    case finished(since: Date?)
    case folder(String)
}

func status(of row: SessionRow) -> Status {
    switch row.agent?.state {
    case .waiting:
        switch row.agent?.ask {
        case .edit(let path): .asksToEdit(file: fileName(path))
        case .run(let command): .asksToRun(command: command)
        case nil: .waiting
        }
    case .working: .working
    case .done: .finished(since: row.agent?.since.map { Date(timeIntervalSince1970: TimeInterval($0)) })
    default: .folder(row.cwd)
    }
}

func needsYou(_ agent: AgentRow?) -> Bool {
    guard let agent else { return false }
    return agent.state == .waiting || (agent.state == .done && !agent.seen)
}

func fileName(_ path: String) -> String {
    path.split(separator: "/").last.map(String.init) ?? path
}

struct StatusText: View {
    let status: Status

    var body: some View {
        switch status {
        case .asksToEdit(let file): Text(.asksToEdit(file: file))
        case .asksToRun(let command): Text(.asksToRun(command: command))
        case .waiting: Text(.agentWaiting)
        case .working: Text(.agentWorking)
        case .finished(let since?):
            TimelineView(.periodic(from: .now, by: 30)) { context in
                Text(.finishedAgo(time: ago(since, now: context.date)))
            }
        case .finished(nil): Text(.agentFinished)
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
