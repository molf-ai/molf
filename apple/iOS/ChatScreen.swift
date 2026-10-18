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
    @FocusState private var composing: Bool

    var body: some View {
        let chat = model.chat
        let working = model.row(ref)?.agent?.state == .working
        VStack(spacing: 0) {
            Group {
                if let chat, chat.loaded {
                    if chat.rows.isEmpty, chat.pending.isEmpty {
                        ContentUnavailableView {
                            Text(.chatEmpty)
                        } description: {
                            Text(.chatEmptyDetail)
                        }
                    } else {
                        transcript(chat)
                    }
                } else {
                    ProgressView()
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .frame(maxHeight: .infinity)
            if let question = chat?.question {
                QuestionCard(question: question) { allow in
                    model.chatAnswer(question, allow: allow)
                } terminal: {
                    model.setMode(.terminal, for: ref)
                }
                .padding(.horizontal, 12)
                .padding(.bottom, 8)
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            composer(working: working, asking: chat?.question != nil)
        }
        .animation(.snappy, value: chat?.question)
        .background(Color(uiColor: .systemBackground))
    }

    private func transcript(_ chat: ChatSnapshot) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 14) {
                if let line = [chat.model, chat.mode].compactMap({ $0 }).nonEmpty?.joined(separator: " · ") {
                    Text(verbatim: line)
                        .font(.system(size: 12))
                        .foregroundStyle(Palette.secondary)
                        .frame(maxWidth: .infinity)
                }
                ForEach(chat.rows, id: \.number) { row in
                    ChatRowView(row: row, open: $open)
                }
                ForEach(chat.pending, id: \.id) { pending in
                    PendingBubble(pending: pending) {
                        model.chatRetry(pending)
                    } forget: {
                        model.chatForget(pending)
                    }
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
        }
        .defaultScrollAnchor(.bottom)
        .defaultScrollAnchor(.bottom, for: .sizeChanges)
        .scrollDismissesKeyboard(.interactively)
        .accessibilityIdentifier("chat")
    }

    private func composer(working: Bool, asking: Bool) -> some View {
        HStack(alignment: .bottom, spacing: 8) {
            TextField(.chatMessage, text: $draft, axis: .vertical)
                .lineLimit(1...6)
                .focused($composing)
                .font(.system(size: 17))
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .background(Palette.raised, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                .overlay {
                    RoundedRectangle(cornerRadius: 20, style: .continuous)
                        .strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.5)
                }
                .accessibilityIdentifier("chat-input")
            if working {
                Button { model.chatInterrupt() } label: {
                    Image(systemName: "stop.fill")
                        .font(.system(size: 15, weight: .bold))
                        .foregroundStyle(.white)
                        .frame(width: 40, height: 40)
                        .background(Palette.destructive, in: Circle())
                }
                .accessibilityLabel(Text(.stop))
                .accessibilityIdentifier("chat-stop")
            }
            Button(action: send) {
                Image(systemName: "arrow.up")
                    .font(.system(size: 17, weight: .bold))
                    .foregroundStyle(.white)
                    .frame(width: 40, height: 40)
                    .background(sendable ? Palette.action : Color.gray.opacity(0.4), in: Circle())
            }
            .disabled(!sendable)
            .accessibilityLabel(Text(.send))
            .accessibilityIdentifier("chat-send")
        }
        .padding(.horizontal, 12)
        .padding(.top, 6)
        .padding(.bottom, 8)
        .background(.bar)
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
        case .user(let number, _), .assistant(let number, _), .thinking(let number, _): number
        case .tool(let number, _, _, _, _, _, _): number
        case .note(let number, _, _): number
        }
    }
}

struct ChatRowView: View {
    let row: ChatRow
    @Binding var open: Set<UInt64>

    var body: some View {
        switch row {
        case .user(_, let text):
            UserBubble(text: text)
        case .assistant(_, let text):
            MarkdownText(text: text)
                .frame(maxWidth: .infinity, alignment: .leading)
        case .thinking(let number, let text):
            Folded(open: isOpen(number)) {
                Label {
                    Text(.chatThinking)
                } icon: {
                    Image(systemName: "brain")
                }
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(Palette.secondary)
            } content: {
                Text(verbatim: text)
                    .font(.system(size: 14))
                    .foregroundStyle(Palette.secondary)
                    .textSelection(.enabled)
            }
        case .tool(let number, _, let name, let summary, let detail, let output, let failed):
            ToolRow(name: name, summary: summary, detail: detail, output: output, failed: failed, open: isOpen(number))
        case .note(_, let kind, let text):
            NoteRow(kind: kind, text: text)
        }
    }

    private func isOpen(_ number: UInt64) -> Binding<Bool> {
        Binding(
            get: { open.contains(number) },
            set: { if $0 { open.insert(number) } else { open.remove(number) } }
        )
    }
}

struct UserBubble: View {
    let text: String
    var faded = false

