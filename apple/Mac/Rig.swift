#if DEBUG
import AppKit
import ImageIO
import UniformTypeIdentifiers

@MainActor
final class Rig {
    static var running: Rig?

    private let dir: URL
    private var timer: Timer?
    private var activity: NSObjectProtocol?
    private unowned let model: Model

    private typealias CreateImage = @convention(c) (CGRect, UInt32, UInt32, UInt32) -> Unmanaged<CGImage>?
    private let createImage: CreateImage? = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "CGWindowListCreateImage")
        .map { unsafeBitCast($0, to: CreateImage.self) }

    init?(model: Model) {
        guard let path = ProcessInfo.processInfo.environment["MOLF_RIG"] else { return nil }
        dir = URL(fileURLWithPath: path)
        self.model = model
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        activity = ProcessInfo.processInfo.beginActivity(options: [.userInitiated, .idleSystemSleepDisabled], reason: "rig")
        timer = Timer.scheduledTimer(withTimeInterval: 0.2, repeats: true) { _ in
            MainActor.assumeIsolated { self.poll() }
        }
    }

    private func poll() {
        let inbox = dir.appending(path: "in")
        guard let text = try? String(contentsOf: inbox, encoding: .utf8), !text.isEmpty else { return }
        try? FileManager.default.removeItem(at: inbox)
        for line in text.split(separator: "\n") {
            let words = line.split(separator: " ", maxSplits: 1).map(String.init)
            run(words[0], words.count > 1 ? words[1] : "")
        }
    }

    private func run(_ command: String, _ argument: String) {
        let window = NSApp.keyWindow ?? NSApp.windows.first { $0.isVisible && $0.canBecomeKey }
        switch command {
        case "shot": shot(argument)
        case "type": (window?.firstResponder as? TerminalView)?.insertText(argument, replacementRange: NSRange(location: NSNotFound, length: 0))
        case "key":
            if let view = window?.firstResponder as? TerminalView {
                model.core.key(host: local, session: view.session, key: argument, mods: 0, text: nil)
            }
        case "menu": press(argument, in: NSApp.mainMenu)
        case "open":
            if let row = model.sessions.first(where: { $0.name == argument }) {
                _ = model.reveal(row.id)
            }
        case "views":
            var lines: [String] = []
            func walk(_ view: NSView) {
                if let terminal = view as? TerminalView {
                    lines.append("terminal \(terminal.session) \(terminal.convert(terminal.bounds, to: nil)) \(terminal.debugState) layer \(String(describing: terminal.layer?.frame)) hidden \(terminal.isHiddenOrHasHiddenAncestor)")
                }
                view.subviews.forEach(walk)
            }
            if let content = window?.contentView { walk(content) }
            try? lines.joined(separator: "\n").write(to: dir.appending(path: "views.txt"), atomically: true, encoding: .utf8)
        case "keydown":
            let parts = argument.split(separator: " ", maxSplits: 2).map(String.init)
            guard parts.count >= 2, let code = UInt16(parts[0]), let window else { break }
            var flags: NSEvent.ModifierFlags = []
            if parts[1].contains("c") { flags.insert(.control) }
            if parts[1].contains("o") { flags.insert(.option) }
            if parts[1].contains("s") { flags.insert(.shift) }
            let chars = parts.count > 2 ? parts[2] : ""
            for type in [NSEvent.EventType.keyDown, .keyUp] {
                if let event = NSEvent.keyEvent(
                    with: type, location: .zero, modifierFlags: flags, timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: window.windowNumber, context: nil, characters: chars, charactersIgnoringModifiers: chars,
                    isARepeat: false, keyCode: code
                ) {
                    window.sendEvent(event)
                }
            }
        case "tabs":
            let text = NSApp.windows.filter { $0.canBecomeKey }.map { window in
                "\(window.windowNumber) visible \(window.isVisible) key \(window.isKeyWindow) mode \(window.tabbingMode.rawValue) group \(window.tabGroup?.windows.map(\.windowNumber) ?? []) selected \(window.tabGroup?.selectedWindow === window) label \((window.tab.accessoryView as? NSTextField)?.stringValue ?? "-")"
            }.joined(separator: "\n")
            try? text.write(to: dir.appending(path: "tabs.txt"), atomically: true, encoding: .utf8)
        case "front": NSApp.activate()
        case "quit": NSApp.terminate(nil)
        case "query": model.query = argument
        case "pair": model.pairing = true
        case "settings": model.settingsOpener?()
        case "palette": model.palette = argument == "commands" ? .commands : .sessions
        case "stop": argument.split(separator: " ").compactMap { UInt64($0) }.forEach { model.stop($0) }
        case "state":
            let text = "state \(model.state) sessions \(model.sessions.map(\.name)) tabs \(model.tabs.values.map(\.tree.sessions)) windows \(NSApp.windows.map { "\($0.title) \($0.isVisible) \(type(of: $0))" }) current \(String(describing: model.current))\n"
            try? text.write(to: dir.appending(path: "state.txt"), atomically: true, encoding: .utf8)
        default: break
        }
    }

    private func press(_ title: String, in menu: NSMenu?) {
        guard let menu else { return }
        for (index, item) in menu.items.enumerated() {
            if item.title == title {
                menu.performActionForItem(at: index)
                return
            }
            press(title, in: item.submenu)
        }
    }

    private func shot(_ name: String) {
        for (index, window) in NSApp.windows.filter({ $0.isVisible && $0.windowNumber > 0 }).enumerated() {
            guard let image = createImage?(.null, 1 << 3, UInt32(truncatingIfNeeded: window.windowNumber), 1 | 8)?.takeRetainedValue() else { continue }
            let url = dir.appending(path: "\(name)-\(index).png")
            guard let destination = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else { continue }
            CGImageDestinationAddImage(destination, image, nil)
            CGImageDestinationFinalize(destination)
        }
    }
}
#endif
