import AVFoundation
import Foundation
import Network
import Observation
import Synchronization
import SwiftUI
import UIKit

struct SessionRef: Hashable {
    let host: String
    let session: UInt64
}

/// What a session's screen shows: its agent's conversation (D292) or its
/// terminal. Each session keeps the one the person chose last.
enum SessionMode: Hashable {
    case chat
    case terminal
}

struct Dictation: Equatable {
    let ref: SessionRef
    var levels = [Float](repeating: 0, count: 26)
    var seconds: Float = 0
    var transcribing = false
}

/// A session Stop was asked about (S2): the incarnation the question named,
/// so that a shell that replaced it meanwhile lives on.
struct Stopping: Equatable {
    let ref: SessionRef
    let incarnation: UInt32
}

enum NotifyMode: String, CaseIterable {
    case done
    case waiting
    case never

    func admits(_ state: AgentDot) -> Bool {
        switch self {
        case .done: state == .waiting || state == .done
        case .waiting: state == .waiting
        case .never: false
        }
    }
}

enum PairFailure: Error, Equatable {
    case notALink
    case unreachable
    case refused
    case failed

    init(_ error: Error) {
        switch error as? CoreError {
        case .NotAPairingLink: self = .notALink
        case .Unreachable: self = .unreachable
        case .PairingRefused: self = .refused
        default: self = .failed
        }
    }
}

/// The core's listener: it calls on its own threads, the model lives on the
/// main one. A burst of screens or chat changes of one session is one hop.
final class CoreBridge: Listener, @unchecked Sendable {
    weak var model: Model?
    private let screens = Mutex<Set<SessionRef>>([])
    private let chats = Mutex<Set<SessionRef>>([])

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
    func sessionsChanged(host: String) { hop { $0.sessionsChanged(host: host) } }
    func screenChanged(host: String, session: UInt64) {
        let ref = SessionRef(host: host, session: session)
        guard screens.withLock({ $0.insert(ref).inserted }) else { return }
        hop { model in
            self.screens.withLock { _ = $0.remove(ref) }
            model.screenChanged(ref)
        }
    }
    func chatChanged(host: String, session: UInt64) {
        let ref = SessionRef(host: host, session: session)
        guard chats.withLock({ $0.insert(ref).inserted }) else { return }
        hop { model in
            self.chats.withLock { _ = $0.remove(ref) }
            model.chatChanged(ref)
        }
    }
    func settingsChanged(host: String) { hop { $0.settingsChanged(host: host) } }
    func accountsChanged(host: String) { hop { $0.accountsChanged(host: host) } }
    func notice(host: String, notice: Notice) { hop { $0.notice = .core(notice) } }
    func attention(host: String, session: UInt64, name: String, state: AgentDot) {
        hop { $0.attention(SessionRef(host: host, session: session), name: name, state: state) }
    }
    func attentionGone(host: String, session: UInt64) {
        hop { $0.notifier?.retract(SessionRef(host: host, session: session)) }
    }
    func dictationDone(host: String, session: UInt64, text: String, delivered: Bool, notice: Notice?, daemonOn: String?) {
        hop { $0.dictationDone(text: text, delivered: delivered, notice: notice) }
    }
}

/// The keys a host shows before its daemon sends its own (MB6).
@MainActor let fallbackKeys = defaultExtraKeys()

@Observable @MainActor
final class Model {
    @ObservationIgnored let core: any CoreProtocol
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored var keep: (String) -> Void = { UIPasteboard.general.string = $0 }
    @ObservationIgnored private var cells: (cols: UInt16, rows: UInt16) = (40, 20)
    @ObservationIgnored private var network: NetworkWatch?
    @ObservationIgnored var record: Record = microphone
    @ObservationIgnored var mayRecord: () async -> Bool = { await AVAudioApplication.requestRecordPermission() }
    @ObservationIgnored private var stopRecording: (() -> Void)?
    @ObservationIgnored var notifier: (any Notifying)?
    @ObservationIgnored var activities: (any ActivityShowing)?
    @ObservationIgnored private var asked = false
    @ObservationIgnored private var inFront: Bool?
    /// What the core is showing now: the terminal attached, the chat
    /// attached. At most one of them, the session in front, in its mode.
    @ObservationIgnored private var attachedTerminal: SessionRef?
    @ObservationIgnored private var attachedChat: SessionRef?

