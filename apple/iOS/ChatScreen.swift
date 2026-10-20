import SwiftUI
import UIKit

/// A Claude Code session as a conversation (D292): what the agent's own
/// transcript holds, drawn as the core arranges it — a tool's result on its
/// tool's row, this phone's messages after the rows until the transcript
/// has them. A message goes whole (D291): typing here never waits for the
/// network, and one request carries it.
struct ChatScreen: View {
    let model: Model
    let ref: SessionRef
    @State private var draft = ""
    @State private var open: Set<UInt64> = []
    @State private var openGroups: Set<UInt64> = []
    @FocusState private var composing: Bool

    var body: some View {
        let chat = model.chat
        let working = model.row(ref)?.agent?.state == .working
        Group {
            if let chat, chat.loaded {
                if chat.rows.isEmpty, chat.pending.isEmpty {
                    ContentUnavailableView {
                        Text(.chatEmpty)
                            .foregroundStyle(Theme.text)
                    } description: {
                        Text(.chatEmptyDetail)
                            .foregroundStyle(Theme.secondary)
                    }
                } else {
                    transcript(chat)
                }
            } else {
                ProgressView()
                    .tint(Theme.muted)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Theme.background)
        // The question and the composer float over the conversation, which
        // scrolls on under the glass (D337).
        .safeAreaBar(edge: .bottom) {
            VStack(spacing: 10) {
                if let question = chat?.question {
                    QuestionCard(question: question) { allow in
                        model.chatAnswer(question, allow: allow)
                    } terminal: {
                        model.setMode(.terminal, for: ref)
                    }
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                }
                composer(working: working)
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 6)
        }
        .animation(.snappy, value: chat?.question)
    }

    private func transcript(_ chat: ChatSnapshot) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 14) {
                if let line = [chat.model, chat.mode].compactMap({ $0 }).nonEmpty?.joined(separator: " · ") {
                    Text(verbatim: line)
                        .font(.system(size: 12))
                        .foregroundStyle(Theme.muted)
                        .frame(maxWidth: .infinity)
                }
                ForEach(chat.rows, id: \.number) { row in
                    ChatRowView(row: row, working: model.row(ref)?.agent?.state == .working, open: $open, openGroups: $openGroups)
                }
                ForEach(chat.pending, id: \.id) { pending in
                    PendingBubble(pending: pending) {
                        model.chatRetry(pending)
                    } forget: {
                        model.chatForget(pending)
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
        }
        .defaultScrollAnchor(.bottom)
        .defaultScrollAnchor(.bottom, for: .sizeChanges)
        // A bar's own edge is a hard line; the conversation should fade
        // under the composer and the navigation bar instead.
        .scrollEdgeEffectStyle(.soft, for: .all)
        .scrollDismissesKeyboard(.interactively)
        .accessibilityIdentifier("chat")
    }

    /// A pill on the raised surface, under glass, and a round accent button
    /// beside it — the composer of a messenger, which is what the person
    /// already knows how to use.
    private func composer(working: Bool) -> some View {
        GlassEffectContainer(spacing: 10) {
            HStack(alignment: .bottom, spacing: 10) {
                TextField(text: $draft, prompt: Text(.chatMessage).foregroundStyle(Theme.muted), axis: .vertical) {
                    Text(.chatMessage)
                }
                .lineLimit(1...6)
                .focused($composing)
                .font(.system(size: 17))
                .foregroundStyle(Theme.text)
                .padding(.horizontal, 18)
                .padding(.vertical, 11)
                .frame(minHeight: 46)
                .glassEffect(.regular.tint(Theme.raised.opacity(0.85)).interactive(), in: RoundedRectangle(cornerRadius: 23, style: .continuous))
                .accessibilityIdentifier("chat-input")
                if working {
                    Button { model.chatInterrupt() } label: {
                        Image(systemName: "stop.fill")
                            .font(.system(size: 15, weight: .bold))
                            .foregroundStyle(Theme.background)
                            .frame(width: 46, height: 46)
                    }
                    .glassEffect(.regular.tint(Theme.error).interactive(), in: Circle())
                    .accessibilityLabel(Text(.stop))
                    .accessibilityIdentifier("chat-stop")
                }
                Button(action: send) {
                    Image(systemName: "arrow.up")
                        .font(.system(size: 18, weight: .bold))
                        .foregroundStyle(sendable ? Theme.background : Theme.muted)
                        .frame(width: 46, height: 46)
                }
                .glassEffect(sendable ? .regular.tint(Theme.accent).interactive() : .regular.tint(Theme.raised.opacity(0.85)), in: Circle())
                .disabled(!sendable)
                .accessibilityLabel(Text(.send))
                .accessibilityIdentifier("chat-send")
            }
        }
    }

    private var sendable: Bool {
        !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func send() {
        guard sendable else { return }
        model.chatSend(draft)
        draft = ""
    }
}

extension Array {
    var nonEmpty: Self? { isEmpty ? nil : self }
}

extension ChatRow {
    /// The item's place in the conversation: a key that stays.
    var number: UInt64 {
        switch self {
        case .user(let number, _, _), .assistant(let number, _): number
        case .activity(let group): group.number
        case .note(let number, _, _, _): number
        }
    }
}

struct ChatRowView: View {
    let row: ChatRow
    let working: Bool
    @Binding var open: Set<UInt64>
    @Binding var openGroups: Set<UInt64>

    var body: some View {
        switch row {
        case .user(_, let text, _):
            UserBubble(text: text)
        case .assistant(_, let text):
            MarkdownText(text: text)
                .frame(maxWidth: .infinity, alignment: .leading)
        case .activity(let group):
            ActivityRow(group: group, working: working, open: $open, openGroups: $openGroups)
        case .note(_, let kind, let text, _):
            NoteRow(kind: kind, text: text)
        }
    }
}

extension ChatActivityItem {
    var number: UInt64 {
        switch self {
        case .thinking(let number, _): number
        case .tool(let number, _, _, _, _, _, _, _): number
        }
    }
}

struct ActivityRow: View {
    let group: ChatActivity
    let working: Bool
    @Binding var open: Set<UInt64>
    @Binding var openGroups: Set<UInt64>

    private var expanded: Binding<Bool> {
        Binding(get: { openGroups.contains(group.number) }, set: {
            if $0 { openGroups.insert(group.number) } else { openGroups.remove(group.number) }
        })
    }

    private func itemOpen(_ number: UInt64) -> Binding<Bool> {
        Binding(get: { open.contains(number) }, set: {
            if $0 { open.insert(number) } else { open.remove(number) }
        })
    }

    private var step: String? {
        guard working, let current = group.current,
              let item = group.items.last(where: { $0.number == current }),
              case .tool(_, _, let name, let kind, let summary, _, _, _) = item else { return nil }
        let value = summary.isEmpty ? name : summary
        switch kind {
        case .commands: return String(localized: .chatActivityRunning(step: value))
        case .reads: return String(localized: .chatActivityReading(step: value))
        case .edits: return String(localized: .chatActivityEditing(step: value))
        case .searches: return String(localized: .chatActivitySearching(step: value))
        case .agents: return String(localized: .chatActivityDelegating(step: value))
        case .web: return String(localized: .chatActivityBrowsing(step: value))
        case .other: return String(localized: .chatActivityUsing(name: name, step: value))
        }
    }

    private var summary: String {
        if group.counts.isEmpty { return String(localized: .chatThinking) }
        return group.counts.map { entry in
            let count = Int(entry.count)
            switch entry.kind {
            case .commands: return String(localized: .chatActivityCommands(count: count))
            case .reads: return String(localized: .chatActivityReads(count: count))
            case .edits: return String(localized: .chatActivityEdits(count: count))
            case .searches: return String(localized: .chatActivitySearches(count: count))
            case .agents: return String(localized: .chatActivityAgents(count: count))
            case .web: return String(localized: .chatActivityWeb(count: count))
            case .other: return String(localized: .chatActivityTools(count: count))
            }
        }.joined(separator: ", ")
    }

    var body: some View {
        let currentStep = step
        Folded(open: expanded) {
            HStack(spacing: 6) {
                if currentStep != nil { WorkingRing(size: 12) }
                Text(verbatim: currentStep ?? summary)
                    .lineLimit(1)
                    .truncationMode(.tail)
                if group.failed > 0 {
                    Text(verbatim: "·")
                    Text(.chatActivityFailed(count: Int(group.failed)))
                        .foregroundStyle(Theme.error)
                        .fixedSize()
                }
            }
            .font(.system(size: 13))
            .foregroundStyle(Theme.muted)
        } content: {
            LazyVStack(alignment: .leading, spacing: 2) {
                ForEach(group.items, id: \.number) { item in
                    switch item {
                    case .thinking(let number, let text):
                        Folded(open: itemOpen(number)) {
                            Text(.chatThinking)
                                .font(.system(size: 13))
                                .foregroundStyle(Theme.muted)
                        } content: {
                            Text(verbatim: text)
                                .font(.system(size: 14))
                                .foregroundStyle(Theme.secondary)
                                .textSelection(.enabled)
                        }
                    case .tool(let number, _, let name, _, let summary, let detail, let output, let failed):
                        ToolRow(name: name, summary: summary, detail: detail, output: output,
                                failed: failed, running: working && group.current == number, open: itemOpen(number))
                    }
                }
            }
            .padding(.leading, 16)
        }
        .accessibilityIdentifier("chat-activity-\(group.number)")
    }
}

/// The person's own message: the accent as a tint on the dark, not a fill —
/// a bright bubble per message would outshout the agents' states.
struct UserBubble: View {
    let text: String
    var faded = false

    var body: some View {
        HStack {
            Spacer(minLength: 48)
            Text(verbatim: text)
                .font(.system(size: 16))
                .foregroundStyle(Theme.text)
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .background(Theme.accent.opacity(0.2), in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                .overlay {
                    RoundedRectangle(cornerRadius: 20, style: .continuous)
                        .strokeBorder(Theme.accent.opacity(0.3), lineWidth: 1)
                }
                .opacity(faded ? 0.6 : 1)
                .textSelection(.enabled)
        }
    }
}

struct PendingBubble: View {
    let pending: ChatPending
    let retry: () -> Void
    let forget: () -> Void

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            UserBubble(text: pending.text, faded: pending.state != .delivered)
            HStack(spacing: 10) {
                switch pending.state {
                case .sending:
                    Label {
                        Text(.chatSending)
                    } icon: {
                        Image(systemName: "clock")
                    }
                    .foregroundStyle(Theme.muted)
                case .delivered:
                    Label {
                        Text(.chatDelivered)
                    } icon: {
                        Image(systemName: "checkmark")
                    }
                    .foregroundStyle(Theme.muted)
                case .notTaken:
                    // The agent sat at its prompt and never took it in
                    // (D448): the same ways out as a refused one.
                    Label {
                        Text(.chatNotTaken)
                    } icon: {
                        Image(systemName: "exclamationmark.triangle.fill")
                    }
                    .foregroundStyle(Theme.needsYou)
                    Button(.retry, action: retry)
                        .buttonStyle(.borderless)
                        .tint(Theme.accent)
                    Button(.chatDelete, role: .destructive, action: forget)
                        .buttonStyle(.borderless)
                        .tint(Theme.error)
                case .refused:
                    Label {
                        Text(.chatRefused)
                    } icon: {
                        Image(systemName: "exclamationmark.circle.fill")
                    }
                    .foregroundStyle(Theme.error)
                    Button(.retry, action: retry)
                        .buttonStyle(.borderless)
                        .tint(Theme.accent)
                    Button(.chatDelete, role: .destructive, action: forget)
                        .buttonStyle(.borderless)
                        .tint(Theme.error)
                }
            }
            .font(.system(size: 12))
            .labelStyle(.titleAndIcon)
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
    }
}

/// A row that opens on a tap: thinking and tools are folded by default.
struct Folded<Header: View, Content: View>: View {
    @Binding var open: Bool
    @ViewBuilder let header: () -> Header
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Button {
                withAnimation(.snappy) { open.toggle() }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(Theme.muted)
                        .rotationEffect(.degrees(open ? 90 : 0))
                    header()
                    Spacer(minLength: 0)
                }
                .frame(minHeight: 24)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if open {
                content()
            }
        }
    }
}

