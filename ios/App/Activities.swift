import ActivityKit
import Foundation

struct ActivityAlert {
    let title: String
    let body: LocalizedStringResource
}

@MainActor
protocol ActivityShowing: AnyObject {
    func show(_ state: AgentsActivity.ContentState?, alert: ActivityAlert?)
    func settled() async
}

func activityState(hosts: [HostInfo], sessions: [String: [SessionRow]]) -> AgentsActivity.ContentState? {
    var needing: [AgentsActivity.Focus] = []
    var working: [String] = []
    for host in hosts {
        for row in sessions[host.id] ?? [] {
            guard let agent = row.agent else { continue }
            if agent.state == .working {
                working.append(row.name)
            } else if needsYou(agent) {
                needing.append(AgentsActivity.Focus(
                    host: host.id,
                    session: row.id,
                    name: row.name,
                    computer: hostTitle(host),
                    question: question(of: row),
                    since: agent.since.map { Date(timeIntervalSince1970: TimeInterval($0)) }
                ))
            }
        }
    }
    guard !needing.isEmpty || !working.isEmpty else { return nil }
    let focus = needing.max { rank($0) < rank($1) }
    return AgentsActivity.ContentState(focus: focus, needing: needing.count, working: working)
}

func question(of row: SessionRow) -> AgentsActivity.Question {
    switch (row.agent?.state, row.agent?.ask) {
    case (.waiting, .edit(let path)?): .edit(relative(path, to: row.cwd))
    case (.waiting, .run(let command)?): .run(command)
    case (.waiting, nil): .waiting
    default: .finished
    }
}

func relative(_ path: String, to folder: String) -> String {
    let prefix = folder.hasSuffix("/") ? folder : folder + "/"
    return path.hasPrefix(prefix) ? String(path.dropFirst(prefix.count)) : path
}

private func rank(_ focus: AgentsActivity.Focus) -> (Int, Date) {
    (focus.question == .finished ? 0 : 1, focus.since ?? .distantPast)
}

@MainActor
final class LiveActivities: ActivityShowing {
    private var activity = Activity<AgentsActivity>.activities.first
    private var last: AgentsActivity.ContentState?
    private var sending: Task<Void, Never>?

    func show(_ state: AgentsActivity.ContentState?, alert: ActivityAlert?) {
        guard let state else {
            if let activity {
                sending = Task { await activity.end(nil, dismissalPolicy: .immediate) }
            }
            activity = nil
            last = nil
            return
        }
        guard state != last || alert != nil else { return }
        let content = ActivityContent(state: state, staleDate: .now.addingTimeInterval(15 * 60))
        if let activity {
            let sounding = alert.map { AlertConfiguration(title: LocalizedStringResource(stringLiteral: $0.title), body: $0.body, sound: .default) }
            let before = sending
            sending = Task {
                await before?.value
                await activity.update(content, alertConfiguration: sounding)
            }
            last = state
        } else if ActivityAuthorizationInfo().areActivitiesEnabled,
                  let started = try? Activity.request(attributes: AgentsActivity(), content: content) {
            activity = started
            last = state
        }
    }

    func settled() async {
        await sending?.value
    }
}
