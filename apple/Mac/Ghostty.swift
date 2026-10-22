import AppKit
import GhosttyKit

final class GhosttyLink: @unchecked Sendable {
    let session: UInt64
    let core: any CoreProtocol
    weak var view: GhosttySurfaceView?

    init(session: UInt64, core: any CoreProtocol) {
        self.session = session
        self.core = core
    }

    static func from(_ userdata: UnsafeMutableRawPointer?) -> GhosttyLink? {
        userdata.map { Unmanaged<GhosttyLink>.fromOpaque($0).takeUnretainedValue() }
    }
}

@MainActor
final class GhosttyRuntime {
    static let shared = GhosttyRuntime()

    private(set) var app: ghostty_app_t?
    private var config: ghostty_config_t?
    private var dictation: ghostty_config_t?
    private var written: String?
    private let ready = ghostty_init(UInt(CommandLine.argc), CommandLine.unsafeArgv) == GHOSTTY_SUCCESS

    private init() {}

    func configure(look: Look, colors: Colors, optionAsAlt: String) {
        let text = Self.configuration(look: look, colors: colors, optionAsAlt: optionAsAlt)
        guard ready, text != written, let fresh = Self.load(text, named: "ghostty.conf"),
              let dictating = Self.load(text + "cursor-color = #ff3b30\ncursor-text = #ffffff\n", named: "ghostty-dictation.conf")
        else { return }
        written = text
        if let app {
            ghostty_app_update_config(app, fresh)
        } else {
            start(with: fresh)
        }
        [config, dictation].compactMap { $0 }.forEach(ghostty_config_free)
        config = fresh
        dictation = dictating
    }

    func dictating(_ surface: ghostty_surface_t, _ on: Bool) {
        if let chosen = on ? dictation : config {
            ghostty_surface_update_config(surface, chosen)
        }
    }

    func focus(_ active: Bool) {
        if let app {
            ghostty_app_set_focus(app, active)
        }
    }

    private func start(with config: ghostty_config_t) {
        var runtime = ghostty_runtime_config_s(
            userdata: nil,
            supports_selection_clipboard: false,
            wakeup_cb: { _ in
                DispatchQueue.main.async {
                    MainActor.assumeIsolated {
                        if let app = GhosttyRuntime.shared.app {
                            ghostty_app_tick(app)
                        }
                    }
                }
            },
            action_cb: { _, target, action in
                MainActor.assumeIsolated { GhosttyRuntime.perform(action, on: target) }
            },
            read_clipboard_cb: { userdata, location, state, _, _, _ in
                MainActor.assumeIsolated {
                    guard location == GHOSTTY_CLIPBOARD_STANDARD,
                          let surface = GhosttyLink.from(userdata)?.view?.surface,
                          let text = pastedText()
                    else { return GHOSTTY_CLIPBOARD_READ_UNAVAILABLE }
                    GhosttyRuntime.complete(surface, text: text, state: state)
                    return GHOSTTY_CLIPBOARD_READ_STARTED
                }
            },
            confirm_read_clipboard_cb: { userdata, _, state, _ in
                MainActor.assumeIsolated {
                    if let surface = GhosttyLink.from(userdata)?.view?.surface {
                        ghostty_surface_deny_clipboard_request(surface, state)
                    }
                }
            },
            write_clipboard_cb: { _, location, contents, count, _ in
                guard location == GHOSTTY_CLIPBOARD_STANDARD, let contents else { return }
                let text = (0..<count).lazy
                    .map { contents[$0] }
                    .first { $0.mime.map { String(cString: $0) } == "text/plain" }
                    .flatMap { item in item.data.map { String(decoding: Data(bytes: $0, count: item.len), as: UTF8.self) } }
                guard let text else { return }
                DispatchQueue.main.async {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(text, forType: .string)
                }
            },
            close_surface_cb: { _, _ in },
            mirror_write_cb: { userdata, bytes, count in
                guard let link = GhosttyLink.from(userdata), let bytes else { return }
                link.core.mirrorWrite(host: local, session: link.session, data: Data(bytes: bytes, count: count))
            },
            mirror_resize_cb: { userdata, cols, rows in
                guard let link = GhosttyLink.from(userdata) else { return }
                link.core.mirrorResize(host: local, session: link.session, cols: cols, rows: rows)
            }
        )
        app = ghostty_app_new(&runtime, config)
        focus(NSApp.isActive)
    }

