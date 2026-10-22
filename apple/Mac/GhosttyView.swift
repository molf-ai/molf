import AppKit
import Carbon
import GhosttyKit
import SwiftUI

struct GhosttyPane: NSViewRepresentable {
    let model: Model
    let session: UInt64
    let focused: Bool
    let onFocus: () -> Void

    func makeNSView(context: Context) -> GhosttyHost {
        GhosttyHost(model: model, session: session)
    }

    func updateNSView(_ host: GhosttyHost, context: Context) {
        host.onFocus = onFocus
        host.wanted = focused
        host.dictating = model.recording?.session == session
    }

    static func dismantleNSView(_ host: GhosttyHost, coordinator: ()) {
        host.leave()
    }
}

final class GhosttyFeed: MirrorSink, @unchecked Sendable {
    private let queue = DispatchQueue(label: "su.molf.ghostty.feed", qos: .userInteractive)
    private var surface: ghostty_surface_t?
    private var waiting: [MirrorChunk]?
    private var generation = 0
    private let shown = NSLock()
    private var summary = ""
    private let rebuild: @Sendable (Data, Int) -> Void

    init(rebuild: @escaping @Sendable (Data, Int) -> Void) {
        self.rebuild = rebuild
    }

    var state: String {
        shown.withLock { summary }
    }

    func chunks(chunks: [MirrorChunk]) {
        queue.async { self.take(chunks) }
    }

    func install(_ fresh: ghostty_surface_t, generation: Int, then done: @escaping @Sendable (Bool) -> Void) {
        queue.async {
            let accepted = generation == self.generation
            if accepted {
                self.surface = fresh
                self.waiting?.forEach { Self.apply($0, to: fresh) }
                self.waiting = nil
            }
            self.note()
            DispatchQueue.main.async { done(accepted) }
        }
    }

    func abandon(generation: Int) {
        queue.async {
            guard generation == self.generation else { return }
            self.surface = nil
            self.waiting = nil
            self.note()
        }
    }

    func close(then done: @escaping @Sendable () -> Void) {
        queue.async {
            self.surface = nil
            self.waiting = nil
            self.generation += 1
            self.note()
            DispatchQueue.main.async(execute: done)
        }
    }

    private func take(_ chunks: [MirrorChunk]) {
        for chunk in chunks {
            if case .snapshot(let data) = chunk {
                generation += 1
                waiting = []
                rebuild(data, generation)
            } else if waiting != nil {
                waiting?.append(chunk)
            } else if let surface {
                Self.apply(chunk, to: surface)
            }
        }
        note()
    }

    private func note() {
        let text = "generation \(generation) waiting \(waiting.map { String($0.count) } ?? "-") surface \(surface != nil)"
        shown.withLock { summary = text }
    }

    private static func apply(_ chunk: MirrorChunk, to surface: ghostty_surface_t) {
        switch chunk {
        case .output(let data):
            data.withUnsafeBytes { raw in
                ghostty_surface_mirror_output(surface, raw.bindMemory(to: UInt8.self).baseAddress, raw.count)
            }
        case .resize(let cols, let rows):
            ghostty_surface_mirror_resize(surface, cols, rows)
        case .snapshot:
            break
        }
    }
}

final class GhosttyHost: NSView {
    private unowned let model: Model
    let session: UInt64
    private(set) var surfaceView: GhosttySurfaceView?
    private(set) var feed: GhosttyFeed?
    private let scrollView = NSScrollView()
    private let documentView = NSView()
    private var scrollbar: (total: UInt64, offset: UInt64, length: UInt64)?
    private var liveScrolling = false
    private var sentRow: UInt64?
    private var observers: [NSObjectProtocol] = []
    var onFocus: () -> Void = {}
    var wanted = false {
        didSet { if wanted, !oldValue { take() } }
    }
    var dictating = false {
        didSet { if dictating != oldValue { restyle() } }
    }

