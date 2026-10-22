#if DEBUG
import AppKit
import SwiftUI
import GhosttyKit
import ImageIO
import UniformTypeIdentifiers

@MainActor
final class Rig {
    static var running: Rig?

    private let dir: URL
    private var timer: Timer?
    private var activity: NSObjectProtocol?
    private var menus: NSObjectProtocol?
    private var choice: String??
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
        menus = NotificationCenter.default.addObserver(forName: Notification.Name("NSMenuWillOpenNotification"), object: nil, queue: .main) { note in
            guard let menu = note.object as? NSMenu else { return }
            DispatchQueue.main.async { MainActor.assumeIsolated { self.opened(menu) } }
        }
    }

    private func opened(_ menu: NSMenu) {
        menu.update()
        let text = menu.items.filter { !$0.isHidden }.map { item in
            item.isSeparatorItem ? "-" : "\(item.title) \(item.isEnabled ? "on" : "off")" + (item.submenu.map { " > " + $0.items.map { "\($0.title)\($0.state == .on ? "✓" : "")" }.joined(separator: ", ") } ?? "")
        }.joined(separator: "\n")
        try? text.write(to: dir.appending(path: "menu.txt"), atomically: true, encoding: .utf8)
        guard let choice else { return }
        self.choice = nil
        menu.cancelTracking()
        let path = choice?.split(separator: ">").map(String.init) ?? []
        let owner = path.count > 1 ? menu.items.first { $0.title == path[0] }?.submenu : menu
        if let owner, let last = path.last, let index = owner.items.firstIndex(where: { !$0.isHidden && $0.title == last }) {
            DispatchQueue.main.async { owner.performActionForItem(at: index) }
        }
    }

    private func tabButtons(in window: NSWindow) -> [NSView] {
        func all(_ view: NSView) -> [NSView] { view.subviews.flatMap { [$0] + all($0) } }
        return window.contentView?.superview.map(all)?
            .filter { NSStringFromClass(type(of: $0)) == "NSTabButton" }
            .sorted { $0.convert($0.bounds, to: nil).minX < $1.convert($1.bounds, to: nil).minX } ?? []
    }

    private func clickTab(_ argument: String, in window: NSWindow?, right: Bool) {
        let words = argument.split(separator: " ", maxSplits: 1).map(String.init)
        guard let window, let number = words.first.flatMap(Int.init), let button = tabButtons(in: window)[safe: number - 1] else { return }
        let rest = words.count > 1 ? words[1] : ""
        let frame = button.convert(button.bounds, to: nil)
        let point = NSPoint(x: frame.midX, y: frame.midY)
        if right { choice = .some(rest.isEmpty ? nil : rest) }
        let flags: NSEvent.ModifierFlags = right ? [] : rest.contains("shift") ? .shift : rest.contains("cmd") ? .command : []
        func post(_ type: NSEvent.EventType, to window: NSWindow) {
            if let event = NSEvent.mouseEvent(
                with: type, location: point, modifierFlags: flags, timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1
            ) {
                NSApp.postEvent(event, atStart: false)
            }
        }
        post(right ? .rightMouseDown : .leftMouseDown, to: window)
        guard !right, !rest.contains("noup") else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
            MainActor.assumeIsolated { post(.leftMouseUp, to: window.tabGroup?.selectedWindow ?? window) }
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
        let window = NSApp.keyWindow ?? NSApp.windows.first { $0.isVisible && $0.canBecomeKey && ($0.tabGroup?.selectedWindow ?? $0) === $0 }
        switch command {
        case "shot": shot(argument)
        case "type":
            if let ghostty = window?.firstResponder as? GhosttySurfaceView {
                ghostty.commit(GHOSTTY_ACTION_PRESS, argument)
            }
            (window?.firstResponder as? TerminalView)?.insertText(argument, replacementRange: NSRange(location: NSNotFound, length: 0))
        case "key":
            if let ghostty = window?.firstResponder as? GhosttySurfaceView, argument == "enter" {
                ghostty.commit(GHOSTTY_ACTION_PRESS, "\r")
            }
            if let view = window?.firstResponder as? TerminalView {
                model.core.key(host: local, session: view.session, key: argument, mods: 0, text: nil)
            }
        case "menu": press(argument, in: NSApp.mainMenu)
        case "mainmenu":
            var menu = NSApp.mainMenu
            var picked: (NSMenu, Int)?
            for title in argument.split(separator: ">").map(String.init) {
                guard let current = menu else { break }
                current.delegate?.menuNeedsUpdate?(current)
                current.update()
                guard let index = current.items.firstIndex(where: { !$0.isHidden && $0.title == title }) else { break }
                picked = current.items[index].submenu == nil ? (current, index) : nil
                menu = current.items[index].submenu
            }
            if let menu, picked == nil {
                menu.delegate?.menuNeedsUpdate?(menu)
                menu.update()
                let text = menu.items.filter { !$0.isHidden }.map { $0.isSeparatorItem ? "-" : "\($0.title)\($0.subtitle.map { " [\($0)]" } ?? "")\($0.state == .on ? " ✓" : "") \($0.isEnabled ? "on" : "off")" }
                try? text.joined(separator: "\n").write(to: dir.appending(path: "menu.txt"), atomically: true, encoding: .utf8)
            }
            if let (owner, index) = picked {
                owner.performActionForItem(at: index)
            }
        case "open":
            if let row = model.sessions.first(where: { $0.name == argument }) {
                _ = model.reveal(row.id)
            }
        case "views":
            var lines: [String] = []
            func walk(_ view: NSView) {
                if let ghostty = view as? GhosttySurfaceView {
                    lines.append("ghostty \(ghostty.link.session) \(ghostty.convert(ghostty.bounds, to: nil)) grid \(String(describing: ghostty.grid)) focused \(ghostty.window?.firstResponder === ghostty) pointer \(ghostty.pointer == .pointingHand ? "hand" : ghostty.pointer == .iBeam ? "beam" : "other") rings \(ghostty.rings) selection [\(ghostty.accessibilitySelectedText() ?? "")] scroller \(ghostty.host?.scrollerState ?? "-") visible \(ghostty.window?.occlusionState.contains(.visible) == true) feed \(ghostty.host?.feed?.state ?? "-")")
                    try? ghostty.visibleText.write(to: dir.appending(path: "text-\(ghostty.link.session).txt"), atomically: true, encoding: .utf8)
                }
                if let terminal = view as? TerminalView {
                    lines.append("terminal \(terminal.session) \(terminal.convert(terminal.bounds, to: nil)) \(terminal.debugState) layer \(String(describing: terminal.layer?.frame)) hidden \(terminal.isHiddenOrHasHiddenAncestor)")
                }
                view.subviews.forEach(walk)
            }
            if let content = window?.contentView { walk(content) }
            try? lines.joined(separator: "\n").write(to: dir.appending(path: "views.txt"), atomically: true, encoding: .utf8)
        case "post":
            let parts = argument.split(separator: " ", maxSplits: 2).map(String.init)
            guard parts.count >= 2, let code = UInt16(parts[0]), let window else { break }
            let flags = zip("mcos", [NSEvent.ModifierFlags.command, .control, .option, .shift]).reduce(into: NSEvent.ModifierFlags()) { flags, pair in
                if parts[1].contains(pair.0) { flags.insert(pair.1) }
            }
            let chars = parts.count > 2 ? (parts[2] == "up" ? "\u{F700}" : parts[2] == "down" ? "\u{F701}" : parts[2]) : ""
            for type in [NSEvent.EventType.keyDown, .keyUp] {
                if let event = NSEvent.keyEvent(
                    with: type, location: .zero, modifierFlags: flags.union(chars.unicodeScalars.first.map { $0.value >= 0xF700 } == true ? [.function, .numericPad] : []),
                    timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber, context: nil,
                    characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code
                ) {
                    NSApp.postEvent(event, atStart: false)
                }
            }
        case "keydown":
            let parts = argument.split(separator: " ", maxSplits: 2).map(String.init)
            guard parts.count >= 2, let code = UInt16(parts[0]), let window = window?.attachedSheet ?? window else { break }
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
        case "press":
            func all(_ view: NSView) -> [NSView] { view.subviews.flatMap { [$0] + all($0) } }
            let buttons = NSApp.windows.compactMap(\.contentView).flatMap(all).compactMap { $0 as? NSButton }
            buttons.first { $0.title == argument && $0.window?.isVisible == true }?.performClick(nil)
        case "fill":
            guard let sheet = NSApp.windows.first(where: { $0.isVisible && $0.isSheet }) else { break }
            func all(_ view: NSView) -> [NSView] { view.subviews.flatMap { [$0] + all($0) } }
            if let field = sheet.contentView.map(all)?.compactMap({ $0 as? NSTextField }).first(where: \.isEditable) {
                sheet.makeFirstResponder(field)
                field.currentEditor()?.selectAll(nil)
                field.currentEditor()?.insertText(argument)
            }
        case "movetab":
            let numbers = argument.split(separator: " ").compactMap { Int($0) }
            guard numbers.count == 2, let tabs = window?.tabGroup?.windows, let from = tabs[safe: numbers[0] - 1], let to = tabs[safe: numbers[1] - 1] else { break }
            if numbers[1] < numbers[0], let before = tabs[safe: numbers[1] - 2] {
                before.addTabbedWindow(from, ordered: .above)
            } else if numbers[1] < numbers[0] {
                to.addTabbedWindow(from, ordered: .below)
            } else {
                to.addTabbedWindow(from, ordered: .above)
            }
        case "barshot":
            guard let window, let bar = tabButtons(in: window).first?.superview, let layer = bar.layer else { break }
            let scale = window.backingScaleFactor
            let size = CGSize(width: bar.bounds.width * scale, height: bar.bounds.height * scale)
            guard let context = CGContext(data: nil, width: Int(size.width), height: Int(size.height), bitsPerComponent: 8, bytesPerRow: 0,
                                          space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { break }
            context.setFillColor(NSColor(rgb: model.colors.bg).cgColor)
            context.fill(CGRect(origin: .zero, size: size))
            context.scaleBy(x: scale, y: scale)
            if bar.isFlipped {
                context.translateBy(x: 0, y: bar.bounds.height)
                context.scaleBy(x: 1, y: -1)
            }
            NSAppearance.current = window.effectiveAppearance
            layer.render(in: context)
            context.makeImage().map { write($0, argument) }
        case "barcache":
            guard let window, let bar = tabButtons(in: window).first?.superview, let bitmap = bar.bitmapImageRepForCachingDisplay(in: bar.bounds) else { break }
            bar.cacheDisplay(in: bar.bounds, to: bitmap)
            bitmap.cgImage.map { write($0, argument) }
        case "focus":
            if let shown = window?.tabGroup?.selectedWindow ?? window {
                NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: shown)
            }
        case "tabclick": clickTab(argument, in: window, right: false)
        case "tabmenu": clickTab(argument, in: window, right: true)
        case "tabs":
            let text = NSApp.windows.filter { $0.canBecomeKey }.map { window in
                "\(window.windowNumber) tab \(model.id(of: window).map { String($0.uuidString.prefix(4)) } ?? "-") place \(model.id(of: window).flatMap { model.tabs[$0]?.place }.map(String.init) ?? "-") visible \(window.isVisible) key \(window.isKeyWindow) mode \(window.tabbingMode.rawValue) group \(window.tabGroup?.windows.map(\.windowNumber) ?? []) selected \(window.tabGroup?.selectedWindow === window) number \((window.tab.accessoryView as? NSHostingView<TabBadge>)?.rootView.number.map(String.init) ?? "-") delegate \(window.delegate.map { String(describing: type(of: $0)) } ?? "nil") title \(window.title)"
            }.joined(separator: "\n")
            try? text.write(to: dir.appending(path: "tabs.txt"), atomically: true, encoding: .utf8)
        case "toolbar":
            let items = window?.toolbar?.items.map { "\($0.itemIdentifier.rawValue) label [\($0.label)] title [\($0.title)] \(type(of: $0))" } ?? []
            try? items.joined(separator: "\n").write(to: dir.appending(path: "toolbar.txt"), atomically: true, encoding: .utf8)
        case "drag":
            let numbers = argument.split(separator: " ").compactMap { Double($0) }
            guard numbers.count == 4, let view = window?.firstResponder as? TerminalView, let window else { break }
            let points = [(numbers[0], numbers[1]), (numbers[2], numbers[3])].map { view.convert(NSPoint(x: $0.0, y: $0.1), to: nil) }
            func event(_ type: NSEvent.EventType, _ at: NSPoint) -> NSEvent? {
                NSEvent.mouseEvent(
                    with: type, location: at, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1
                )
            }
            [event(.leftMouseDown, points[0]), event(.leftMouseDragged, points[1]), event(.leftMouseUp, points[1])].compactMap { $0 }.forEach(window.sendEvent)
        case "gdrag", "gclick", "gmove", "gscroll", "gpreedit", "gcommit", "gfind", "gendfind", "gdictate", "gsize", "gdrop", "gclip", "gsetclip", "gmenu":
            ghostty(command, argument, in: window)
        case "draw":
            func draw(_ view: NSView) {
                if let surface = (view as? GhosttySurfaceView)?.surface {
                    ghostty_surface_set_occlusion(surface, true)
                }
                view.subviews.forEach(draw)
            }
            NSApp.windows.compactMap(\.contentView).forEach(draw)
        case "close": window?.performClose(nil)
        case "front": NSApp.activate()
        case "current", "reveal":
            guard let tab = model.tabs.keys.first(where: { $0.uuidString.hasPrefix(argument) }) else { break }
            if command == "reveal" {
                _ = model.tabs[tab].map { model.reveal($0.focus) }
            } else {
                model.current = tab
                model.window(tab)?.makeKeyAndOrderFront(nil)
            }
        case "quit":
            AppDelegate.bypass = true
            NSApp.terminate(nil)
        case "query": model.query = argument
        case "pair": model.pairing = true
        case "welcome": model.welcome = OnboardingStep(rawValue: Int(argument) ?? 0)
        case "settings": model.settingsOpener?()
        case "palette": model.palette = argument == "commands" ? .commands : .sessions
        case "stop": argument.split(separator: " ").compactMap { UInt64($0) }.forEach { model.stop($0) }
        case "state":
            let text = "finds \(String(describing: model.finds)) found \(String(describing: model.found)) ghostty \(model.look.renderer) failed \(model.ghosttyFailed)\n" + "state \(model.state) sessions \(model.sessions.map(\.name)) tabs \(model.tabs.values.map(\.tree.sessions)) windows \(NSApp.windows.map { "\($0.title) \($0.isVisible) \(type(of: $0))" }) current \(String(describing: model.current)) voice \(model.voice) recording \(model.recording != nil) welcome \(String(describing: model.welcome))\n"
            try? text.write(to: dir.appending(path: "state.txt"), atomically: true, encoding: .utf8)
        default: break
        }
    }

    private func ghostty(_ command: String, _ argument: String, in window: NSWindow?) {
        guard let window, let view = window.firstResponder as? GhosttySurfaceView ?? firstGhostty(window.contentView) else { return }
        let numbers = argument.split(separator: " ").compactMap { Double($0) }
        let point = { (x: Double, y: Double) in view.convert(NSPoint(x: x, y: view.bounds.height - y), to: nil) }
        func mouse(_ type: NSEvent.EventType, _ at: NSPoint, flags: NSEvent.ModifierFlags = [], clicks: Int = 1) {
            guard let event = NSEvent.mouseEvent(
                with: type, location: at, modifierFlags: flags, timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: clicks, pressure: 1
            ) else { return }
            switch type {
            case .leftMouseDown: view.mouseDown(with: event)
            case .leftMouseUp: view.mouseUp(with: event)
            case .leftMouseDragged: view.mouseDragged(with: event)
            default: view.mouseMoved(with: event)
            }
        }
        switch command {
        case "gdrag" where numbers.count == 4:
            let (from, to) = (point(numbers[0], numbers[1]), point(numbers[2], numbers[3]))
            mouse(.leftMouseDown, from)
            for step in 1...8 {
                let t = Double(step) / 8
                mouse(.leftMouseDragged, NSPoint(x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t))
            }
            mouse(.leftMouseUp, to)
        case "gclick" where numbers.count >= 2:
            let at = point(numbers[0], numbers[1])
            let flags: NSEvent.ModifierFlags = argument.contains("cmd") ? [.command] : []
            let clicks = numbers.count > 2 ? Int(numbers[2]) : 1
            mouse(.mouseMoved, at, flags: flags)
            for click in 1...max(1, clicks) {
                mouse(.leftMouseDown, at, flags: flags, clicks: click)
                mouse(.leftMouseUp, at, flags: flags, clicks: click)
            }
        case "gscroll" where numbers.count == 1:
            if let wheel = CGEvent(scrollWheelEvent2Source: nil, units: .line, wheelCount: 1, wheel1: Int32(numbers[0]), wheel2: 0, wheel3: 0),
               let event = NSEvent(cgEvent: wheel) {
                view.scrollWheel(with: event)
            }
        case "gpreedit": view.setMarkedText(argument, selectedRange: NSRange(location: argument.count, length: 0), replacementRange: NSRange(location: NSNotFound, length: 0))
        case "gcommit":
            view.unmarkText()
            view.commit(GHOSTTY_ACTION_PRESS, argument)
        case "gfind":
            model.finding = view.link.session
            model.query = argument
            model.findAgain(backward: true)
        case "gmove" where numbers.count >= 2:
            mouse(.mouseMoved, point(numbers[0], numbers[1]), flags: argument.contains("cmd") ? [.command] : [])
        case "gdictate": view.host?.dictating = argument == "on"
        case "gendfind": model.endFind()
        case "gsize" where numbers.count == 2: window.setContentSize(NSSize(width: numbers[0], height: numbers[1]))
        case "gdrop":
            let board = NSPasteboard(name: NSPasteboard.Name("su.molf.rig.drop"))
            board.clearContents()
            board.writeObjects([URL(fileURLWithPath: argument) as NSURL])
            if let text = view.dropped(board) {
                view.type(text)
            }
        case "gclip": try? (NSPasteboard.general.string(forType: .string) ?? "").write(to: dir.appending(path: "clip.txt"), atomically: true, encoding: .utf8)
        case "gsetclip":
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(argument.replacingOccurrences(of: "\\n", with: "\n"), forType: .string)
        case "gmenu": NSApp.sendAction(Selector(argument), to: view, from: nil)
        default: break
        }
    }

    private func firstGhostty(_ view: NSView?) -> GhosttySurfaceView? {
        guard let view else { return nil }
        if let ghostty = view as? GhosttySurfaceView { return ghostty }
        for child in view.subviews {
            if let found = firstGhostty(child) { return found }
        }
        return nil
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
            guard let image = createImage?(.null, 1 << 3, UInt32(truncatingIfNeeded: window.windowNumber), 1 | 8)?.takeRetainedValue() else {
                window.contentView.map { render($0, "\(name)-\(index)") }
                continue
            }
            write(image, "\(name)-\(index)")
        }
    }

    private func render(_ view: NSView, _ name: String) {
        if let terminal = view as? TerminalView, let bitmap = terminal.bitmapImageRepForCachingDisplay(in: terminal.bounds) {
            terminal.cacheDisplay(in: terminal.bounds, to: bitmap)
            bitmap.cgImage.map { write($0, "\(name)-terminal\(terminal.session)") }
        }
        view.subviews.forEach { render($0, name) }
    }

    private func write(_ image: CGImage, _ name: String) {
        let url = dir.appending(path: "\(name).png")
        guard let destination = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else { return }
        CGImageDestinationAddImage(destination, image, nil)
        CGImageDestinationFinalize(destination)
    }
}
#endif