/// Expanded activity keeps each call on one quiet line; only its input
/// and output need a surface when opened.
struct ToolRow: View {
    let name: String
    let summary: String
    let detail: [ChatDetailLine]
    let output: String?
    let failed: Bool
    let running: Bool
    @Binding var open: Bool

    var body: some View {
        Folded(open: $open) {
            HStack(spacing: 8) {
                Text(verbatim: name)
                    .font(.system(size: 13))
                    .foregroundStyle(Theme.secondary)
                if !summary.isEmpty {
                    Text(verbatim: summary)
                        .font(.system(size: 13, design: .monospaced))
                        .foregroundStyle(Theme.muted)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                Spacer(minLength: 4)
                Group {
                    if running {
                        WorkingRing(size: 12)
                    } else if failed {
                        Image(systemName: "xmark")
                            .font(.system(size: 12, weight: .bold))
                            .foregroundStyle(Theme.error)
                            .accessibilityLabel(Text(.chatToolFailed))
                    }
                }
                .frame(width: 16, height: 16)
            }
        } content: {
            VStack(alignment: .leading, spacing: 8) {
                if !detail.isEmpty {
                    DiffLines(lines: detail)
                }
                if let output, !output.isEmpty {
                    ScrollView(.horizontal) {
                        Text(verbatim: firstLines(output))
                            .font(.system(size: 12, design: .monospaced))
                            .foregroundStyle(failed ? Theme.error : Theme.secondary)
                            .textSelection(.enabled)
                            .padding(10)
                    }
                    .background(Theme.sunken, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
            }
        }
    }
}

/// A tool's output past this many lines is the terminal's to show: a
/// thousand-line build log would make the chat a scroll through it.
private func firstLines(_ text: String, limit: Int = 80) -> String {
    let lines = text.split(separator: "\n", omittingEmptySubsequences: false)
    guard lines.count > limit else { return text }
    return lines.prefix(limit).joined(separator: "\n") + "\n…"
}

struct DiffLines: View {
    let lines: [ChatDetailLine]

    var body: some View {
        ScrollView(.horizontal) {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(lines.prefix(200).enumerated()), id: \.offset) { _, line in
                    Text(verbatim: mark(line.mark) + line.text)
                        .font(.system(size: 12, design: .monospaced))
                        .foregroundStyle(ink(line.mark))
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(fill(line.mark))
                }
            }
            .padding(8)
        }
        .background(Theme.sunken, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .textSelection(.enabled)
    }

    private func mark(_ mark: ChatMark) -> String {
        switch mark {
        case .added: "+ "
        case .removed: "- "
        case .context: "  "
        }
    }

    private func ink(_ mark: ChatMark) -> Color {
        switch mark {
        case .added: Theme.done
        case .removed: Theme.error
        case .context: Theme.muted
        }
    }

    private func fill(_ mark: ChatMark) -> Color {
        switch mark {
        case .added: Theme.done.opacity(0.1)
        case .removed: Theme.error.opacity(0.1)
        case .context: Color.clear
        }
    }
}

struct NoteRow: View {
    let kind: ChatNote
    let text: String

    var body: some View {
        switch kind {
        case .output:
            ScrollView(.horizontal) {
                Text(verbatim: firstLines(text))
                    .font(.system(size: 12, design: .monospaced))
                    .foregroundStyle(Theme.secondary)
                    .textSelection(.enabled)
                    .padding(10)
            }
            .background(Theme.sunken, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        case .error:
            Label {
                Text(verbatim: text)
            } icon: {
                Image(systemName: "exclamationmark.triangle.fill")
            }
            .font(.system(size: 14))
            .foregroundStyle(Theme.error)
        case .interrupted:
            caption(Text(.chatInterrupted))
        case .compacted:
            caption(Text(.chatCompacted))
        // What Claude Code said in the person's name (D360): a quiet line
        // with its own words, never their bubble. Its look on the phone
        // comes later; until then the words alone, with a mark.
        case .command:
            Text(verbatim: text)
                .font(.system(size: 12, design: .monospaced))
                .foregroundStyle(Theme.muted)
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .trailing)
        case .taskDone:
            notice("checkmark.circle", Theme.done)
        case .taskFailed:
            notice("xmark.circle", Theme.error)
        case .taskStopped:
            notice("stop.circle", Theme.muted)
        case .task, .notice:
            notice("info.circle", Theme.muted)
        }
    }

    private func notice(_ symbol: String, _ tint: Color) -> some View {
        Label {
            Text(verbatim: text)
                .foregroundStyle(Theme.muted)
                .lineLimit(2)
        } icon: {
            Image(systemName: symbol)
                .foregroundStyle(tint)
        }
        .font(.system(size: 12))
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func caption(_ text: Text) -> some View {
        text
            .font(.system(size: 12))
            .foregroundStyle(Theme.muted)
            .frame(maxWidth: .infinity)
    }
}

/// A permission question (D293): Allow and Deny when the chat can answer
/// it, else the way to the terminal, where the dialog is. Its left edge is
/// the needs-you colour — the one card on the screen that waits for the
/// person.
struct QuestionCard: View {
    let question: ChatQuestion
    let answer: (Bool) -> Void
    let terminal: () -> Void

    private var shape: RoundedRectangle {
        RoundedRectangle(cornerRadius: 24, style: .continuous)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label {
                Text(.chatAllowTool(tool: question.tool))
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(Theme.text)
            } icon: {
                Image(systemName: "hand.raised.fill")
                    .foregroundStyle(Theme.needsYou)
            }
            if !question.summary.isEmpty {
                Text(verbatim: question.summary)
                    .font(.system(size: 13, design: .monospaced))
                    .foregroundStyle(Theme.secondary)
                    .lineLimit(6)
                    .textSelection(.enabled)
            }
            // A command's detail is the command again: the summary says it.
            let repeats = question.detail.count == 1 && question.detail[0].text == question.summary
            if !question.detail.isEmpty, !repeats {
                // The first lines only: the card must leave the buttons on
                // screen; the whole edit is in the terminal.
                DiffLines(lines: Array(question.detail.prefix(12)))
            }
            if question.answerable {
                HStack(spacing: 10) {
                    Button { answer(false) } label: {
                        Text(.chatDeny)
                            .font(.system(size: 17, weight: .semibold))
                            .foregroundStyle(Theme.text)
                            .frame(maxWidth: .infinity, minHeight: 44)
                    }
                    .buttonStyle(.glass)
                    .buttonBorderShape(.capsule)
                    .accessibilityIdentifier("deny")
                    Button { answer(true) } label: {
                        Text(.chatAllow)
                            .font(.system(size: 17, weight: .semibold))
                            .foregroundStyle(Theme.background)
                            .frame(maxWidth: .infinity, minHeight: 44)
                    }
                    .buttonStyle(.glassProminent)
                    .buttonBorderShape(.capsule)
                    .tint(Theme.accent)
                    .accessibilityIdentifier("allow")
                }
                .padding(.top, 2)
            } else {
                Text(.chatAnswerInTerminal)
                    .font(.system(size: 14))
                    .foregroundStyle(Theme.secondary)
                Button(action: terminal) {
                    Label(.showTerminal, systemImage: "apple.terminal")
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(Theme.text)
                        .frame(maxWidth: .infinity, minHeight: 44)
                }
                .buttonStyle(.glass)
                .buttonBorderShape(.capsule)
            }
        }
        .padding(EdgeInsets(top: 16, leading: 20, bottom: 16, trailing: 16))
        .background {
            shape.fill(Theme.raised)
                .overlay(alignment: .leading) {
                    Theme.needsYou.frame(width: 4)
                }
                .clipShape(shape)
        }
        .overlay {
            shape.strokeBorder(Theme.needsYou.opacity(0.3), lineWidth: 1)
        }
        .shadow(color: .black.opacity(0.35), radius: 18, y: 8)
    }
}