    init(model: Model, session: UInt64) {
        self.model = model
        self.session = session
        super.init(frame: .zero)
        model.ghostties[session] = Weak(value: self)
        setAccessibilityElement(false)
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = false
        scrollView.autohidesScrollers = false
        scrollView.usesPredominantAxisScrolling = true
        scrollView.scrollerStyle = .overlay
        scrollView.drawsBackground = false
        scrollView.contentView.clipsToBounds = false
        scrollView.documentView = documentView
        addSubview(scrollView)
        let center = NotificationCenter.default
        scrollView.contentView.postsBoundsChangedNotifications = true
        observers = [
            center.addObserver(forName: NSView.boundsDidChangeNotification, object: scrollView.contentView, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.followClip() }
            },
            center.addObserver(forName: NSScrollView.willStartLiveScrollNotification, object: scrollView, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.liveScrolling = true }
            },
            center.addObserver(forName: NSScrollView.didEndLiveScrollNotification, object: scrollView, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.liveScrolling = false }
            },
            center.addObserver(forName: NSScrollView.didLiveScrollNotification, object: scrollView, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.draggedScroller() }
            },
            center.addObserver(forName: NSScroller.preferredScrollerStyleDidChangeNotification, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.scrollView.scrollerStyle = .overlay }
            },
        ]
    }

    deinit {
        observers.forEach(NotificationCenter.default.removeObserver)
    }

    override var safeAreaInsets: NSEdgeInsets { NSEdgeInsetsZero }

    override func layout() {
        super.layout()
        scrollView.frame = bounds
        documentView.frame.size.width = scrollView.bounds.width
        documentView.subviews.forEach { $0.frame.size = scrollView.bounds.size }
        placeDocument()
        followClip()
    }

    func restyle() {
        if let surface = surfaceView?.surface {
            GhosttyRuntime.shared.dictating(surface, dictating)
        }
        scrollView.appearance = NSAppearance(named: isDark(model.colors.bg) ? .darkAqua : .aqua)
    }

    var scrollerState: String {
        guard let scroller = scrollView.verticalScroller, let scrollbar else { return "none" }
        return "rows \(scrollbar.length)/\(scrollbar.total) at \(scrollbar.offset) " + String(format: "knob %.2f at %.2f document %.0f", scroller.knobProportion, scroller.doubleValue, documentView.frame.height)
    }

    func scrolled(total: UInt64, offset: UInt64, length: UInt64) {
        scrollbar = (total, offset, length)
        placeDocument()
    }

    private var cellHeight: CGFloat {
        guard let surface = surfaceView?.surface, let window else { return 0 }
        return CGFloat(ghostty_surface_size(surface).cell_height_px) / window.backingScaleFactor
    }

    private func placeDocument() {
        let content = scrollView.contentSize.height
        let cell = cellHeight
        guard cell > 0, let scrollbar else {
            documentView.frame.size.height = content
            return scrollView.reflectScrolledClipView(scrollView.contentView)
        }
        documentView.frame.size.height = CGFloat(scrollbar.total) * cell + content - CGFloat(scrollbar.length) * cell
        if !liveScrolling {
            let fromBottom = CGFloat(scrollbar.total - scrollbar.offset - scrollbar.length) * cell
            scrollView.contentView.scroll(to: CGPoint(x: 0, y: fromBottom))
            sentRow = scrollbar.offset
        }
        scrollView.reflectScrolledClipView(scrollView.contentView)
    }

    private func followClip() {
        documentView.subviews.forEach { $0.frame.origin = scrollView.contentView.documentVisibleRect.origin }
    }

    private func draggedScroller() {
        let cell = cellHeight
        guard cell > 0 else { return }
        let visible = scrollView.contentView.documentVisibleRect
        let row = UInt64(max(0, (documentView.frame.height - visible.origin.y - visible.height) / cell))
        guard row != sentRow else { return }
        sentRow = row
        surfaceView?.binding("scroll_to_row:\(row)")
    }

    func flashScroller() {
        if let scrollbar, scrollbar.total > scrollbar.length {
            scrollView.flashScrollers()
        }
    }

    required init?(coder: NSCoder) { nil }

    override var acceptsFirstResponder: Bool { true }

    override func becomeFirstResponder() -> Bool {
        if let surfaceView {
            DispatchQueue.main.async { [weak self] in self?.window?.makeFirstResponder(surfaceView) }
        }
        return true
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard window != nil, feed == nil else { return }
        model.prepareGhostty()
        let feed = GhosttyFeed { [weak self] snapshot, generation in
            DispatchQueue.main.async {
                MainActor.assumeIsolated { self?.rebuild(from: snapshot, generation: generation) }
            }
        }
        self.feed = feed
        model.core.setColors(host: local, session: session, colors: model.colors)
        model.core.mirror(host: local, session: session, sink: feed)
    }

    func leave() {
        if model.ghostties[session]?.value === self {
            model.ghostties[session] = nil
            model.core.unmirror(host: local, session: session)
        }
        let views = documentView.subviews.compactMap { $0 as? GhosttySurfaceView }
        let retire = { views.forEach { $0.close(); $0.removeFromSuperview() } }
        surfaceView = nil
        guard let feed else { return retire() }
        self.feed = nil
        feed.close { MainActor.assumeIsolated(retire) }
    }

    private func rebuild(from snapshot: Data, generation: Int) {
        guard let feed else { return }
        let fresh = GhosttySurfaceView(host: self, link: GhosttyLink(session: session, core: model.core))
        fresh.frame = NSRect(origin: scrollView.contentView.documentVisibleRect.origin, size: scrollView.bounds.size)
        documentView.addSubview(fresh, positioned: .below, relativeTo: surfaceView)
        guard let app = GhosttyRuntime.shared.app, let surface = fresh.create(app: app, snapshot: snapshot) else {
            let kept = FileManager.default.urls(for: .libraryDirectory, in: .userDomainMask)[0]
                .appending(path: "Logs/molf/ghostty-snapshot-\(session).bin")
            try? snapshot.write(to: kept)
            NSLog("molf: session \(session) could not be shown from its snapshot (kept in \(kept.path)); drawing it with molf's renderer")
            fresh.close()
            fresh.removeFromSuperview()
            feed.abandon(generation: generation)
            model.ghosttyFailed.insert(session)
            return
        }
        feed.install(surface, generation: generation) { [weak self] accepted in
            MainActor.assumeIsolated {
                guard accepted, let self, self.feed === feed else {
                    fresh.close()
                    fresh.removeFromSuperview()
                    return
                }
                let old = self.surfaceView
                let focus = old.map { self.window?.firstResponder === $0 } ?? self.wanted
                self.surfaceView = fresh
                old?.close()
                old?.removeFromSuperview()
                self.restyle()
                if focus {
                    self.window?.makeFirstResponder(fresh)
                }
            }
        }
    }

    private func take() {
        guard let window else { return }
        let target: NSResponder = surfaceView ?? self
        if window.firstResponder !== target {
            window.makeFirstResponder(target)
        }
    }

    func focused() {
        onFocus()
    }

    func focusAgain() {
        take()
    }

    func paste() {
        guard let text = pastedText() else { return pasteImage() }
        let lines = text.split(whereSeparator: \.isNewline).count
        guard model.look.confirmPaste, lines > 1, let window else {
            return surfaceView?.type(text) ?? ()
        }
        let alert = NSAlert()
        alert.messageText = String(localized: .pasteTitle)
        alert.informativeText = String(localized: .pasteBody(lines: lines))
        alert.addButton(withTitle: String(localized: .pasteConfirm))
        alert.addButton(withTitle: String(localized: .cancel))
        alert.beginSheetModal(for: window) { [weak self] answer in
            guard answer == .alertFirstButtonReturn else { return }
            MainActor.assumeIsolated { self?.surfaceView?.type(text) }
        }
    }

    private func pasteImage() {
        let pasteboard = NSPasteboard.general
        guard let data = pasteboard.data(forType: .png)
            ?? pasteboard.data(forType: .tiff).flatMap({ NSBitmapImageRep(data: $0)?.representation(using: .png, properties: [:]) })
        else { return }
        let (core, session) = (model.core, session)
        Task.detached { _ = core.attachImage(host: local, session: session, data: data, format: "png") }
    }

    func search(_ query: String, backward: Bool) {
        guard let surfaceView else { return }
        surfaceView.binding("search:\(query)")
        surfaceView.binding("navigate_search:\(backward ? "previous" : "next")")
    }

    func endSearch() {
        surfaceView?.binding("end_search")
    }

    func searched(total: Int) {
        guard model.finding == session else { return }
        model.found = model.query.isEmpty ? nil : total > 0
        model.finds = total > 0 ? Finds(selected: model.finds?.selected, total: total) : nil
    }

    func searched(selected: Int) {
        guard model.finding == session, let finds = model.finds else { return }
        model.finds = Finds(selected: selected >= 0 ? selected : nil, total: finds.total)
    }

    func ring() {
        surfaceView?.rang()
        guard model.look.visualBell else { return }
        wantsLayer = true
        let veil = CALayer()
        veil.frame = bounds
        veil.backgroundColor = NSColor(rgb: model.colors.fg).withAlphaComponent(0.12).cgColor
        veil.zPosition = 10
        layer?.addSublayer(veil)
        CATransaction.begin()
        CATransaction.setCompletionBlock { veil.removeFromSuperlayer() }
        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = 1
        fade.toValue = 0
        fade.duration = 0.3
        veil.opacity = 0
        veil.add(fade, forKey: "fade")
        CATransaction.commit()
    }
}

