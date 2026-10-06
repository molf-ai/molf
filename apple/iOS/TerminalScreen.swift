import PhotosUI
import SwiftUI
import UIKit

struct TerminalScreen: View {
    let model: Model
    let ref: SessionRef
    @State private var keyboard = false
    @State private var picked: [PhotosPickerItem] = []
    @Environment(\.colorScheme) private var system

    private var terminalScheme: ColorScheme {
        model.terminalBackground.map(scheme(on:)) ?? system
    }

    var body: some View {
        let attaching = model.attaching > 0
        let chatting = model.showsChat
        Group {
            if chatting {
                ChatScreen(model: model, ref: ref)
            } else {
                VStack(spacing: 0) {
                    TerminalRepresentable(model: model, red: model.dictation?.ref == ref)
                        .padding(EdgeInsets(top: 12, leading: 8, bottom: 8, trailing: 8))
                        .overlay(alignment: .top) {
                            if let progress = model.row(ref)?.progress {
                                ProgressStrip(progress: progress)
                            }
                        }
                    KeyPanel(model: model, host: ref.host)
                        .padding(.horizontal, 8)
                        .padding(.bottom, keyboard ? 8 : -8)
                }
            }
        }
        .background(Color(uiColor: model.terminalBackground.map { UIColor(rgb: $0) } ?? Palette.terminal).ignoresSafeArea())
        .environment(\.colorScheme, terminalScheme)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .principal) {
                TerminalTitle(row: model.row(ref))
                    .environment(\.colorScheme, terminalScheme)
            }
            if model.canChat(ref) {
                ToolbarItem(placement: .topBarTrailing) {
                    Button { model.toggleChat(ref) } label: {
                        if chatting {
                            Label(.viewTerminal, systemImage: "apple.terminal")
                        } else {
                            Label(.viewChat, systemImage: "bubble.left.and.text.bubble.right")
                        }
                    }
                    .tint(.primary)
                    .accessibilityIdentifier("chat-toggle")
                    .environment(\.colorScheme, terminalScheme)
                }
            }
            if !chatting {
                ToolbarItem(placement: .topBarTrailing) {
                    PhotosPicker(selection: $picked, matching: .images, preferredItemEncoding: .compatible) {
                        if attaching {
                            ProgressView()
                        } else {
                            Label(.attachPhotos, systemImage: "photo.badge.plus")
                        }
                    }
                    .disabled(attaching)
                    .tint(.primary)
                    .accessibilityIdentifier("attach")
                    .environment(\.colorScheme, terminalScheme)
                }
            }
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    SessionActions(model: model, ref: ref)
                } label: {
                    Label(.sessionActions, systemImage: "ellipsis")
                }
                .tint(.primary)
                .environment(\.colorScheme, terminalScheme)
            }
        }
        .onChange(of: picked) { _, items in
            guard !items.isEmpty else { return }
            picked = []
            Task { await model.attach(items) }
        }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in
            keyboard = true
        }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in
            keyboard = false
        }
    }
}

struct TerminalTitle: View {
    let row: SessionRow?

    var body: some View {
        VStack(spacing: 0) {
            Text(verbatim: row?.name ?? "")
                .font(.system(size: 17, weight: .semibold))
            if let row {
                StatusText(status: status(of: row))
                    .font(.system(size: 13))
                    .foregroundStyle(Palette.secondary)
            }
        }
        .lineLimit(1)
    }
}

struct KeyPanel: View {
    let model: Model
    let host: String
    @State private var line = ""
    @FocusState private var lineFocused: Bool

    var body: some View {
        let rows = model.keys(for: host)
        VStack(spacing: 8) {
            if let dictation = model.dictation {
                DictationRow(dictation: dictation) { model.discardDictation() }
            } else if model.textLine {
                textLine
            }
            Grid(horizontalSpacing: 6, verticalSpacing: 6) {
                ForEach(0..<2, id: \.self) { index in
                    GridRow {
                        let keys = rows.indices.contains(index) ? Array(rows[index].keys.prefix(7)) : []
                        ForEach(0..<7, id: \.self) { column in
                            if keys.indices.contains(column) {
                                KeyCap(key: keys[column], active: active(keys[column])) { model.tap(keys[column], popup: $0) }
                            } else {
                                Color.clear.frame(height: 42)
                            }
                        }
                        if index == 0 {
                            if model.voice[host] == true {
                                micKey
                            } else {
                                Color.clear.frame(height: 42)
                            }
                        } else {
                            textLineToggle
                        }
                    }
                }
            }
        }
        .padding(8)
        .background(Palette.panel, in: RoundedRectangle(cornerRadius: 28, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 28, style: .continuous)
                .strokeBorder(.white.opacity(0.08), lineWidth: 0.5)
        }
    }

    private func active(_ key: ExtraKeyInfo) -> Bool {
        switch key.role {
        case .ctrl: model.sticky & 2 != 0
        case .alt: model.sticky & 4 != 0
        case .shift: model.sticky & 1 != 0
        default: false
        }
    }

