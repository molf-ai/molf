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

struct NeedsYouDot: View {
    let shown: Bool

    var body: some View {
        Circle()
            .fill(shown ? Palette.dot : .clear)
            .frame(width: 10, height: 10)
            .accessibilityHidden(true)
    }
}