    private static func perform(_ action: ghostty_action_s, on target: ghostty_target_s) -> Bool {
        let view = target.tag == GHOSTTY_TARGET_SURFACE
            ? ghostty_surface_userdata(target.target.surface).flatMap { GhosttyLink.from($0)?.view }
            : nil
        switch action.tag {
        case GHOSTTY_ACTION_RING_BELL:
            view?.host?.ring()
        case GHOSTTY_ACTION_OPEN_URL:
            let request = action.action.open_url
            guard let pointer = request.url else { return false }
            let text = String(decoding: Data(bytes: pointer, count: Int(request.len)), as: UTF8.self)
            guard let url = URL(string: text) ?? URL(string: "file://" + text) else { return false }
            NSWorkspace.shared.open(url)
        case GHOSTTY_ACTION_MOUSE_SHAPE:
            view?.pointer = cursor(for: action.action.mouse_shape)
        case GHOSTTY_ACTION_MOUSE_VISIBILITY:
            if action.action.mouse_visibility == GHOSTTY_MOUSE_HIDDEN {
                NSCursor.setHiddenUntilMouseMoves(true)
            }
        case GHOSTTY_ACTION_SEARCH_TOTAL:
            view?.host?.searched(total: Int(action.action.search_total.total))
        case GHOSTTY_ACTION_SEARCH_SELECTED:
            view?.host?.searched(selected: Int(action.action.search_selected.selected))
        case GHOSTTY_ACTION_SCROLLBAR:
            let bar = action.action.scrollbar
            view?.host?.scrolled(total: bar.total, offset: bar.offset, length: bar.len)
        default:
            return false
        }
        return true
    }

    private static func cursor(for shape: ghostty_action_mouse_shape_e) -> NSCursor {
        switch shape {
        case GHOSTTY_MOUSE_SHAPE_POINTER: .pointingHand
        case GHOSTTY_MOUSE_SHAPE_TEXT: .iBeam
        case GHOSTTY_MOUSE_SHAPE_CROSSHAIR: .crosshair
        case GHOSTTY_MOUSE_SHAPE_GRAB: .openHand
        case GHOSTTY_MOUSE_SHAPE_GRABBING: .closedHand
        case GHOSTTY_MOUSE_SHAPE_NOT_ALLOWED, GHOSTTY_MOUSE_SHAPE_NO_DROP: .operationNotAllowed
        case GHOSTTY_MOUSE_SHAPE_COL_RESIZE, GHOSTTY_MOUSE_SHAPE_EW_RESIZE: .resizeLeftRight
        case GHOSTTY_MOUSE_SHAPE_ROW_RESIZE, GHOSTTY_MOUSE_SHAPE_NS_RESIZE: .resizeUpDown
        default: .arrow
        }
    }

    private static func complete(_ surface: ghostty_surface_t, text: String, state: UnsafeMutableRawPointer?) {
        let data = Data(text.utf8)
        "text/plain".withCString { mime in
            data.withUnsafeBytes { raw in
                var content = ghostty_clipboard_content_s(
                    mime: mime,
                    data: raw.bindMemory(to: CChar.self).baseAddress,
                    len: data.count
                )
                withUnsafePointer(to: &content) { contents in
                    var done = ghostty_clipboard_complete_s(
                        contents: contents, contents_len: 1, available: nil, available_len: 0,
                        confirmed: false, remember: false
                    )
                    ghostty_surface_complete_clipboard_request(surface, &done, state)
                }
            }
        }
    }