    var hosts: [HostInfo] = []
    /// Each host's sessions as the list files them (S12).
    var groups: [String: [SessionGroup]] = [:]
    var currentID: String?
    var notify: NotifyMode {
        didSet { defaults.set(notify.rawValue, forKey: "notify") }
    }
    var path: [SessionRef] = [] {
        didSet {
            if oldValue.last != path.last {
                opened(from: oldValue.last)
            }
        }
    }
    var modes: [SessionRef: SessionMode] = [:]
    @ObservationIgnored var screen: ScreenSnapshot? {
        didSet {
            terminal?.show(screen)
            if let bg = screen?.bg, bg != terminalBackground {
                terminalBackground = bg
            }
        }
    }
    var terminalBackground: UInt32?
    @ObservationIgnored weak var terminal: TerminalView?
    var chat: ChatSnapshot?
    var extraKeys: [String: [ExtraKeyRow]] = [:]
    /// Each host's accounts as its daemon last said, by provider: Claude
    /// Code's (D341) and Codex's (D374).
    var accounts: [String: [AccountProvider: HostAccounts]] = [:]
    var showAccounts = false
    /// The sheet's page, as last chosen (D374).
    var accountsPage: AccountProvider = .claude {
        didSet { defaults.set(accountsPage == .codex ? "codex" : "claude", forKey: "accountsPage") }
    }
    /// Hosts whose sessions can be dictated into: someone hears (D255).
    var hears: [String: Bool] = [:]
    var sticky: UInt8 = 0
    var textLine = false
    var dictation: Dictation?
    var renaming: SessionRef?
    var stopping: Stopping?
    var notice: Toast?
    var showComputers = false
    var showSettings = false
    var showPair = false
    var pairing = false
    var pairFailure: PairFailure?

    init(core: any CoreProtocol, defaults: UserDefaults = .standard) {
        self.core = core
        self.defaults = defaults
        notify = defaults.string(forKey: "notify").flatMap(NotifyMode.init) ?? .done
        accountsPage = defaults.string(forKey: "accountsPage") == "codex" ? .codex : .claude
        hosts = core.hosts()
        currentID = Self.id(of: core.current(wanted: nil))
        if let host {
            groups[host.id] = core.groups(host: host.id)
            accounts[host.id] = readAccounts(host: host.id)
        }
    }

    static func live() -> Model {
        let bridge = CoreBridge()
        let core = Core(storage: KeychainStorage(), listener: bridge, deviceName: UIDevice.current.name)
        core.initLogging()
        let model = Model(core: core)
        bridge.model = model
        model.network = NetworkWatch { core.networkChanged() }
        // A script driving the simulator cannot answer the system's
        // question about notifications, which the first notification or
        // Live Activity asks: `simctl launch … flof-quiet` runs without them.
        #if DEBUG
        let quiet = ProcessInfo.processInfo.arguments.contains("flof-quiet")
        #else
        let quiet = false
        #endif
        if !quiet {
            model.notifier = Notifier(model: model)
            model.activities = LiveActivities()
        }
        model.askForNotifications()
        #if DEBUG
        if let fixture = ProcessInfo.processInfo.environment["MOLF_DICTATION"] {
            model.record = recording(URL(fileURLWithPath: fixture))
            model.mayRecord = { true }
        }
        #endif
        return model
    }

    private static func id(of current: Current?) -> String? {
        if case .host(let id) = current { id } else { nil }
    }

    var host: HostInfo? {
        hosts.first { $0.id == currentID } ?? hosts.first
    }

    var front: SessionRef? {
        path.last
    }

    /// The current host's groups.
    var shownGroups: [SessionGroup] {
        host.flatMap { groups[$0.id] } ?? []
    }

    /// Every known session of each host, for the Live Activity.
    var sessions: [String: [SessionRow]] {
        groups.mapValues { $0.flatMap(\.rows) }
    }

    func row(_ ref: SessionRef) -> SessionRow? {
        for group in groups[ref.host] ?? [] {
            if let row = group.rows.first(where: { $0.id == ref.session }) {
                return row
            }
        }
        return nil
    }