struct Finds: Equatable {
    var selected: Int?
    var total: Int
}

final class GhosttySurfaceView: NSView, NSTextInputClient, NSMenuItemValidation {
    let link: GhosttyLink
    weak var host: GhosttyHost?
    private(set) var surface: ghostty_surface_t?
    private var marked = NSMutableAttributedString()
    private var accumulated: [String]?
    private var observers: [NSObjectProtocol] = []
    var pointer: NSCursor = .iBeam {
        didSet {
            window?.invalidateCursorRects(for: self)
            pointer.set()
        }
    }

    init(host: GhosttyHost, link: GhosttyLink) {
        self.host = host
        self.link = link
        super.init(frame: NSRect(x: 0, y: 0, width: 800, height: 600))
        registerForDraggedTypes([.fileURL, .URL, .string])
        setAccessibilityElement(true)
        setAccessibilityRole(.textArea)
        setAccessibilityIdentifier("terminal")
    }

    required init?(coder: NSCoder) { nil }

    deinit {
        if let surface {
            ghostty_surface_free(surface)
        }
    }

    func create(app: ghostty_app_t, snapshot: Data) -> ghostty_surface_t? {
        var config = ghostty_surface_config_new()
        config.platform_tag = GHOSTTY_PLATFORM_MACOS
        config.platform = ghostty_platform_u(macos: ghostty_platform_macos_s(nsview: Unmanaged.passUnretained(self).toOpaque()))
        config.userdata = Unmanaged.passUnretained(link).toOpaque()
        config.scale_factor = Double(window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2)
        config.mirror = true
        surface = snapshot.withUnsafeBytes { raw in
            config.mirror_snapshot = raw.bindMemory(to: UInt8.self).baseAddress
            config.mirror_snapshot_len = raw.count
            return ghostty_surface_new(app, &config)
        }
        guard let surface else { return nil }
        link.view = self
        resized()
        place()
        return surface
    }

