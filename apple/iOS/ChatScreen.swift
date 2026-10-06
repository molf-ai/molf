import SwiftUI

extension ChatEntry {
    var number: UInt64 {
        switch self {
        case .user(let number, _), .assistant(let number, _), .tool(let number, _, _, _, _): number
        }
    }
}

let chatModels = ["opus", "sonnet", "haiku"]
let chatEfforts = ["low", "medium", "high", "xhigh", "max"]

func effortName(_ level: String) -> LocalizedStringResource? {
    switch level {
    case "low": .effortLow
    case "medium": .effortMedium
    case "high": .effortHigh
    case "xhigh": .effortExtraHigh
    case "max": .effortMax
    default: nil
    }
}

func modeName(_ mode: String) -> LocalizedStringResource? {
    switch mode {
    case "default": .modeDefault
    case "acceptEdits": .modeAcceptEdits
    case "plan": .modePlan
    case "auto": .modeAuto
    case "bypassPermissions": .modeBypass
    case "dontAsk": .modeDontAsk
    default: nil
    }
}

func markdown(_ text: String) -> AttributedString {
    (try? AttributedString(markdown: text, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(text)
}

struct ChatScreen: View {
    let model: Model
    let ref: SessionRef
    @State private var draft = ""
    @State private var opened: Set<UInt64> = []
    @FocusState private var typing: Bool

    private var working: Bool {
        model.row(ref)?.agent?.state == .working
    }

    var body: some View {
        let chat = model.chat
        VStack(spacing: 0) {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 10) {
                    ForEach(chat?.entries ?? [], id: \.number) { entry in
                        ChatRow(entry: entry, opened: opened.contains(entry.number)) {
                            if opened.remove(entry.number) == nil {
                                opened.insert(entry.number)
                            }
                        }
                    }
                    if let streaming = chat?.streaming, !streaming.isEmpty {
                        Text(markdown(streaming))
                            .font(.system(size: 16))
                            .foregroundStyle(Palette.secondary)
                            .accessibilityIdentifier("chat-streaming")
                    }
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
            }
            .defaultScrollAnchor(.bottom)
            .scrollDismissesKeyboard(.interactively)
            let suggestions = model.commands(matching: draft)
            if !suggestions.isEmpty {
                CommandSuggestions(commands: suggestions) { draft = "/\($0.name) " }
                    .padding(.horizontal, 8)
                    .padding(.bottom, 6)
            }
            if let question = chat?.question {
                QuestionCard(question: question) { model.answerChat(allow: $0) }
                    .padding(.horizontal, 8)
                    .padding(.bottom, 8)
            }
            composer(chat)
        }
    }

    private func composer(_ chat: ChatSnapshot?) -> some View {
        let interrupts = working && draft.isEmpty
        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .bottom, spacing: 8) {
                TextField(.chatPlaceholder, text: $draft, axis: .vertical)
                    .lineLimit(1...6)
                    .focused($typing)
                    .font(.system(size: 17))
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(Palette.raised, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                    .accessibilityIdentifier("chat-field")
                Button {
                    if interrupts {
                        model.interruptChat()
                    } else {
                        model.sendToChat(draft)
                        draft = ""
                    }
                } label: {
                    Image(systemName: interrupts ? "stop.fill" : "arrow.up")
                        .font(.system(size: 17, weight: .bold))
                        .foregroundStyle(.white)
                        .frame(width: 40, height: 40)
                        .background(interrupts ? Palette.destructive : Palette.action, in: Circle())
                }
                .disabled(!interrupts && draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                .accessibilityLabel(Text(interrupts ? .chatInterrupt : .send))
                .accessibilityIdentifier("chat-send")
            }
            HStack(spacing: 14) {
                Menu {
                    ForEach(chatModels, id: \.self) { name in
                        Button { model.chooseModel(name) } label: { Text(verbatim: name) }
                    }
                } label: {
                    HStack(spacing: 3) {
                        if let current = chat?.model {
                            Text(verbatim: current)
                        } else {
                            Text(.chatModel)
                        }
                        Image(systemName: "chevron.down").font(.system(size: 10, weight: .semibold))
                    }
                }
                .accessibilityIdentifier("chat-model")
                Menu {
                    ForEach(chatEfforts, id: \.self) { level in
                        Button { model.chooseEffort(level) } label: {
                            if let name = effortName(level) { Text(name) } else { Text(verbatim: level) }
                        }
                    }
                } label: {
                    HStack(spacing: 3) {
                        Text(.chatEffort)
                        Image(systemName: "chevron.down").font(.system(size: 10, weight: .semibold))
                    }
                }
                .accessibilityIdentifier("chat-effort")
                if let mode = chat?.mode {
                    if let name = modeName(mode) { Text(name) } else { Text(verbatim: mode) }
                }
                Spacer(minLength: 0)
            }
            .font(.system(size: 13))
            .foregroundStyle(Palette.secondary)
            .tint(Palette.secondary)
            .padding(.horizontal, 8)
        }
        .padding(8)
        .background(Palette.panel, in: RoundedRectangle(cornerRadius: 28, style: .continuous))
        .padding(.horizontal, 8)
        .padding(.bottom, 8)
    }
}

struct ChatRow: View {
    let entry: ChatEntry
    let opened: Bool
    let toggle: () -> Void

    var body: some View {
        switch entry {
        case .user(let number, let text):
            Text(verbatim: text)
                .font(.system(size: 16))
                .textSelection(.enabled)
                .padding(.horizontal, 14)
                .padding(.vertical, 9)
                .background(Palette.raised, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                .frame(maxWidth: .infinity, alignment: .trailing)
                .padding(.leading, 48)
                .accessibilityIdentifier("chat-user-\(number)")
        case .assistant(let number, let text):
            Text(markdown(text))
                .font(.system(size: 16))
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityIdentifier("chat-assistant-\(number)")
        case .tool(let number, let name, let summary, let output, let failed):
            VStack(alignment: .leading, spacing: 6) {
                Button(action: toggle) {
                    HStack(spacing: 8) {
                        Image(systemName: opened ? "chevron.down" : "chevron.right")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(Palette.secondary)
                            .frame(width: 12)
                        Text(verbatim: name).font(.system(size: 14, weight: .semibold))
                        Text(verbatim: summary)
                            .font(.system(size: 13, design: .monospaced))
                            .foregroundStyle(Palette.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                        Spacer(minLength: 0)
                        if output == nil {
                            ProgressView().controlSize(.mini)
                        } else if failed {
                            Image(systemName: "xmark").foregroundStyle(Palette.danger)
                                .accessibilityLabel(Text(.chatToolFailed))
                        } else {
                            Image(systemName: "checkmark").foregroundStyle(.green)
                        }
                    }
                    .font(.system(size: 12, weight: .semibold))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                if opened, let output {
                    ScrollView(.horizontal) {
                        Text(verbatim: output)
                            .font(.system(size: 12, design: .monospaced))
                            .textSelection(.enabled)
                            .fixedSize()
                    }
                    .frame(maxHeight: 320)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(Palette.raised.opacity(0.6), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("chat-tool-\(number)")
        }
    }
}

struct QuestionCard: View {
    let question: ChatQuestion
    let answer: (Bool) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: "hand.raised.fill").foregroundStyle(Palette.notice)
                Text(verbatim: question.tool).font(.system(size: 15, weight: .semibold))
            }
            if !question.summary.isEmpty {
                Text(verbatim: question.summary)
                    .font(.system(size: 13, design: .monospaced))
                    .lineLimit(4)
                    .truncationMode(.middle)
            }
            if !question.detail.isEmpty {
                ScrollView([.vertical, .horizontal]) {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(question.detail.enumerated()), id: \.offset) { _, line in
                            DiffLineView(line: line)
                        }
                    }
                }
                .frame(height: min(CGFloat(question.detail.count) * 17 + 2, 180))
                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
            HStack(spacing: 10) {
                Button { answer(false) } label: {
                    Text(.chatDeny).frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered)
                .accessibilityIdentifier("chat-deny")
                Button { answer(true) } label: {
                    Text(.chatAllow).frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .accessibilityIdentifier("chat-allow")
            }
            .controlSize(.large)
        }
        .padding(14)
        .background(Palette.raised, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat-question")
    }
}

struct DiffLineView: View {
    let line: ChatDiffLine

    var body: some View {
        let (mark, tint): (String, Color) = switch line.mark {
        case .added: ("+", .green)
        case .removed: ("-", Palette.danger)
        case .context: (" ", .clear)
        }
        HStack(spacing: 6) {
            Text(verbatim: mark).foregroundStyle(tint == .clear ? Palette.secondary : tint)
            Text(verbatim: line.text)
        }
        .font(.system(size: 12, design: .monospaced))
        .lineLimit(1)
        .fixedSize()
        .frame(minWidth: 0, maxWidth: .infinity, minHeight: 17, alignment: .leading)
        .background(tint.opacity(0.14))
    }
}

struct CommandSuggestions: View {
    let commands: [ChatCommandRow]
    let pick: (ChatCommandRow) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(commands, id: \.name) { command in
                Button { pick(command) } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Text(verbatim: "/\(command.name)")
                            .font(.system(size: 15, weight: .semibold, design: .monospaced))
                        Text(verbatim: command.description)
                            .font(.system(size: 13))
                            .foregroundStyle(Palette.secondary)
                            .lineLimit(1)
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 9)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("chat-command-\(command.name)")
            }
        }
        .padding(.vertical, 4)
        .background(Palette.raised, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
    }
}
