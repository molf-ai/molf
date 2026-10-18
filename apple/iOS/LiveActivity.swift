import ActivityKit
import SwiftUI
import WidgetKit

struct AgentsActivity: ActivityAttributes {
    struct ContentState: Codable, Hashable {
        var focus: Focus?
        var needing: Int
        var working: [String]
    }

    struct Focus: Codable, Hashable {
        var host: String
        var session: UInt64
        var name: String
        var computer: String
        var question: Question
        var since: Date?
    }

    enum Question: Codable, Hashable {
        /// Waits, and its agent said for what (`AgentRow::what`).
        case asks(String)
        case waiting
        case finished
    }
}

func withCode(_ resource: LocalizedStringResource, size: CGFloat, color: Color? = nil) -> AttributedString {
    var text = AttributedString(localized: resource)
    for run in text.runs where run.inlinePresentationIntent?.contains(.code) == true {
        text[run.range].font = .system(size: size, design: .monospaced)
        if let color {
            text[run.range].foregroundColor = color
        }
    }
    return text
}

func openURL(host: String, session: UInt64) -> URL {
    var parts = URLComponents()
    parts.scheme = "flof"
    parts.host = "open"
    parts.queryItems = [URLQueryItem(name: "host", value: host), URLQueryItem(name: "session", value: String(session))]
    return parts.url!
}

func opened(_ url: URL) -> (host: String, session: UInt64)? {
    guard url.scheme == "flof", url.host == "open", let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems,
          let host = items.first(where: { $0.name == "host" })?.value,
          let session = items.first(where: { $0.name == "session" })?.value.flatMap(UInt64.init)
    else { return nil }
    return (host, session)
}

struct AgentsLiveActivity: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: AgentsActivity.self) { context in
            LockScreenCard(state: context.state)
                .activityBackgroundTint(Color.black.opacity(0.78))
                .activitySystemActionForegroundColor(.white)
                .opacity(context.isStale ? 0.6 : 1)
        } dynamicIsland: { context in
            let state = context.state
            return DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    if let focus = state.focus {
                        IslandHeading(focus: focus)
                    }
                }
                DynamicIslandExpandedRegion(.trailing) {
                    if let focus = state.focus {
                        Moment(focus: focus)
                            .font(.system(size: 13))
                            .foregroundStyle(.secondary)
                    }
                }
                DynamicIslandExpandedRegion(.bottom) {
                    if let focus = state.focus, focus.question != .finished {
                        VStack(alignment: .leading, spacing: 10) {
                            QuestionText(question: focus.question)
                            Answers(focus: focus)
                        }
                    }
                }
            } compactLeading: {
                Logo(side: 22)
            } compactTrailing: {
                Needing(count: state.needing, counted: true)
            } minimal: {
                Needing(count: state.needing, counted: false)
            }
            .widgetURL(state.focus.map { openURL(host: $0.host, session: $0.session) })
        }
    }
}

struct Logo: View {
    let side: CGFloat

    var body: some View {
        Image(.mark)
            .resizable()
            .frame(width: side, height: side)
            .clipShape(RoundedRectangle(cornerRadius: side * 0.27, style: .continuous))
            .accessibilityHidden(true)
    }
}

struct Needing: View {
    let count: Int
    let counted: Bool

    var body: some View {
        if count > 0 {
            HStack(spacing: 5) {
                Circle().fill(Color(red: 64 / 255, green: 156 / 255, blue: 1)).frame(width: 8, height: 8)
                if counted {
                    Text(count, format: .number).font(.system(size: 15, weight: .semibold))
                }
            }
        } else {
            ProgressView().progressViewStyle(.circular).tint(.white)
        }
    }
}

struct Moment: View {
    let focus: AgentsActivity.Focus

    var body: some View {
        if focus.question == .finished {
            Text(.agentFinished)
        } else if let since = focus.since {
            Text(verbatim: ago(since, now: .now, style: .abbreviated))
        }
    }
}

struct IslandHeading: View {
    let focus: AgentsActivity.Focus

    var body: some View {
        HStack(spacing: 10) {
            if focus.question == .finished {
                Circle().fill(Color(red: 64 / 255, green: 156 / 255, blue: 1)).frame(width: 8, height: 8)
            } else {
                Logo(side: 34)
            }
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: focus.name).font(.system(size: 17, weight: .semibold))
                if focus.question != .finished {
                    Text(verbatim: focus.computer).font(.system(size: 13)).foregroundStyle(.secondary)
                }
            }
            .lineLimit(1)
        }
    }
}

struct QuestionText: View {
    let question: AgentsActivity.Question

    var body: some View {
        Group {
            switch question {
            case .asks(let what): Text(.agentWaitingFor(what: what))
            case .waiting: Text(.agentWaiting)
            case .finished: Text(.agentFinished)
            }
        }
        .font(.system(size: 15))
        .lineLimit(2)
    }
}

struct Answers: View {
    let focus: AgentsActivity.Focus

    var body: some View {
        HStack(spacing: 10) {
            Link(destination: openURL(host: focus.host, session: focus.session)) {
                Text(.open)
                    .font(.system(size: 17, weight: .semibold))
                    .frame(maxWidth: .infinity, minHeight: 44)
                    .background(Color.white.opacity(0.16), in: Capsule())
            }
            .foregroundStyle(.white)
        }
    }
}

struct LockScreenCard: View {
    let state: AgentsActivity.ContentState

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Logo(side: 24)
                if let focus = state.focus {
                    Text(.activityComputer(computer: focus.computer))
                    Spacer(minLength: 8)
                    Moment(focus: focus)
                } else {
                    Spacer(minLength: 0)
                }
            }
            .font(.system(size: 13))
            .foregroundStyle(.secondary)
            if let focus = state.focus {
                Text(verbatim: focus.name).font(.system(size: 17, weight: .semibold))
                if focus.question != .finished {
                    QuestionText(question: focus.question)
                    Answers(focus: focus)
                }
            }
            if !state.working.isEmpty {
                let names = state.working.formatted(.list(type: .and, width: .narrow).locale(appLocale))
                Text(state.focus == nil ? .nowWorking(names: names) : .alsoWorking(names: names))
                    .font(.system(size: 13))
                    .foregroundStyle(.secondary)
            }
        }
        .foregroundStyle(.white)
        .padding(16)
    }
}