    func close() {
        observers.forEach(NotificationCenter.default.removeObserver)
        observers = []
        link.view = nil
        if let surface {
            ghostty_surface_free(surface)
        }
        surface = nil
    }

    override var acceptsFirstResponder: Bool { true }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        observers.forEach(NotificationCenter.default.removeObserver)
        observers = []
        guard let window else { return }
        let center = NotificationCenter.default
        let refocus: (Notification) -> Void = { [weak self] _ in MainActor.assumeIsolated { self?.refocus() } }
        observers = [
            center.addObserver(forName: NSWindow.didBecomeKeyNotification, object: window, queue: .main, using: refocus),
            center.addObserver(forName: NSWindow.didResignKeyNotification, object: window, queue: .main, using: refocus),
            center.addObserver(forName: NSWindow.didChangeOcclusionStateNotification, object: window, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.place() }
            },
            center.addObserver(forName: NSWindow.didChangeScreenNotification, object: window, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.place() }
            },
        ]
        place()
        resized()
    }

    private func place() {
        guard let surface, let window else { return }
        ghostty_surface_set_occlusion(surface, window.occlusionState.contains(.visible))
        if let screen = window.screen?.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber {
            ghostty_surface_set_display_id(surface, screen.uint32Value)
        }
    }

    private func refocus() {
        guard let surface else { return }
        ghostty_surface_set_focus(surface, window?.isKeyWindow == true && window?.firstResponder === self)
    }

    override func becomeFirstResponder() -> Bool {
        let became = super.becomeFirstResponder()
        if became {
            refocus()
            host?.focused()
        }
        return became
    }

    override func resignFirstResponder() -> Bool {
        let resigned = super.resignFirstResponder()
        if resigned, let surface {
            ghostty_surface_set_focus(surface, false)
        }
        return resigned
    }

    override func setFrameSize(_ size: NSSize) {
        super.setFrameSize(size)
        resized()
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        if let window {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            layer?.contentsScale = window.backingScaleFactor
            CATransaction.commit()
        }
        resized()
    }

    private func resized() {
        guard let surface, bounds.width > 0, bounds.height > 0 else { return }
        let backing = convertToBacking(bounds).size
        ghostty_surface_set_content_scale(surface, backing.width / bounds.width, backing.height / bounds.height)
        ghostty_surface_set_size(surface, UInt32(backing.width), UInt32(backing.height))
    }

    override func resetCursorRects() {
        addCursorRect(bounds, cursor: pointer)
    }

    override func updateTrackingAreas() {
        trackingAreas.forEach(removeTrackingArea)
        addTrackingArea(NSTrackingArea(
            rect: frame,
            options: [.mouseEnteredAndExited, .mouseMoved, .inVisibleRect, .activeAlways],
            owner: self,
            userInfo: nil
        ))
        super.updateTrackingAreas()
    }

    override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
        dropped(sender.draggingPasteboard) == nil ? [] : .copy
    }

    override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        guard let text = dropped(sender.draggingPasteboard) else { return false }
        type(text)
        window?.makeFirstResponder(self)
        return true
    }

    func dropped(_ pasteboard: NSPasteboard) -> String? {
        let files = pasteboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
        if !files.isEmpty {
            return files.map { shellEscaped($0.path) }.joined(separator: " ")
        }
        if let url = (pasteboard.readObjects(forClasses: [NSURL.self]) as? [URL])?.first {
            return url.absoluteString
        }
        return pasteboard.string(forType: .string).flatMap { $0.isEmpty ? nil : $0 }
    }

    override func accessibilityValue() -> Any? {
        visibleText
    }

    override func accessibilitySelectedText() -> String? {
        guard let surface else { return nil }
        var text = ghostty_text_s()
        guard ghostty_surface_read_selection(surface, &text) else { return nil }
        defer { ghostty_surface_free_text(surface, &text) }
        return String(cString: text.text)
    }

    override func accessibilityNumberOfCharacters() -> Int {
        visibleText.count
    }

    private(set) var rings = 0

    var visibleText: String {
        guard let surface else { return "" }
        var text = ghostty_text_s()
        let corner = { (coord: ghostty_point_coord_e) in ghostty_point_s(tag: GHOSTTY_POINT_VIEWPORT, coord: coord, x: 0, y: 0) }
        let selection = ghostty_selection_s(top_left: corner(GHOSTTY_POINT_COORD_TOP_LEFT), bottom_right: corner(GHOSTTY_POINT_COORD_BOTTOM_RIGHT), rectangle: false)
        guard ghostty_surface_read_text(surface, selection, &text) else { return "" }
        defer { ghostty_surface_free_text(surface, &text) }
        return String(cString: text.text)
    }

    var grid: (cols: UInt16, rows: UInt16)? {
        surface.map { ghostty_surface_size($0) }.map { ($0.columns, $0.rows) }
    }

    func rang() {
        rings += 1
    }

    func binding(_ action: String) {
        guard let surface else { return }
        _ = ghostty_surface_binding_action(surface, action, UInt(action.utf8.count))
    }

    func type(_ text: String) {
        guard let surface else { return }
        ghostty_surface_text(surface, text, UInt(text.utf8.count))
    }

    @objc func copy(_ sender: Any?) {
        binding("copy_to_clipboard")
    }

    @objc func paste(_ sender: Any?) {
        host?.paste()
    }

    @objc override func selectAll(_ sender: Any?) {
        binding("select_all")
    }

    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        switch item.action {
        case #selector(copy(_:)): surface.map(ghostty_surface_has_selection) ?? false
        case #selector(paste(_:)): NSPasteboard.general.availableType(from: [.fileURL, .string, .png, .tiff]) != nil
        default: true
        }
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        let menu = NSMenu()
        menu.addItem(withTitle: String(localized: .copy), action: #selector(copy(_:)), keyEquivalent: "")
        menu.addItem(withTitle: String(localized: .paste), action: #selector(paste(_:)), keyEquivalent: "")
        return menu
    }

    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        button(GHOSTTY_MOUSE_PRESS, GHOSTTY_MOUSE_LEFT, event)
    }

    override func mouseUp(with event: NSEvent) {
        button(GHOSTTY_MOUSE_RELEASE, GHOSTTY_MOUSE_LEFT, event)
        if let surface {
            ghostty_surface_mouse_pressure(surface, 0, 0)
        }
    }

    override func rightMouseDown(with event: NSEvent) {
        if !button(GHOSTTY_MOUSE_PRESS, GHOSTTY_MOUSE_RIGHT, event) {
            super.rightMouseDown(with: event)
        }
    }

    override func rightMouseUp(with event: NSEvent) {
        if !button(GHOSTTY_MOUSE_RELEASE, GHOSTTY_MOUSE_RIGHT, event) {
            super.rightMouseUp(with: event)
        }
    }

    override func otherMouseDown(with event: NSEvent) {
        button(GHOSTTY_MOUSE_PRESS, otherButton(event), event)
    }

    override func otherMouseUp(with event: NSEvent) {
        button(GHOSTTY_MOUSE_RELEASE, otherButton(event), event)
    }

    private func otherButton(_ event: NSEvent) -> ghostty_input_mouse_button_e {
        switch event.buttonNumber {
        case 2: GHOSTTY_MOUSE_MIDDLE
        case 3: GHOSTTY_MOUSE_FOUR
        case 4: GHOSTTY_MOUSE_FIVE
        default: GHOSTTY_MOUSE_MIDDLE
        }
    }

    @discardableResult
    private func button(_ state: ghostty_input_mouse_state_e, _ button: ghostty_input_mouse_button_e, _ event: NSEvent) -> Bool {
        guard let surface else { return false }
        position(event)
        return ghostty_surface_mouse_button(surface, state, button, ghosttyMods(event.modifierFlags))
    }

    override func mouseEntered(with event: NSEvent) {
        super.mouseEntered(with: event)
        position(event)
    }

    override func mouseExited(with event: NSEvent) {
        guard let surface, NSEvent.pressedMouseButtons == 0 else { return }
        ghostty_surface_mouse_pos(surface, -1, -1, ghosttyMods(event.modifierFlags))
    }

    override func mouseMoved(with event: NSEvent) {
        position(event)
    }

    override func mouseDragged(with event: NSEvent) {
        position(event)
    }

    override func rightMouseDragged(with event: NSEvent) {
        position(event)
    }

    override func otherMouseDragged(with event: NSEvent) {
        position(event)
    }

    private func position(_ event: NSEvent) {
        guard let surface else { return }
        let point = convert(event.locationInWindow, from: nil)
        ghostty_surface_mouse_pos(surface, point.x, frame.height - point.y, ghosttyMods(event.modifierFlags))
    }

    override func scrollWheel(with event: NSEvent) {
        guard let surface else { return }
        let precise = event.hasPreciseScrollingDeltas
        let factor: CGFloat = precise ? 2 : 1
        let momentum: Int32 = switch event.momentumPhase {
        case .began: 1
        case .stationary: 2
        case .changed: 3
        case .ended: 4
        case .cancelled: 5
        case .mayBegin: 6
        default: 0
        }
        let mods = (precise ? 1 : 0) | (momentum << 1)
        ghostty_surface_mouse_scroll(surface, event.scrollingDeltaX * factor, event.scrollingDeltaY * factor, mods)
        host?.flashScroller()
    }

    override func pressureChange(with event: NSEvent) {
        guard let surface else { return }
        ghostty_surface_mouse_pressure(surface, UInt32(event.stage), Double(event.pressure))
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard event.type == .keyDown, window?.firstResponder === self, event.modifierFlags.contains(.control) else { return false }
        let equivalent: String
        switch event.charactersIgnoringModifiers {
        case "\r":
            equivalent = "\r"
        case "/" where event.modifierFlags.isDisjoint(with: [.shift, .command, .option]):
            equivalent = "_"
        default:
            return false
        }
        guard let rewritten = NSEvent.keyEvent(
            with: .keyDown, location: event.locationInWindow, modifierFlags: event.modifierFlags,
            timestamp: event.timestamp, windowNumber: event.windowNumber, context: nil,
            characters: equivalent, charactersIgnoringModifiers: equivalent,
            isARepeat: event.isARepeat, keyCode: event.keyCode
        ) else { return false }
        keyDown(with: rewritten)
        return true
    }

    override func keyDown(with event: NSEvent) {
        guard let surface else { return interpretKeyEvents([event]) }
        let wanted = eventModifierFlags(ghostty_surface_key_translation_mods(surface, ghosttyMods(event.modifierFlags)))
        var translated = event.modifierFlags
        for flag in [NSEvent.ModifierFlags.shift, .control, .option, .command] {
            if wanted.contains(flag) {
                translated.insert(flag)
            } else {
                translated.remove(flag)
            }
        }
        let translation = translated == event.modifierFlags ? event : NSEvent.keyEvent(
            with: event.type, location: event.locationInWindow, modifierFlags: translated,
            timestamp: event.timestamp, windowNumber: event.windowNumber, context: nil,
            characters: event.characters(byApplyingModifiers: translated) ?? "",
            charactersIgnoringModifiers: event.charactersIgnoringModifiers ?? "",
            isARepeat: event.isARepeat, keyCode: event.keyCode
        ) ?? event
        let action = event.isARepeat ? GHOSTTY_ACTION_REPEAT : GHOSTTY_ACTION_PRESS
        accumulated = []
        defer { accumulated = nil }
        let markedBefore = marked.length > 0
        let layoutBefore = markedBefore ? nil : keyboardLayout()
        interpretKeyEvents([translation])
        if !markedBefore, layoutBefore != keyboardLayout() {
            return
        }
        syncPreedit(clearing: markedBefore)
        let composing = marked.length > 0 || markedBefore
        if markedBefore, let texts = accumulated, !texts.isEmpty {
            for text in texts where !controlWhileComposing(text, composing: composing) {
                commit(action, text)
            }
            if replaysAfterCommit(translation) {
                key(action, event, translation: translation)
            }
            return
        }
        if let texts = accumulated, !texts.isEmpty {
            for text in texts where !controlWhileComposing(text, composing: composing) {
                key(action, event, translation: translation, text: text)
            }
        } else if !controlWhileComposing(event.characters, composing: composing) {
            key(action, event, translation: translation, text: ghosttyCharacters(translation), composing: composing)
        }
    }

    override func keyUp(with event: NSEvent) {
        key(GHOSTTY_ACTION_RELEASE, event)
    }

    override func flagsChanged(with event: NSEvent) {
        let modifier: UInt32
        switch event.keyCode {
        case 0x39: modifier = GHOSTTY_MODS_CAPS.rawValue
        case 0x38, 0x3C: modifier = GHOSTTY_MODS_SHIFT.rawValue
        case 0x3B, 0x3E: modifier = GHOSTTY_MODS_CTRL.rawValue
        case 0x3A, 0x3D: modifier = GHOSTTY_MODS_ALT.rawValue
        case 0x37, 0x36: modifier = GHOSTTY_MODS_SUPER.rawValue
        default: return
        }
        guard !hasMarkedText() else { return }
        let mods = ghosttyMods(event.modifierFlags)
        var action = GHOSTTY_ACTION_RELEASE
        if mods.rawValue & modifier != 0 {
            let raw = event.modifierFlags.rawValue
            let side = switch event.keyCode {
            case 0x3C: raw & UInt(NX_DEVICERSHIFTKEYMASK) != 0
            case 0x3E: raw & UInt(NX_DEVICERCTLKEYMASK) != 0
            case 0x3D: raw & UInt(NX_DEVICERALTKEYMASK) != 0
            case 0x36: raw & UInt(NX_DEVICERCMDKEYMASK) != 0
            default: true
            }
            if side {
                action = GHOSTTY_ACTION_PRESS
            }
        }
        key(action, event)
    }

    private func key(
        _ action: ghostty_input_action_e,
        _ event: NSEvent,
        translation: NSEvent? = nil,
        text: String? = nil,
        composing: Bool = false
    ) {
        guard let surface else { return }
        var input = ghostty_input_key_s()
        input.action = action
        input.keycode = UInt32(event.keyCode)
        input.mods = ghosttyMods(event.modifierFlags)
        input.consumed_mods = ghosttyMods((translation?.modifierFlags ?? event.modifierFlags).subtracting([.control, .command]))
        input.composing = composing
        if event.type == .keyDown || event.type == .keyUp,
           let scalar = event.characters(byApplyingModifiers: [])?.unicodeScalars.first {
            input.unshifted_codepoint = scalar.value
        }
        guard let text, !text.isEmpty, text.unicodeScalars.first.map({ $0.value >= 0x20 && $0.value != 0x7F }) ?? false else {
            _ = ghostty_surface_key(surface, input)
            return
        }
        text.withCString { pointer in
            input.text = pointer
            _ = ghostty_surface_key(surface, input)
        }
    }

    func commit(_ action: ghostty_input_action_e, _ text: String) {
        guard let surface else { return }
        var input = ghostty_input_key_s()
        input.action = action
        input.mods = GHOSTTY_MODS_NONE
        input.consumed_mods = GHOSTTY_MODS_NONE
        text.withCString { pointer in
            input.text = pointer
            _ = ghostty_surface_key(surface, input)
        }
    }

    private func replaysAfterCommit(_ event: NSEvent) -> Bool {
        switch event.keyCode {
        case 125, 124, 126: true
        case 123: !event.modifierFlags.isDisjoint(with: [.shift, .control, .option, .command])
        default: false
        }
    }

    private func controlWhileComposing(_ text: String?, composing: Bool) -> Bool {
        guard composing, let scalars = text?.unicodeScalars, scalars.count == 1, let scalar = scalars.first else { return false }
        return scalar.value < 0x20
    }

    private func ghosttyCharacters(_ event: NSEvent) -> String? {
        guard let characters = event.characters else { return nil }
        if characters.count == 1, let scalar = characters.unicodeScalars.first {
            if scalar.value < 0x20 {
                return event.characters(byApplyingModifiers: event.modifierFlags.subtracting(.control))
            }
            if (0xF700...0xF8FF).contains(scalar.value) {
                return nil
            }
        }
        return characters
    }

    private func syncPreedit(clearing: Bool = true) {
        guard let surface else { return }
        if marked.length > 0 {
            let text = marked.string
            text.withCString { pointer in
                ghostty_surface_preedit(surface, pointer, UInt(text.utf8.count))
            }
        } else if clearing {
            ghostty_surface_preedit(surface, nil, 0)
        }
    }

    override func doCommand(by selector: Selector) {}

    func insertText(_ string: Any, replacementRange: NSRange) {
        guard NSApp.currentEvent != nil else { return }
        let text = (string as? NSAttributedString)?.string ?? string as? String ?? ""
        unmarkText()
        if accumulated != nil {
            accumulated?.append(text)
            return
        }
        if !text.isEmpty {
            commit(GHOSTTY_ACTION_PRESS, text)
        }
    }

    func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
        marked = NSMutableAttributedString(attributedString: (string as? NSAttributedString) ?? NSAttributedString(string: string as? String ?? ""))
        if accumulated == nil {
            syncPreedit()
        }
    }

    func unmarkText() {
        if marked.length > 0 {
            marked.mutableString.setString("")
            syncPreedit()
        }
    }

    func hasMarkedText() -> Bool { marked.length > 0 }
    func markedRange() -> NSRange { marked.length > 0 ? NSRange(location: 0, length: marked.length) : NSRange(location: NSNotFound, length: 0) }
    func selectedRange() -> NSRange { NSRange(location: NSNotFound, length: 0) }
    func validAttributesForMarkedText() -> [NSAttributedString.Key] { [] }
    func attributedSubstring(forProposedRange range: NSRange, actualRange: NSRangePointer?) -> NSAttributedString? { nil }
    func characterIndex(for point: NSPoint) -> Int { 0 }

    func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect {
        guard let surface else { return .zero }
        var (x, y, width, height) = (0.0, 0.0, 0.0, 0.0)
        ghostty_surface_ime_point(surface, &x, &y, &width, &height)
        if range.length == 0 {
            width = 0
        }
        let inView = NSRect(x: x, y: frame.height - y, width: width, height: height)
        return window?.convertToScreen(convert(inView, to: nil)) ?? .zero
    }
}