    private var micKey: some View {
        let recording = model.dictation.map { !$0.transcribing } ?? false
        return Button { model.toggleDictation() } label: {
            Group {
                if recording {
                    RoundedRectangle(cornerRadius: 3).fill(.white).frame(width: 14, height: 14)
                } else {
                    Image(systemName: "mic").font(.system(size: 18))
                }
            }
            .foregroundStyle(recording ? .white : .primary)
            .frame(maxWidth: .infinity, minHeight: 42, maxHeight: 42)
            .background(recording ? Palette.destructive : Palette.key, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .shadow(color: Palette.keyShadow, radius: 0, y: 1)
        }
        .accessibilityLabel(Text(recording ? .dictateStop : .dictate))
        .accessibilityIdentifier("mic")
    }

    private var textLineToggle: some View {
        Button { model.textLine.toggle() } label: {
            Image(systemName: "keyboard")
                .font(.system(size: 17))
                .foregroundStyle(model.textLine ? .white : .primary)
                .frame(maxWidth: .infinity, minHeight: 42, maxHeight: 42)
                .background(model.textLine ? Palette.action : Palette.key, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                .shadow(color: Palette.keyShadow, radius: 0, y: 1)
        }
        .accessibilityLabel(Text(.typeALine))
        .accessibilityIdentifier("text-line-key")
    }

    private var textLine: some View {
        HStack(spacing: 8) {
            TextField(.lineToSend, text: $line)
                .focused($lineFocused)
                .submitLabel(.send)
                .onSubmit(send)
                .font(.system(size: 17))
                .padding(.horizontal, 16)
                .frame(height: 40)
                .background(Palette.raised, in: Capsule())
                .accessibilityIdentifier("text-line")
            Button(action: send) {
                Image(systemName: "arrow.up")
                    .font(.system(size: 17, weight: .bold))
                    .foregroundStyle(.white)
                    .frame(width: 40, height: 40)
                    .background(Palette.action, in: Circle())
            }
            .accessibilityLabel(Text(.send))
        }
        .onAppear { lineFocused = true }
    }

    private func send() {
        model.submit(line)
        line = ""
        lineFocused = true
    }
}

struct KeyCap: View {
    let key: ExtraKeyInfo
    let active: Bool
    let press: (String?) -> Void

    var body: some View {
        label
            .font(.system(size: 14, weight: .medium))
            .foregroundStyle(active ? .white : .primary)
            .frame(maxWidth: .infinity, minHeight: 42, maxHeight: 42)
            .background(active ? Palette.action : Palette.key, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .shadow(color: Palette.keyShadow, radius: 0, y: 1)
            .overlay(alignment: .topTrailing) {
                if let popup = key.popup {
                    Text(verbatim: popup)
                        .font(.system(size: 9))
                        .foregroundStyle(Palette.secondary)
                        .padding(EdgeInsets(top: 3, leading: 0, bottom: 0, trailing: 5))
                }
            }
            .contentShape(Rectangle())
            .gesture(DragGesture(minimumDistance: 0).onEnded { drag in
                if drag.translation.height < -24, let popup = key.popup {
                    press(popup)
                } else if abs(drag.translation.height) < 12, abs(drag.translation.width) < 12 {
                    press(nil)
                }
            })
            .accessibilityElement()
            .accessibilityLabel(accessibilityName)
            .accessibilityAddTraits(.isButton)
            .accessibilityIdentifier("key-\(key.key)")
            .accessibilityAction { press(nil) }
    }

    @ViewBuilder
    private var label: some View {
        if let symbol = keySymbol(key.key) {
            Image(systemName: symbol).font(.system(size: 16, weight: .semibold))
        } else {
            Text(verbatim: key.key).minimumScaleFactor(0.6).lineLimit(1)
        }
    }

    private var accessibilityName: Text {
        keyName(key.key).map { Text($0) } ?? Text(verbatim: key.key)
    }
}

func keySymbol(_ name: String) -> String? {
    switch name.lowercased() {
    case "up": "arrow.up"
    case "down": "arrow.down"
    case "left": "arrow.left"
    case "right": "arrow.right"
    default: nil
    }
}

func keyName(_ name: String) -> LocalizedStringResource? {
    switch name.lowercased() {
    case "esc": .keyEscape
    case "tab": .keyTab
    case "home": .keyHome
    case "end": .keyEnd
    case "pgup": .keyPageUp
    case "pgdn": .keyPageDown
    case "up": .keyUp
    case "down": .keyDown
    case "left": .keyLeft
    case "right": .keyRight
    case "ctrl": .keyControl
    case "alt": .keyAlt
    case "shift": .keyShift
    case "-": .keyDash
    default: nil
    }
}

struct DictationRow: View {
    let dictation: Dictation
    let discard: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Button(action: discard) {
                Image(systemName: "xmark")
                    .font(.system(size: 15, weight: .bold))
                    .foregroundStyle(.primary)
                    .frame(width: 40, height: 40)
                    .background(Palette.raised, in: Circle())
            }
            .accessibilityLabel(Text(.discardRecording))
            .accessibilityIdentifier("discard")
            HStack(spacing: 10) {
                if dictation.transcribing {
                    ProgressView().controlSize(.small)
                    Text(.transcribing)
                        .foregroundStyle(Palette.secondary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                } else {
                    Circle().fill(Color(rgb: 0xFF453A)).frame(width: 8, height: 8)
                    HStack(spacing: 3) {
                        ForEach(Array(dictation.levels.enumerated()), id: \.offset) { _, level in
                            RoundedRectangle(cornerRadius: 2)
                                .fill(Palette.danger)
                                .frame(width: 3, height: 3 + 19 * CGFloat(min(max(level, 0), 1)))
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                Text(Duration.seconds(Double(dictation.seconds)).formatted(.time(pattern: .minuteSecond)))
                    .monospacedDigit()
            }
            .font(.system(size: 15))
            .padding(.horizontal, 16)
            .frame(height: 40)
            .background(Palette.raised, in: Capsule())
        }
    }
}