    func hostInfo(_ id: String) -> HostInfo? {
        hosts.first { $0.id == id }
    }

    private func refreshHosts() {
        let now = core.hosts()
        if now != hosts {
            hosts = now
        }
        for host in hosts {
            let hearing = core.dictationHost(host: host.id) != nil
            if hears[host.id] != hearing {
                hears[host.id] = hearing
            }
        }
    }

    private func store(_ made: [SessionGroup], for host: String) {
        let list = made.map { group in
            var group = group
            group.rows = group.rows.map(untitled)
            return group
        }
        if groups[host] != list {
            groups[host] = list
        }
    }

    func hostsChanged() {
        refreshHosts()
        askForNotifications()
        let known = Set(hosts.map(\.id))
        if groups.keys.contains(where: { !known.contains($0) }) {
            groups = groups.filter { known.contains($0.key) }
        }
        if accounts.keys.contains(where: { !known.contains($0) }) {
            accounts = accounts.filter { known.contains($0.key) }
        }
        if let host, groups[host.id] == nil {
            store(core.groups(host: host.id), for: host.id)
        }
        refreshActivity()
    }

    func sessionsChanged(host: String) {
        store(core.groups(host: host), for: host)
        refreshHosts()
        if let front, front.host == host, row(front) == nil {
            path = []
        }
        // A session opened before its row came takes its mode now.
        reconcile()
        refreshActivity()
    }

    func refreshActivity(alert: ActivityAlert? = nil) {
        activities?.show(activityState(hosts: hosts, sessions: sessions), alert: alert)
    }

    func screenChanged(_ ref: SessionRef) {
        guard attachedTerminal == ref else { return }
        screen = core.screen(host: ref.host, session: ref.session)
    }

    func chatChanged(_ ref: SessionRef) {
        guard attachedChat == ref else { return }
        let now = core.chat(host: ref.host, session: ref.session)
        if now != chat {
            chat = now
        }
    }

    func settingsChanged(host: String) {
        extraKeys[host] = core.extraKeys(host: host)
    }

    // MARK: - Accounts: Claude Code's (D341) and Codex's (D374)

    /// Both providers' accounts of `host`, those it has.
    private func readAccounts(host: String) -> [AccountProvider: HostAccounts] {
        var read: [AccountProvider: HostAccounts] = [:]
        for provider in [AccountProvider.claude, .codex] {
            read[provider] = core.accounts(host: host, provider: provider)
        }
        return read
    }

    func accountsChanged(host: String) {
        let now = readAccounts(host: host)
        if accounts[host] != now {
            accounts[host] = now
        }
    }

    /// The providers the current host has accounts of, in their order.
    var accountPages: [AccountProvider] {
        guard let host, let held = accounts[host.id] else { return [] }
        return [AccountProvider.claude, .codex].filter { held[$0] != nil }
    }

    /// The pill's accounts: the sheet's page, so the limits looked at last
    /// stay in the header — Claude Code's at first, Codex's on a host with
    /// no other (D376); `nil` while it has none to show.
    var shownAccounts: HostAccounts? {
        sheetAccounts
    }

    /// The sheet's accounts: the page chosen last while the host has it.
    var sheetAccounts: HostAccounts? {
        let pages = accountPages
        let page = pages.contains(accountsPage) ? accountsPage : pages.first
        return page.flatMap { provider in host.flatMap { accounts[$0.id]?[provider] } }
    }

    /// The accounts were opened: the usage now, not at the daemon's next
    /// look — and, for the minutes ago, read again.
    func openAccounts() {
        guard let host = host?.id else { return }
        showAccounts = true
        core.refreshUsage(host: host)
        accountsChanged(host: host)
    }

    /// New runs of `provider` on the current host start on `dir`; Claude
    /// Code's running sessions follow, Codex's keep theirs. The daemon
    /// tells every window and phone.
    func switchAccount(to dir: String, provider: AccountProvider) {
        guard let host = host?.id else { return }
        core.setAccount(host: host, provider: provider, dir: dir)
    }

    func select(_ host: String) {
        currentID = host
        core.setCurrent(current: .host(id: host))
        store(core.groups(host: host), for: host)
        accountsChanged(host: host)
    }

    func open(_ ref: SessionRef) {
        select(ref.host)
        path = [ref]
    }

