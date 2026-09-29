import AppKit
import SwiftUI

@main
struct MolfApp: App {
    @State private var model = Model.live()

    var body: some Scene {
        WindowGroup(for: UUID.self) { $id in
            WindowView(model: model, id: $id)
        }
        .restorationBehavior(.disabled)
        .defaultLaunchBehavior(.presented)
        .defaultSize(width: 1100, height: 720)
        .commands { MolfCommands(model: model) }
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
    @Environment(\.openWindow) private var openWindow

    private var tab: UUID? { model.current }
    private var focus: UInt64? { tab.flatMap { model.tabs[$0]?.focus } }

    var body: some Commands {
        CommandGroup(replacing: .newItem) {
            Button(.newTab) { open(joining: tab.flatMap(model.window)) }.keyboardShortcut("t")
            Button(.newWindow) { open(joining: nil) }.keyboardShortcut("n")
            Divider()
            Button(.splitRight) { split(.across) }.keyboardShortcut("d")
            Button(.splitDown) { split(.down) }.keyboardShortcut("d", modifiers: [.command, .shift])
        }
        CommandGroup(after: .pasteboard) {
            Divider()
            Button(.find) { model.finding = focus }.keyboardShortcut("f")
            Button(.findNext) { model.findAgain(backward: false) }.keyboardShortcut("g")
            Button(.findPrevious) { model.findAgain(backward: true) }.keyboardShortcut("g", modifiers: [.command, .shift])
        }
        CommandGroup(replacing: .saveItem) {
            Button(.closePane) {
                guard let focus else { return NSApp.keyWindow?.performClose(nil) ?? () }
                model.asking = tab
                model.close(focus)
            }
            .keyboardShortcut("w")
            Button(.closeWindow) { NSApp.keyWindow?.performClose(nil) }.keyboardShortcut("w", modifiers: [.command, .shift])
        }
    }

    private func open(joining window: NSWindow?) {
        let near = focus
        Task {
            guard let session = await model.spawn(near: near) else { return }
            openWindow(value: model.open(session, joining: window))
        }
    }

    private func split(_ axis: Axis) {
        guard let tab else { return }
        Task { await model.split(tab, axis) }
    }
}
