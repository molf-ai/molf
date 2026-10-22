import AppKit
import AVFoundation
import Foundation
import Observation
import ServiceManagement
import SwiftUI
import Synchronization

let local = "local"

struct Tab: Codable, Hashable {
    var tree: Pane
    var focus: UInt64
    var since = Date.now
    var place: Int?
}

final class Bridge: Listener, @unchecked Sendable {
    weak var model: Model?
    private let pending = Mutex<Set<UInt64>>([])

    private func hop(_ run: @escaping @MainActor (Model) -> Void) {
        DispatchQueue.main.async { [weak self] in
            MainActor.assumeIsolated {
                if let model = self?.model {
                    run(model)
                }
            }
        }
    }

    func hostsChanged() { hop { $0.hostsChanged() } }
    func sessionsChanged(host: String) { hop { $0.sessionsChanged() } }
    func screenChanged(host: String, session: UInt64) {
        guard pending.withLock({ $0.insert(session).inserted }) else { return }
        hop { model in
            self.pending.withLock { _ = $0.remove(session) }
            model.terminals[session]?.value?.refresh()
        }
    }
    func settingsChanged(host: String) {
        hop {
            $0.voice = $0.core.voiceEnabled(host: local)
            $0.problems = $0.core.problems(host: local)
        }
    }
    func notice(host: String, code: String) { hop { $0.notice = Notice(code: code) } }
    func attention(host: String, session: UInt64, name: String, state: AgentDot) {
        hop { $0.attention(session, name: name, state: state) }
    }
    func attentionGone(host: String, session: UInt64) { hop { $0.notifier?.retract(session) } }
    func dictationDone(host: String, session: UInt64, text: String, delivered: Bool, notice: String) {
        hop { $0.dictationDone(text: text, delivered: delivered, notice: notice) }
    }
}

final class MemoryStore: Storage, @unchecked Sendable {
    private var bytes: Data?
    func load() -> Data? { bytes }
    func save(bytes: Data) { self.bytes = bytes }
}

struct Weak<T: AnyObject> {
    weak var value: T?
}

struct Recording: Equatable {
    let session: UInt64
    var levels = [Float](repeating: 0, count: 24)
    var seconds: Float = 0
    var transcribing = false
}

struct Closing: Identifiable {
    let session: UInt64
    let program: String
    var id: UInt64 { session }
}

struct Leaving: Equatable {
    let tabs: [UUID]
    let programs: [String]
}

func rightOf(_ tab: UUID, in order: [UUID]) -> [UUID] {
    Array(order.drop { $0 != tab }.dropFirst())
}

@Observable @MainActor
final class Model {
    @ObservationIgnored let core: any CoreProtocol
    @ObservationIgnored var terminals: [UInt64: Weak<TerminalView>] = [:]
    @ObservationIgnored var ghostties: [UInt64: Weak<GhosttyHost>] = [:]
    @ObservationIgnored private var activity: [NSObjectProtocol] = []
    @ObservationIgnored private let store: URL?
    @ObservationIgnored var joins: [UUID: Weak<NSWindow>] = [:]
    @ObservationIgnored private var windows: [UUID: Weak<NSWindow>] = [:]
    @ObservationIgnored private var claimed: Set<UUID> = []
    @ObservationIgnored private var apart: [NSWindow] = []
    @ObservationIgnored private var groups: [ObjectIdentifier: NSKeyValueObservation] = [:]
    @ObservationIgnored private var spawningTab = false
    @ObservationIgnored private var spawning = 0
    @ObservationIgnored private var quitting = false
    @ObservationIgnored var dictating: UInt64? { recording?.session }
    @ObservationIgnored private var stopRecording: (() -> Void)?
    @ObservationIgnored var notifier: Notifier?
    @ObservationIgnored var relaunch: Relaunch?
    @ObservationIgnored var opener: ((UUID) -> Void)?
    @ObservationIgnored var settingsOpener: (() -> Void)?
    @ObservationIgnored private var watcher: DispatchSourceFileSystemObject?
    @ObservationIgnored private var appearance: NSKeyValueObservation?
    @ObservationIgnored private var settings: URL?