    var body: some View {
        HStack {
            Spacer(minLength: 48)
            Text(verbatim: text)
                .font(.system(size: 16))
                .foregroundStyle(.white)
                .padding(.horizontal, 14)
                .padding(.vertical, 9)
                .background(Palette.action.opacity(faded ? 0.55 : 1), in: RoundedRectangle(cornerRadius: 18, style: .continuous))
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
                    .foregroundStyle(Palette.secondary)
                case .delivered:
                    Label {
                        Text(.chatDelivered)
                    } icon: {
                        Image(systemName: "checkmark")
                    }
                    .foregroundStyle(Palette.secondary)
                case .refused:
                    Label {
                        Text(.chatRefused)
                    } icon: {
                        Image(systemName: "exclamationmark.circle.fill")
                    }
                    .foregroundStyle(Palette.danger)
                    Button(.retry, action: retry)
                        .buttonStyle(.borderless)
                    Button(.chatDelete, role: .destructive, action: forget)
                        .buttonStyle(.borderless)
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
        VStack(alignment: .leading, spacing: 8) {
            Button {
                withAnimation(.snappy) { open.toggle() }
            } label: {
                HStack(spacing: 6) {
                    header()
                    Spacer(minLength: 4)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(Palette.secondary)
                        .rotationEffect(.degrees(open ? 90 : 0))
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if open {
                content()
            }
        }
    }
}

struct ToolRow: View {
    let name: String
    let summary: String
    let detail: [ChatDetailLine]
    let output: String?
    let failed: Bool
    @Binding var open: Bool

    var body: some View {
        Folded(open: $open) {
            HStack(spacing: 8) {
                Image(systemName: toolSymbol(name))
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(Palette.secondary)
                    .frame(width: 18)
                Text(verbatim: name)
                    .font(.system(size: 14, weight: .semibold))
                if !summary.isEmpty {
                    Text(verbatim: summary)
                        .font(.system(size: 13, design: .monospaced))
                        .foregroundStyle(Palette.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                Spacer(minLength: 4)
                if output == nil {
                    ProgressView().controlSize(.mini)
                } else if failed {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(Palette.danger)
                        .accessibilityLabel(Text(.chatToolFailed))
                } else {
                    Image(systemName: "checkmark.circle.fill")
                        .foregroundStyle(.green)
                }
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
                            .foregroundStyle(failed ? Palette.danger : Color.primary)
                            .textSelection(.enabled)
                            .padding(10)
                    }
                    .background(Palette.code, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .background(Palette.tool, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }
}

/// A tool's output past this many lines is the terminal's to show: a
/// thousand-line build log would make the chat a scroll through it.
private func firstLines(_ text: String, limit: Int = 80) -> String {
    let lines = text.split(separator: "\n", omittingEmptySubsequences: false)
    guard lines.count > limit else { return text }
    return lines.prefix(limit).joined(separator: "\n") + "\n…"
}

func toolSymbol(_ name: String) -> String {
    switch name {
    case "Bash", "BashOutput", "KillShell": "terminal"
    case "Edit", "MultiEdit", "Write", "NotebookEdit": "pencil"
    case "Read": "doc.text"
    case "Grep", "Glob": "magnifyingglass"
    case "WebFetch", "WebSearch": "globe"
    case "Task", "Agent": "person.2"
    case "TodoWrite": "checklist"
    default: "wrench.and.screwdriver"
    }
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
        .background(Palette.code, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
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
        case .added: Color(uiColor: UIColor(light: 0x1A7F37, dark: 0x7EE787))
        case .removed: Color(uiColor: UIColor(light: 0xCF222E, dark: 0xFFA198))
        case .context: Palette.secondary
        }
    }

    private func fill(_ mark: ChatMark) -> Color {
        switch mark {
        case .added: Color.green.opacity(0.12)
        case .removed: Color.red.opacity(0.12)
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
                    .textSelection(.enabled)
                    .padding(10)
            }
            .background(Palette.code, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        case .error:
            Label {
                Text(verbatim: text)
            } icon: {
                Image(systemName: "exclamationmark.triangle.fill")
            }
            .font(.system(size: 14))
            .foregroundStyle(Palette.danger)
        case .interrupted:
            caption(Text(.chatInterrupted))
        case .compacted:
            caption(Text(.chatCompacted))
        }
    }

    private func caption(_ text: Text) -> some View {
        text
            .font(.system(size: 12))
            .foregroundStyle(Palette.secondary)
            .frame(maxWidth: .infinity)
    }
}

/// A permission question (D293): Allow and Deny when the chat can answer
/// it, else the way to the terminal, where the dialog is.
struct QuestionCard: View {
    let question: ChatQuestion
    let answer: (Bool) -> Void
    let terminal: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label {
                Text(.chatAllowTool(tool: question.tool))
                    .font(.system(size: 16, weight: .semibold))
            } icon: {
                Image(systemName: "hand.raised.fill")
                    .foregroundStyle(.orange)
            }
            if !question.summary.isEmpty {
                Text(verbatim: question.summary)
                    .font(.system(size: 13, design: .monospaced))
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
                            .frame(maxWidth: .infinity, minHeight: 44)
                    }
                    .buttonStyle(.bordered)
                    .buttonBorderShape(.capsule)
                    .accessibilityIdentifier("deny")
                    Button { answer(true) } label: {
                        Text(.chatAllow)
                            .font(.system(size: 17, weight: .semibold))
                            .frame(maxWidth: .infinity, minHeight: 44)
                    }
                    .buttonStyle(.borderedProminent)
                    .buttonBorderShape(.capsule)
                    .tint(Palette.action)
                    .accessibilityIdentifier("allow")
                }
            } else {
                Text(.chatAnswerInTerminal)
                    .font(.system(size: 14))
                    .foregroundStyle(Palette.secondary)
                Button(action: terminal) {
                    Label(.showTerminal, systemImage: "apple.terminal")
                        .font(.system(size: 17, weight: .semibold))
                        .frame(maxWidth: .infinity, minHeight: 44)
                }
                .buttonStyle(.bordered)
                .buttonBorderShape(.capsule)
            }
        }
        .padding(16)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 24, style: .continuous)
                .strokeBorder(Color.orange.opacity(0.35), lineWidth: 1)
        }
    }
}
