import AppKit
import SwiftUI

@main
struct MolfApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @State private var model = Model.live()

    init() {
        let arguments = UserDefaults.standard.volatileDomain(forName: UserDefaults.argumentDomain)
        UserDefaults.standard.setVolatileDomain(arguments.merging(["AppleWindowTabbingMode": "always"]) { given, _ in given }, forName: UserDefaults.argumentDomain)
    }

    var body: some Scene {
        WindowGroup(for: UUID.self) { $id in
            WindowView(model: model, id: $id)
                .onAppear { delegate.model = model }
        }
        .restorationBehavior(.disabled)
        .defaultLaunchBehavior(.presented)
        .defaultSize(width: 1100, height: 720)
        .commands { MolfCommands(model: model) }
        Settings {
            SettingsView(preferences: Preferences(core: model.core))
        }
        MenuBarExtra {
            StatusMenu(model: model)
        } label: {
            Image(systemName: model.needing.isEmpty ? "apple.terminal" : "apple.terminal.fill")
        }
    }
}

struct StatusMenu: View {
    let model: Model

    var body: some View {
        if !model.needing.isEmpty {
            Section(.needsYouSection) { rows(model.needing) }
        }
        if !model.working.isEmpty {
            Section(.workingSection) { rows(model.working) }
        }
        Divider()
        Button(.openMolf) {
            NSApp.activate()
            if let first = model.sessions.first { model.openRequest(first.id) }
        }
        Button(.pairAPhone) {
            NSApp.activate()
            model.pairing = true
        }
        Button(.stopDaemon) { model.core.shutdown(host: local) }
        Divider()
        Button(.quitMolf) { NSApp.terminate(nil) }.keyboardShortcut("q")
    }

    private func rows(_ rows: [SessionRow]) -> some View {
        ForEach(rows, id: \.id) { row in
            Button {
                NSApp.activate()
                model.openRequest(row.id)
            } label: {
                Text(verbatim: row.name)
                line(status(of: row))
            }
        }
    }
}

struct MolfCommands: Commands {
    let model: Model

    var body: some Commands {
        CommandGroup(replacing: .newItem) {
            Button(.newTab) { model.newTab(separate: false) }.keyboardShortcut("t")
            Button(.newWindow) { model.newTab(separate: true) }.keyboardShortcut("n")
            Divider()
            Button(.splitRight) { model.splitCurrent(.across) }.keyboardShortcut("d")
            Button(.splitDown) { model.splitCurrent(.down) }.keyboardShortcut("d", modifiers: [.command, .shift])
        }
        CommandGroup(after: .pasteboard) {
            Divider()
            Button(.find) { model.finding = model.focused }.keyboardShortcut("f")
            Button(.findNext) { model.findAgain(backward: false) }.keyboardShortcut("g")
            Button(.findPrevious) { model.findAgain(backward: true) }.keyboardShortcut("g", modifiers: [.command, .shift])
            Divider()
            Button(.dictateToggle) { model.toggleDictation() }.keyboardShortcut("q", modifiers: .control).disabled(!model.voice)
            Button(.dictateCancel) { model.discardDictation() }.disabled(model.recording == nil)
        }
        CommandGroup(replacing: .saveItem) {
            Button(.closePane) { model.closeFocused() }.keyboardShortcut("w")
            Button(.closeWindow) { NSApp.keyWindow?.performClose(nil) }.keyboardShortcut("w", modifiers: [.command, .shift])
        }
        CommandGroup(after: .toolbar) {
            Button(.biggerText) { model.zoom(1) }.keyboardShortcut("+")
            Button(.smallerText) { model.zoom(-1) }.keyboardShortcut("-")
            Button(.actualSize) { model.zoom(nil) }.keyboardShortcut("0")
        }
        CommandGroup(after: .windowArrangement) {
            Divider()
            ForEach(1...9, id: \.self) { number in
                Button(.showTab(number: number)) { model.selectTab(number) }
                    .keyboardShortcut(KeyEquivalent(Character("\(number)")))
            }
        }
        CommandGroup(before: .sidebar) {
            Button(.goToSession) { model.palette = .sessions }.keyboardShortcut("k")
            Button(.commandPalette) { model.palette = .commands }.keyboardShortcut("p", modifiers: [.command, .shift])
            Divider()
        }
    }
}