private func keyboardLayout() -> String? {
    guard let source = TISCopyCurrentKeyboardInputSource()?.takeRetainedValue(),
          let id = TISGetInputSourceProperty(source, kTISPropertyInputSourceID)
    else { return nil }
    return unsafeBitCast(id, to: CFString.self) as String
}

private func ghosttyMods(_ flags: NSEvent.ModifierFlags) -> ghostty_input_mods_e {
    var mods = GHOSTTY_MODS_NONE.rawValue
    if flags.contains(.shift) { mods |= GHOSTTY_MODS_SHIFT.rawValue }
    if flags.contains(.control) { mods |= GHOSTTY_MODS_CTRL.rawValue }
    if flags.contains(.option) { mods |= GHOSTTY_MODS_ALT.rawValue }
    if flags.contains(.command) { mods |= GHOSTTY_MODS_SUPER.rawValue }
    if flags.contains(.capsLock) { mods |= GHOSTTY_MODS_CAPS.rawValue }
    let raw = flags.rawValue
    if raw & UInt(NX_DEVICERSHIFTKEYMASK) != 0 { mods |= GHOSTTY_MODS_SHIFT_RIGHT.rawValue }
    if raw & UInt(NX_DEVICERCTLKEYMASK) != 0 { mods |= GHOSTTY_MODS_CTRL_RIGHT.rawValue }
    if raw & UInt(NX_DEVICERALTKEYMASK) != 0 { mods |= GHOSTTY_MODS_ALT_RIGHT.rawValue }
    if raw & UInt(NX_DEVICERCMDKEYMASK) != 0 { mods |= GHOSTTY_MODS_SUPER_RIGHT.rawValue }
    return ghostty_input_mods_e(mods)
}

private func eventModifierFlags(_ mods: ghostty_input_mods_e) -> NSEvent.ModifierFlags {
    var flags: NSEvent.ModifierFlags = []
    if mods.rawValue & GHOSTTY_MODS_SHIFT.rawValue != 0 { flags.insert(.shift) }
    if mods.rawValue & GHOSTTY_MODS_CTRL.rawValue != 0 { flags.insert(.control) }
    if mods.rawValue & GHOSTTY_MODS_ALT.rawValue != 0 { flags.insert(.option) }
    if mods.rawValue & GHOSTTY_MODS_SUPER.rawValue != 0 { flags.insert(.command) }
    return flags
}