    // MARK: - Showing a session

    /// Chat for a Claude Code session, the terminal for anything else,
    /// until the person picks the other.
    func mode(of ref: SessionRef) -> SessionMode {
        modes[ref] ?? (chats(row(ref)) ? .chat : .terminal)
    }

    func setMode(_ mode: SessionMode, for ref: SessionRef) {
        modes[ref] = mode
        reconcile()
    }

    private func opened(from old: SessionRef?) {
        sticky = 0
        textLine = false
        if let ref = front {
            core.markSeen(host: ref.host, session: ref.session)
        }
        reconcile()
    }

    /// Attaches what the front session shows and lets go of the rest: the
    /// daemon sends screens and chat rows only for what is attached.
    private func reconcile() {
        let front = front
        if let front, modes[front] == nil, row(front) != nil {
            modes[front] = mode(of: front)
        }
        let mode = front.map(mode(of:))
        let terminal = mode == .terminal ? front : nil
        let chatting = mode == .chat ? front : nil
        if attachedTerminal != terminal {
            if let old = attachedTerminal {
                core.detach(host: old.host, session: old.session)
            }
            attachedTerminal = terminal
            screen = nil
            if let ref = terminal {
                core.attach(host: ref.host, session: ref.session, cols: cells.cols, rows: cells.rows)
            }
        }
        if attachedChat != chatting {
            if let old = attachedChat {
                core.chatDetach(host: old.host, session: old.session)
            }
            attachedChat = chatting
            chat = nil
            if let ref = chatting {
                core.chatAttach(host: ref.host, session: ref.session)
                chat = core.chat(host: ref.host, session: ref.session)
            }
        }
    }

    func resize(cols: UInt16, rows: UInt16) {
        cells = (cols, rows)
        guard let ref = attachedTerminal else { return }
        if screen == nil {
            core.attach(host: ref.host, session: ref.session, cols: cols, rows: rows)
        } else {
            core.resize(host: ref.host, session: ref.session, cols: cols, rows: rows)
        }
    }

    // MARK: - Managing sessions

    func rename(_ ref: SessionRef, to name: String?) {
        renaming = nil
        let name = name?.trimmingCharacters(in: .whitespacesAndNewlines)
        core.rename(host: ref.host, session: ref.session, name: name?.isEmpty == false ? name : nil)
    }

    func setPinned(_ ref: SessionRef, _ pinned: Bool) {
        core.setPinned(host: ref.host, session: ref.session, pinned: pinned)
    }

    func askStop(_ ref: SessionRef) {
        switch core.stopOf(host: ref.host, session: ref.session) {
        case .ask(let incarnation): stopping = Stopping(ref: ref, incarnation: incarnation)
        case .kill(let incarnation): stop(Stopping(ref: ref, incarnation: incarnation))
        case nil: break
        }
    }

    func stop(_ stop: Stopping) {
        stopping = nil
        if front == stop.ref {
            path = []
        }
        core.stopSession(host: stop.ref.host, session: stop.ref.session, incarnation: stop.incarnation)
    }

    @discardableResult
    func forget(_ host: String) -> Task<Void, Never> {
        showComputers = false
        let core = core
        return Task.detached {
            core.forget(host: host)
        }
    }

    func retry(_ host: String) {
        core.retryHost(host: host)
    }

    /// A new shell: in a group's repository, or in the daemon's home.
    @discardableResult
    func newSession(in folder: String? = nil) -> Task<Void, Never> {
        let core = core
        let cells = cells
        guard let host = host?.id else { return Task {} }
        return Task.detached {
            let spawned = Result {
                if let folder {
                    try core.spawnIn(host: host, folder: folder, cols: cells.cols, rows: cells.rows)
                } else {
                    try core.spawn(host: host, cols: cells.cols, rows: cells.rows)
                }
            }
            await MainActor.run {
                if case .success(let session) = spawned {
                    let ref = SessionRef(host: host, session: session)
                    self.modes[ref] = .terminal
                    self.path = [ref]
                }
            }
        }
    }

    // MARK: - Dictation

    @discardableResult
    func toggleDictation() -> Task<Void, Never> {
        guard let dictation else { return Task { await startDictation() } }
        if !dictation.transcribing {
            return stopDictation()
        }
        return Task {}
    }