    var state: HostState = .offline
    var sessions: [SessionRow] = []
    var titles: [UInt64: String] = [:]
    var tabs: [UUID: Tab] = [:] {
        didSet { save() }
    }
    var voice = false
    var notice: Notice?
    var renaming: UInt64?
    var stopping: UInt64?
    var closing: Closing?
    var leaving: Leaving?
    var asking: UUID?
    @ObservationIgnored private var guards: [ObjectIdentifier: CloseGuard] = [:]
    @ObservationIgnored private var tabBar: TabBar?
    var current: UUID?
    var finding: UInt64?
    var mirrorable = true
    var ghosttyFailed: Set<UInt64> = []
    var finds: Finds?
    var palette: PaletteMode?
    var pairing = false
    var welcome: OnboardingStep?
    var recording: Recording?
    var problems: [DaemonIssue] = []
    var query = ""
    var found: Bool?
    var look = Look()
    var colors = Look().colors(NSAppearance(named: .darkAqua)!)

    init(core: any CoreProtocol, store: URL? = nil) {
        self.core = core
        self.store = store
        if let store, let data = try? Data(contentsOf: store), let saved = try? JSONDecoder().decode([UUID: Tab].self, from: data) {
            tabs = saved
        }
    }

    static func live() -> Model {
        let bridge = Bridge()
        let core = Core(storage: MemoryStore(), listener: bridge, deviceName: Host.current().localizedName ?? "Mac")
        core.initLogging()
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appending(path: "molf")
        try? FileManager.default.createDirectory(at: support, withIntermediateDirectories: true)
        let rig = ProcessInfo.processInfo.environment["MOLF_RIG"].map { URL(fileURLWithPath: $0) }
        let model = Model(core: core, store: (rig ?? support).appending(path: "tabs.json"))
        bridge.model = model
        guard ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] == nil else { return model }
        let daemon = Bundle.main.executableURL?.deletingLastPathComponent().appending(path: "molf-daemon").path
        let dirsArgs = Array(CommandLine.arguments.dropFirst())
        core.connectLocal(
            dirsArgs: dirsArgs,
            daemon: daemon.flatMap { FileManager.default.isExecutableFile(atPath: $0) ? $0 : nil },
            launchd: supervise(installed: Bundle.main.bundlePath.hasPrefix("/Applications/") && dirsArgs.isEmpty)
        )
        model.welcome = rig == nil && !UserDefaults.standard.bool(forKey: Model.welcomedKey) ? .welcome : nil
        model.follow(settings: support.appending(path: "settings.json"))
        model.notifier = Notifier(model: model)
        model.relaunch = Relaunch(model: model)
        model.tabBar = TabBar(model: model)
        #if DEBUG
        Rig.running = Rig(model: model)
        #endif
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil, queue: .main) { _ in
            MainActor.assumeIsolated { model.quitting = true }
        }
        return model
    }

    static let welcomedKey = "welcomed"

    func welcomed() {
        welcome = nil
        UserDefaults.standard.set(true, forKey: Model.welcomedKey)
    }

    func follow(settings url: URL) {
        settings = url
        restyle()
        let descriptor = Darwin.open(url.deletingLastPathComponent().path, O_EVTONLY)
        if descriptor >= 0 {
            let source = DispatchSource.makeFileSystemObjectSource(fileDescriptor: descriptor, eventMask: .write, queue: .main)
            source.setEventHandler { [weak self] in MainActor.assumeIsolated { self?.restyle() } }
            source.setCancelHandler { Darwin.close(descriptor) }
            source.resume()
            watcher = source
        }
        appearance = NSApp.observe(\.effectiveAppearance) { [weak self] _, _ in
            DispatchQueue.main.async { self?.restyle() }
        }
    }

    func restyle() {
        let now = settings == nil ? Look() : Look(values: core.settings(file: .window), custom: core.customTheme)
        let painted = now.colors(NSApp.effectiveAppearance)
        if now != look {
            look = now
            terminals.values.forEach { $0.value?.restyle() }
        }
        if painted != colors {
            colors = painted
            for session in Set(terminals.keys).union(ghostties.keys) {
                core.setColors(host: local, session: session, colors: painted)
            }
            windows.values.compactMap(\.value).forEach(paint)
        }
        if GhosttyRuntime.shared.app != nil {
            prepareGhostty()
            ghostties.values.forEach { $0.value?.restyle() }
        }
    }

    func prepareGhostty() {
        GhosttyRuntime.shared.configure(look: look, colors: colors, optionAsAlt: optionAsAlt())
        guard activity.isEmpty else { return }
        let center = NotificationCenter.default
        activity = [
            center.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main) { _ in
                MainActor.assumeIsolated { GhosttyRuntime.shared.focus(true) }
            },
            center.addObserver(forName: NSApplication.didResignActiveNotification, object: nil, queue: .main) { _ in
                MainActor.assumeIsolated { GhosttyRuntime.shared.focus(false) }
            },
        ]
    }

    private func optionAsAlt() -> String {
        guard settings != nil,
              let root = (try? JSONSerialization.jsonObject(with: Data(core.settings(file: .daemon).utf8))) as? [String: Any],
              let value = (root["terminal"] as? [String: Any])?["option_as_alt"]
        else { return "false" }
        return (value as? String) ?? ((value as? Bool) == true ? "true" : "false")
    }

    func paint(_ window: NSWindow) {
        window.titlebarAppearsTransparent = true
        window.backgroundColor = NSColor(rgb: colors.bg)
        window.appearance = NSAppearance(named: isDark(colors.bg) ? .darkAqua : .aqua)
    }

    var needing: [SessionRow] { sessions.filter { needsYou($0.agent) } }

    func title(of session: UInt64) -> String? {
        let said = titles[session]?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return said.isEmpty ? row(session)?.name : said
    }

    func urgency(of tab: UUID) -> Signal {
        tabs[tab]?.tree.sessions.map { signal(row($0)?.agent) }.max() ?? .quiet
    }
    var working: [SessionRow] { sessions.filter { $0.agent?.state == .working } }

    func looking(at session: UInt64) -> Bool {
        guard NSApp.isActive, let current, let window = windows[current]?.value, window.isKeyWindow else { return false }
        return tabs[current]?.focus == session
    }

    func attention(_ session: UInt64, name: String, state: AgentDot) {
        let agent = row(session)?.agent?.name.lowercased() ?? ""
        let admitted = switch look.perAgent[agent] ?? look.notify {
        case "never": false
        case "waiting": state == .waiting
        default: state == .waiting || state == .done
        }
        guard admitted else { return }
        let said = row(session).map { status(of: $0) } ?? (state == .waiting ? .waiting : .finished(since: nil))
        notifier?.show(session, name: name, body: String(localized: headline(said)), waiting: state == .waiting)
    }

    var focused: UInt64? { current.flatMap { tabs[$0]?.focus } }

    func newTab(separate: Bool) {
        let near = focused
        let host = separate ? nil : current.flatMap(window)
        Task {
            guard let session = await spawn(near: near) else { return }
            let tab = open(session, joining: host)
            if separate { standApart() }
            opener?(tab)
        }
    }

    private func standApart() {
        apart = NSApp.windows.filter { $0.tabbingMode == .automatic }
        apart.forEach { $0.tabbingMode = .disallowed }
    }

    func selectTab(_ number: Int) {
        guard let tabs = current.flatMap(window)?.tabGroup?.windows, tabs.indices.contains(number - 1) else { return }
        tabs[number - 1].makeKeyAndOrderFront(nil)
    }

    func numberTabs() {
        let shown = windows.values.compactMap(\.value)
        let live = Dictionary(shown.compactMap(\.tabGroup).map { (ObjectIdentifier($0), $0) }, uniquingKeysWith: { first, _ in first })
        groups = live.mapValues { group in
            groups[ObjectIdentifier(group)] ?? group.observe(\.windows) { [weak self] _, _ in
                DispatchQueue.main.async { MainActor.assumeIsolated { self?.numberTabs() } }
            }
        }
        let opened = { (run: [UUID]) in run.first.flatMap { self.tabs[$0]?.since } ?? .distantFuture }
        let runs = live.values.map { $0.windows.compactMap(id(of:)) }.sorted { opened($0) < opened($1) }
        let places = Dictionary(uniqueKeysWithValues: runs.joined().enumerated().map { ($1, $0) })
        if places.contains(where: { tabs[$0.key]?.place != $0.value }) {
            var next = tabs
            places.forEach { next[$0.key]?.place = $0.value }
            tabs = next
        }
        for window in shown {
            let index = window.tabGroup?.windows.firstIndex(of: window) ?? 9
            let badge = TabBadge(model: self, tab: id(of: window), number: index < 9 ? index + 1 : nil)
            if let shown = window.tab.accessoryView as? NSHostingView<TabBadge> {
                shown.rootView = badge
            } else {
                let host = NSHostingView(rootView: badge)
                host.sizingOptions = .intrinsicContentSize
                window.tab.accessoryView = host
            }
        }
    }

    func id(of window: NSWindow) -> UUID? {
        windows.first { $0.value.value === window }?.key
    }

    func order(around tab: UUID) -> [UUID] {
        window(tab)?.tabGroup?.windows.compactMap(id(of:)) ?? [tab]
    }

    func closeOthers(than tab: UUID) {
        endTabs(order(around: tab).filter { $0 != tab })
    }

    func closeRight(of tab: UUID) {
        endTabs(rightOf(tab, in: order(around: tab)))
    }

    private func retag(_ ids: [UUID], _ change: (inout Tab) -> Void) {
        var next = tabs
        for id in ids {
            if var tab = next[id] {
                change(&tab)
                next[id] = tab
            }
        }
        tabs = next
    }

    private func placed(_ chosen: [UUID: Tab]) -> [UUID] {
        chosen.sorted { ($0.value.place ?? .max, $0.value.since) < ($1.value.place ?? .max, $1.value.since) }.map(\.key)
    }

    func splitCurrent(_ axis: Axis) {
        guard let current else { return }
        Task { await split(current, axis) }
    }

    func closeFocused() {
        guard let focused else { return NSApp.keyWindow?.performClose(nil) ?? () }
        asking = current
        close(focused)
    }

    func ask(_ question: ReferenceWritableKeyPath<Model, UInt64?>) {
        guard let focused else { return }
        asking = current
        self[keyPath: question] = focused
    }

    var commands: [Command] {
        var list = [
            Command(title: .newTab, keys: "⌘T") { self.newTab(separate: false) },
            Command(title: .newWindow, keys: "⌘N") { self.newTab(separate: true) },
            Command(title: .splitRight, keys: "⌘D") { self.splitCurrent(.across) },
            Command(title: .splitDown, keys: "⇧⌘D") { self.splitCurrent(.down) },
            Command(title: .closePane, keys: "⌘W") { self.closeFocused() },
            Command(title: .closeTabsToTheRight, keys: "") { if let current = self.current { self.closeRight(of: current) } },
            Command(title: .find, keys: "⌘F") { self.finding = self.focused },
        ]
        if focused != nil {
            list += [
                Command(title: .renameSessionEllipsis, keys: "") { self.ask(\.renaming) },
                Command(title: .togglePin, keys: "") {
                    if let focused = self.focused, let row = self.row(focused) { self.setPinned(focused, !row.pinned) }
                },
                Command(title: .resetName, keys: "") { if let focused = self.focused { self.rename(focused, to: nil) } },
                Command(title: .stopSessionEllipsis, keys: "") {
                    guard let focused = self.focused else { return }
                    self.asking = self.current
                    self.askStop(focused)
                },
            ]
        }
        list.append(Command(title: .settingsEllipsis, keys: "⌘,") { self.settingsOpener?() })
        list.append(Command(title: .pairAPhone, keys: "") { self.pairing = true })
        list.append(Command(title: .showWelcome, keys: "") { self.welcome = .welcome })
        list.append(Command(title: .stopDaemon, keys: "") { self.core.shutdown(host: local) })
        return list
    }

    func zoom(_ step: CGFloat?) {
        let size = step.map { max(8, min(32, look.size + $0)) } ?? 13
        _ = core.setSetting(file: .window, key: ["terminal", "font_size"], value: "\(Int(size))")
        restyle()
    }

    func toggleDictation() {
        guard let recording else { return startDictation() }
        guard !recording.transcribing else { return }
        stopRecording?()
        stopRecording = nil
        self.recording?.transcribing = true
        let core = core
        Task.detached { core.dictationStop() }
    }

    private func startDictation() {
        guard voice, let session = focused else { return }
        Task {
            guard await AVCaptureDevice.requestAccess(for: .audio), recording == nil else { return }
            core.dictationStart(host: local, session: session)
            recording = Recording(session: session)
            let core = core
            stopRecording = microphone { chunk in
                let level = core.dictationFeed(pcm: chunk)
                let seconds = core.dictationSeconds()
                Task { @MainActor in self.heard(level: level, seconds: seconds) }
            }
            if stopRecording == nil {
                core.dictationDiscard()
                recording = nil
                notice = .speechFailed
            }
            terminals[session]?.value?.needsDisplay = true
        }
    }

    private func heard(level: Float, seconds: Float) {
        guard var current = recording, !current.transcribing else { return }
        current.levels = Array(current.levels.dropFirst()) + [level]
        current.seconds = seconds
        recording = current
    }

    func discardDictation() {
        stopRecording?()
        stopRecording = nil
        core.dictationDiscard()
        let session = recording?.session
        recording = nil
        session.flatMap { terminals[$0]?.value }?.needsDisplay = true
    }

    func dictationDone(text: String, delivered: Bool, notice code: String) {
        if !delivered, !text.isEmpty {
            copy(text)
        }
        let session = recording?.session
        recording = nil
        notice = Notice(code: code)
        session.flatMap { terminals[$0]?.value }?.needsDisplay = true
    }

    func openRequest(_ session: UInt64) {
        guard !reveal(session) else { return }
        opener?(open(session, joining: current.flatMap(window)))
    }

    func newTab(showing session: UInt64) -> UUID {
        let id = UUID()
        claimed.insert(id)
        tabs[id] = Tab(tree: .session(session), focus: session)
        return id
    }

    func claim() -> UUID? {
        let free = placed(tabs.filter { !claimed.contains($0.key) })
        if let first = free.first {
            claimed.insert(first)
        }
        return free.first
    }

    func claimAll() -> [UUID] {
        var all: [UUID] = []
        while let next = claim() {
            all.append(next)
        }
        return all
    }

    func firstTab() async -> UUID? {
        if let unshown = sessions.first(where: { tab(showing: $0.id) == nil })?.id {
            return newTab(showing: unshown)
        }
        guard !spawningTab else { return nil }
        spawningTab = true
        defer { spawningTab = false }
        return await spawn(near: nil).map(newTab)
    }

    func open(_ session: UInt64, joining window: NSWindow?) -> UUID {
        let tab = newTab(showing: session)
        joins[tab] = Weak(value: window)
        return tab
    }

    func present(_ id: UUID, in window: NSWindow?) {
        guard let window else { return }
        claimed.insert(id)
        windows[id] = Weak(value: window)
        if window.isKeyWindow || current == nil {
            current = id
        }
        apart.forEach { $0.tabbingMode = .automatic }
        apart = []
        numberTabs()
    }

    func window(_ id: UUID) -> NSWindow? {
        windows[id]?.value
    }

    func resume(_ session: UInt64, _ command: String) {
        core.text(host: local, session: session, text: command)
        core.key(host: local, session: session, key: "enter", mods: 0, text: nil)
    }

    func endTabs(_ ids: [UUID]) {
        let sessions = ids.flatMap { tab in (tabs[tab]?.tree.sessions ?? []).map { (tab, $0) } }
        let core = core
        Task {
            var running: [(tab: UUID, program: String)] = []
            for (tab, session) in sessions {
                if let program = await Task.detached(operation: { core.closeSession(host: local, session: session) }).value {
                    running.append((tab, program))
                }
            }
            guard let held = running.first?.tab else { return }
            leaving = Leaving(tabs: ids, programs: running.map(\.program))
            let asked = current.flatMap { ids.contains($0) ? nil : $0 } ?? held
            asking = asked
            window(asked)?.makeKeyAndOrderFront(nil)
        }
    }

    func leave(_ leaving: Leaving) {
        self.leaving = nil
        leaving.tabs.flatMap { tabs[$0]?.tree.sessions ?? [] }.forEach(stop)
    }

    private func guardClosing(_ window: NSWindow) {
        guard !(window.delegate is CloseGuard) else { return }
        let closeGuard = CloseGuard(inner: window.delegate) { [weak self] window in
            guard let self, !self.quitting, self.state == .connected,
                  let id = self.id(of: window), self.tabs[id] != nil
            else { return true }
            self.endTabs([id])
            return false
        }
        guards[ObjectIdentifier(window)] = closeGuard
        window.delegate = closeGuard
    }

    func watch(_ window: NSWindow) {
        guardClosing(window)
        paint(window)
        window.windowController.map(refuseNewWindowForTab)
        NotificationCenter.default.addObserver(forName: NSWindow.didBecomeKeyNotification, object: window, queue: .main) { [weak self, weak window] _ in
            MainActor.assumeIsolated {
                guard let self, let window, let id = self.id(of: window) else { return }
                self.guardClosing(window)
                self.current = id
            }
        }
        NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: window, queue: .main) { [weak self, weak window] _ in
            MainActor.assumeIsolated {
                guard let self, let window else { return }
                self.guards[ObjectIdentifier(window)] = nil
                guard !self.quitting, let id = self.id(of: window) else { return }
                self.windows[id] = nil
                self.claimed.remove(id)
                DispatchQueue.main.async { self.numberTabs() }
                self.tabs[id] = nil
                if self.current == id {
                    self.current = self.windows.first { $0.value.value?.isVisible == true }?.key
                }
            }
        }
    }

    func reveal(_ session: UInt64) -> Bool {
        guard let id = tab(showing: session), let window = windows[id]?.value else { return false }
        focus(session, in: id)
        window.makeKeyAndOrderFront(nil)
        return true
    }

    private func save() {
        guard let store, let data = try? JSONEncoder().encode(tabs) else { return }
        try? data.write(to: store, options: .atomic)
    }

    func row(_ session: UInt64) -> SessionRow? {
        sessions.first { $0.id == session }
    }

    func tab(showing session: UInt64) -> UUID? {
        tabs.first { $0.value.tree.contains(session) }?.key
    }

    func hostsChanged() {
        let now = core.hosts().first { $0.id == local }?.state ?? .offline
        if now != state {
            state = now
        }
        if now == .connected, core.mirrorable(host: local) != mirrorable {
            mirrorable.toggle()
        }
    }

    func ghostty(_ session: UInt64) -> Bool {
        look.renderer == "ghostty" && mirrorable && !ghosttyFailed.contains(session)
    }

    func sessionsChanged() {
        let titled = core.sessions(host: local)
        let named = Dictionary(titled.map { ($0.id, $0.title) }) { first, _ in first }
        if named != titles {
            titles = named
        }
        let list = titled.map(untitled)
        if list != sessions {
            sessions = list
            numberTabs()
        }
        hostsChanged()
        for asked in core.takeOpened(host: local) {
            NSApp.activate()
            openRequest(asked)
        }
        let needing = list.count { needsYou($0.agent) }
        NSApp.dockTile.badgeLabel = needing > 0 ? "\(needing)" : nil
        let alive = Set(list.map(\.id))
        guard state == .connected else { return }
        for (id, tab) in tabs {
            let gone = tab.tree.sessions.filter { !alive.contains($0) }
            guard !gone.isEmpty else { continue }
            if let tree = gone.reduce(Optional(tab.tree), { $0?.removing($1) }) {
                retag([id]) {
                    $0.tree = tree
                    $0.focus = tree.contains(tab.focus) ? tab.focus : tree.sessions[0]
                }
            } else {
                tabs[id] = nil
            }
        }
        guard !quitting, spawning == 0, opener != nil, windows.values.contains(where: { $0.value != nil }) else { return }
        for row in list where tab(showing: row.id) == nil {
            opener?(open(row.id, joining: current.flatMap(window)))
        }
    }

    func focus(_ session: UInt64, in tab: UUID) {
        guard var current = tabs[tab], current.tree.contains(session), current.focus != session else { return }
        current.focus = session
        tabs[tab] = current
        core.markSeen(host: local, session: session)
    }

    func spawn(near session: UInt64?) async -> UInt64? {
        spawning += 1
        defer { spawning -= 1 }
        let folder = session.flatMap(row).map { ($0.cwd as NSString).expandingTildeInPath } ?? "~"
        let core = core
        let colors = colors
        let spawned = await Task.detached { try? core.spawnIn(host: local, folder: folder, cols: 80, rows: 24, colors: colors) }.value
        if spawned == nil {
            notice = .failed
        }
        return spawned
    }

    func split(_ tab: UUID, _ axis: Axis) async {
        guard let focus = tabs[tab]?.focus, let added = await spawn(near: focus), var current = tabs[tab] else { return }
        current.tree = current.tree.splitting(focus, with: added, axis)
        current.focus = added
        tabs[tab] = current
    }

    func hide(_ session: UInt64) {
        guard let id = tab(showing: session), let current = tabs[id] else { return }
        if let tree = current.tree.removing(session) {
            retag([id]) {
                $0.tree = tree
                $0.focus = current.focus == session ? tree.sessions[0] : current.focus
            }
        } else {
            tabs[id] = nil
        }
    }

    func close(_ session: UInt64) {
        guard row(session) != nil else {
            hide(session)
            return
        }
        let core = core
        Task {
            let program = await Task.detached { core.closeSession(host: local, session: session) }.value
            if let program {
                closing = Closing(session: session, program: program)
            }
        }
    }

    func stop(_ session: UInt64) {
        stopping = nil
        closing = nil
        core.stopSession(host: local, session: session)
    }

    func askStop(_ session: UInt64) {
        if row(session)?.agent != nil {
            stopping = session
        } else {
            stop(session)
        }
    }

    func rename(_ session: UInt64, to name: String?) {
        renaming = nil
        let name = name?.trimmingCharacters(in: .whitespacesAndNewlines)
        core.rename(host: local, session: session, name: name?.isEmpty == false ? name : nil)
    }

    func setPinned(_ session: UInt64, _ pinned: Bool) {
        core.setPinned(host: local, session: session, pinned: pinned)
    }

    func findAgain(backward: Bool) {
        guard let finding else { return }
        found = nil
        if let ghostty = ghostties[finding]?.value {
            if query.isEmpty {
                finds = nil
            }
            return ghostty.search(query, backward: backward)
        }
        core.search(host: local, session: finding, query: query, backward: backward)
    }

    func endFind() {
        guard let finding else { return }
        self.finding = nil
        found = nil
        finds = nil
        if let ghostty = ghostties[finding]?.value {
            ghostty.endSearch()
            return ghostty.focusAgain()
        }
        core.searchClose(host: local, session: finding)
        terminals[finding]?.value?.focusAgain()
    }

    func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }
}

let daemonAgent = "su.molf.daemon"

func supervise(installed: Bool) -> String? {
    guard installed else { return nil }
    let agent = SMAppService.agent(plistName: "\(daemonAgent).plist")
    if agent.status == .notRegistered || agent.status == .notFound {
        do {
            try agent.register()
        } catch {
            NSLog("molf: the daemon is not under launchd: \(error.localizedDescription)")
        }
    }
    return agent.status == .enabled ? daemonAgent : nil
}