    private static func load(_ text: String, named name: String) -> ghostty_config_t? {
        let folder = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent(Bundle.main.bundleIdentifier ?? "su.molf.app", isDirectory: true)
        let file = folder.appendingPathComponent(name)
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try text.write(to: file, atomically: true, encoding: .utf8)
        } catch {
            NSLog("molf: ghostty config not written: \(error.localizedDescription)")
            return nil
        }
        guard let config = ghostty_config_new() else { return nil }
        ghostty_config_load_file(config, file.path)
        ghostty_config_finalize(config)
        for index in 0..<ghostty_config_diagnostics_count(config) {
            let diagnostic = ghostty_config_get_diagnostic(config, index)
            if let message = diagnostic.message {
                NSLog("molf: ghostty config: \(String(cString: message))")
            }
        }
        return config
    }

    static func configuration(look: Look, colors: Colors, optionAsAlt: String) -> String {
        let hex = { (rgb: UInt32) in String(format: "#%06x", rgb) }
        let font = pixelSnapped(look)
        var lines = [
            "font-family = \(look.family == "Lilex" ? "Lilex Nerd Font Mono" : look.family)",
            "font-size = \(String(format: "%.3f", font.size))",
            "adjust-cell-height = \(String(format: "%.2f", (font.lineSpacing - 1) * 100))%",
            "font-thicken = true",
            "background = \(hex(colors.bg))",
            "foreground = \(hex(colors.fg))",
            "cursor-style = \(["bar", "underline"][safe: Int(look.cursor) - 2] ?? "block")",
            "window-padding-x = 10",
            "window-padding-y = 8",
            "window-padding-balance = false",
            "macos-option-as-alt = \(optionAsAlt)",
            "copy-on-select = \(look.copyOnSelect)",
            "confirm-close-surface = false",
            "clipboard-read = deny",
            "clipboard-write = allow",
            "clipboard-paste-protection = false",
            "shell-integration = none",
            "resize-overlay = never",
            "keybind = clear",
            "keybind = super+arrow_left=text:\\x01",
            "keybind = super+arrow_right=text:\\x05",
            "keybind = super+backspace=text:\\x15",
            "keybind = alt+arrow_left=esc:b",
            "keybind = alt+arrow_right=esc:f",
            "keybind = super+arrow_up=jump_to_prompt:-1",
            "keybind = super+arrow_down=jump_to_prompt:1",
            "keybind = super+shift+arrow_up=jump_to_prompt:-1",
            "keybind = super+shift+arrow_down=jump_to_prompt:1",
            "keybind = super+home=scroll_to_top",
            "keybind = super+end=scroll_to_bottom",
            "keybind = super+page_up=scroll_page_up",
            "keybind = super+page_down=scroll_page_down",
            "keybind = shift+home=scroll_to_top",
            "keybind = shift+end=scroll_to_bottom",
            "keybind = shift+page_up=scroll_page_up",
            "keybind = shift+page_down=scroll_page_down",
            "keybind = performable:shift+arrow_left=adjust_selection:left",
            "keybind = performable:shift+arrow_right=adjust_selection:right",
            "keybind = performable:shift+arrow_up=adjust_selection:up",
            "keybind = performable:shift+arrow_down=adjust_selection:down",
            "keybind = performable:super+j=scroll_to_selection",
        ]
        lines += colors.palette.enumerated().map { "palette = \($0.offset)=\(hex($0.element))" }
        lines += [
            colors.cursor.map { "cursor-color = \(hex($0))" },
            colors.cursorText.map { "cursor-text = \(hex($0))" },
            colors.selectionBg.map { "selection-background = \(hex($0))" },
            colors.selectionFg.map { "selection-foreground = \(hex($0))" },
        ].compactMap { $0 }
        return lines.joined(separator: "\n") + "\n"
    }

    private static func pixelSnapped(_ look: Look) -> (size: CGFloat, lineSpacing: CGFloat) {
        let regular = look.font(bold: false)
        let scale = NSScreen.main?.backingScaleFactor ?? 2
        let advance = ("M" as NSString).size(withAttributes: [.font: regular]).width * scale
        let size = regular.pointSize * max(1, advance.rounded()) / advance
        let snapped = NSFont(descriptor: regular.fontDescriptor, size: size) ?? regular
        return (size, lineHeight(regular) / (snapped.ascender - snapped.descender + snapped.leading))
    }
}

func pastedText() -> String? {
    let pasteboard = NSPasteboard.general
    let urls = pasteboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
    if !urls.isEmpty {
        return urls.map { shellEscaped($0.path) }.joined(separator: " ")
    }
    return pasteboard.string(forType: .string).flatMap { $0.isEmpty ? nil : $0 }
}

extension Array {
    subscript(safe index: Int) -> Element? {
        indices.contains(index) ? self[index] : nil
    }
}