    func startDictation() async {
        guard let ref = front, hears[ref.host] == true, dictation == nil, await mayRecord(), dictation == nil else { return }
        core.dictationStart(host: ref.host, session: ref.session)
        dictation = Dictation(ref: ref)
        let core = core
        stopRecording = record { [weak self] chunk in
            let level = core.dictationFeed(pcm: chunk)
            let seconds = core.dictationSeconds()
            Task { @MainActor in self?.heard(level: level, seconds: seconds) }
        }
        if stopRecording == nil {
            core.dictationDiscard()
            dictation = nil
            notice = .speechFailed
        }
    }

    private func heard(level: Float, seconds: Float) {
        guard var current = dictation, !current.transcribing else { return }
        current.levels = Array(current.levels.dropFirst()) + [level]
        current.seconds = seconds
        dictation = current
    }

    @discardableResult
    func stopDictation() -> Task<Void, Never> {
        stopRecording?()
        stopRecording = nil
        dictation?.transcribing = true
        let core = core
        return Task.detached { core.dictationStop() }
    }

    func discardDictation() {
        stopRecording?()
        stopRecording = nil
        core.dictationDiscard()
        dictation = nil
    }

    func dictationDone(text: String, delivered: Bool, notice: Notice?) {
        if !delivered, !text.isEmpty {
            keep(text)
        }
        dictation = nil
        if let notice {
            self.notice = .core(notice)
        }
    }

    // MARK: - Notifications

    func askForNotifications() {
        guard !asked, !hosts.isEmpty, let notifier else { return }
        asked = true
        notifier.ask()
    }

    func attention(_ ref: SessionRef, name: String, state: AgentDot) {
        guard notify.admits(state) else { return }
        let computer = hostInfo(ref.host).map(hostTitle) ?? ""
        let said = row(ref).map(status(of:)) ?? (state == .waiting ? .waiting(what: nil) : .finished)
        notifier?.show(ref, name: name, body: notificationBody(said, computer: computer))
        refreshActivity(alert: ActivityAlert(title: name, body: alertBody(said)))
    }

    // MARK: - Terminal input

    func keys(for host: String) -> [ExtraKeyRow] {
        extraKeys[host] ?? fallbackKeys
    }

    func type(_ text: String) {
        let typed = typed(text, sticky: sticky)
        sticky = 0
        guard let ref = front else { return }
        switch typed {
        case .text(let text): core.text(host: ref.host, session: ref.session, text: text)
        case .key(let key, let mods, let text): core.key(host: ref.host, session: ref.session, key: key, mods: mods, text: text)
        }
    }

    func press(_ key: String, mods: UInt8 = 0, text: String? = nil) {
        let mods = mods | sticky
        sticky = 0
        guard let ref = front else { return }
        core.key(host: ref.host, session: ref.session, key: key, mods: mods, text: text)
    }

    func tap(_ key: ExtraKeyInfo, popup: String? = nil) {
        switch popup == nil ? key.role : .text {
        case .ctrl: sticky ^= 2
        case .alt: sticky ^= 4
        case .shift: sticky ^= 1
        case .engine, .text:
            let mods = sticky
            sticky = 0
            guard let ref = front else { return }
            core.extraKey(host: ref.host, session: ref.session, name: popup ?? key.key, mods: mods)
        }
    }

    func paste(_ text: String) {
        guard let ref = front, !text.isEmpty else { return }
        core.paste(host: ref.host, session: ref.session, text: text)
    }

    /// The text line, sent whole (D291): one request carries the text and
    /// its Enter, which the daemon presses itself — a link to a far server
    /// cannot split them, and no keystroke waits for a round trip.
    func submit(_ line: String) {
        guard let ref = front else { return }
        if line.isEmpty {
            core.key(host: ref.host, session: ref.session, key: "enter", mods: 0, text: nil)
        } else {
            core.submit(host: ref.host, session: ref.session, text: line)
        }
    }

    func scroll(rows: Float, col: UInt16, row: UInt16) -> ScrollPosition? {
        guard let ref = attachedTerminal else { return nil }
        return core.scroll(host: ref.host, session: ref.session, rows: rows, col: col, row: row)
    }

    func settle() -> ScrollPosition? {
        guard let ref = attachedTerminal else { return nil }
        return core.scrollSettle(host: ref.host, session: ref.session)
    }

    // MARK: - Selection (T5, T6)

    func selectWord(col: Float, row: UInt64) -> SelectionSnapshot? {
        guard let ref = attachedTerminal else { return nil }
        return core.selectWord(host: ref.host, session: ref.session, col: col, row: row)
    }

    func selectExtend(col: Float, row: UInt64) -> SelectionSnapshot? {
        guard let ref = attachedTerminal else { return nil }
        return core.selectExtend(host: ref.host, session: ref.session, col: col, row: row)
    }

    func selectHold(end: Bool) -> SelectionSnapshot? {
        guard let ref = attachedTerminal else { return nil }
        return core.selectHold(host: ref.host, session: ref.session, end: end)
    }

    func selection() -> SelectionSnapshot? {
        guard let ref = attachedTerminal else { return nil }
        return core.selection(host: ref.host, session: ref.session)
    }

    func selectClear() {
        guard let ref = attachedTerminal else { return }
        core.selectClear(host: ref.host, session: ref.session)
    }

    /// The selection ends and its text is read by the daemon, off the main
    /// thread: a wrapped line comes back whole, rows the phone never held
    /// are there (T6).
    func takeSelection() async -> String? {
        guard let ref = attachedTerminal, let read = core.selectionTake(host: ref.host, session: ref.session) else { return nil }
        let core = core
        return await Task.detached { core.selectionText(host: ref.host, session: ref.session, read: read) }.value
    }

    @discardableResult
    func copySelection() -> Task<Void, Never> {
        Task {
            if let text = await takeSelection() {
                keep(text)
            }
        }
    }

    // MARK: - Chat (D292, D293)

    func chatSend(_ text: String) {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let ref = attachedChat, !text.isEmpty else { return }
        _ = core.chatSend(host: ref.host, session: ref.session, text: text)
        chatChanged(ref)
    }

    /// Send again: the core presses Enter on a message the agent did not
    /// take before it types it anew (D448).
    func chatRetry(_ pending: ChatPending) {
        guard let ref = attachedChat else { return }
        _ = core.chatRetry(host: ref.host, session: ref.session, pending: pending.id)
        chatChanged(ref)
    }

    func chatForget(_ pending: ChatPending) {
        guard let ref = attachedChat else { return }
        core.chatForget(host: ref.host, session: ref.session, pending: pending.id)
        chatChanged(ref)
    }

    func chatInterrupt() {
        guard let ref = attachedChat else { return }
        core.chatInterrupt(host: ref.host, session: ref.session)
    }

    func chatAnswer(_ question: ChatQuestion, allow: Bool) {
        guard let ref = attachedChat else { return }
        core.chatAnswer(host: ref.host, session: ref.session, question: question.id, allow: allow)
    }

    // MARK: - Pairing and the app's lifetime

    @discardableResult
    func pair(link: String) -> Task<Void, Never> {
        let core = core
        pairing = true
        pairFailure = nil
        return Task.detached {
            let paired = Result { try core.pair(link: link.trimmingCharacters(in: .whitespacesAndNewlines)) }
            await MainActor.run {
                self.pairing = false
                switch paired {
                case .success(let host):
                    self.refreshHosts()
                    self.select(host)
                    self.showPair = false
                    self.showComputers = false
                case .failure(let error):
                    self.pairFailure = PairFailure(error)
                }
            }
        }
    }

    func phase(_ phase: ScenePhase) {
        let front = phase != .background
        guard front != inFront else { return }
        inFront = front
        if front {
            core.foreground()
            refreshActivity()
        } else {
            core.background()
        }
    }
}

final class NetworkWatch: @unchecked Sendable {
    private let monitor = NWPathMonitor()
    private var last: String?

    init(changed: @escaping @Sendable () -> Void) {
        monitor.pathUpdateHandler = { [unowned self] path in
            guard path.status == .satisfied else { return }
            let now = "\(path.availableInterfaces.first?.name ?? "") \(path.gateways)"
            if let last, last != now {
                changed()
            }
            last = now
        }
        monitor.start(queue: DispatchQueue(label: "flof.network"))
    }
}
