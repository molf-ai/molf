import AVFoundation
import Foundation
import Network
import Observation
import PhotosUI
import Synchronization
import UIKit
import SwiftUI
import UIKit

struct SessionRef: Hashable {
    let host: String
    let session: UInt64
}

struct Dictation: Equatable {
    let ref: SessionRef
    var levels = [Float](repeating: 0, count: 26)
    var seconds: Float = 0
    var transcribing = false
}

enum Item: Hashable {
    case row(UInt64)
    case pinnedTitle
    case divider
}

func reorderItems(_ rows: [SessionRow]) -> [Item] {
    [.pinnedTitle] + rows.filter(\.pinned).map { .row($0.id) } + [.divider] + rows.filter { !$0.pinned }.map { .row($0.id) }
}

func dropped(_ items: [Item], from source: IndexSet, to destination: Int) -> (session: UInt64, index: UInt32, pinned: Bool)? {
    guard let from = source.first, case .row(let id) = items[from] else { return nil }
    var moved = items
    moved.move(fromOffsets: source, toOffset: destination)
    guard moved != items, let at = moved.firstIndex(of: .row(id)), let divider = moved.firstIndex(of: .divider) else { return nil }
    return (id, UInt32(moved[..<at].count { if case .row = $0 { true } else { false } }), at < divider)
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

final class CoreBridge: Listener, @unchecked Sendable {
    weak var model: Model?
    private let pending = Mutex<Set<SessionRef>>([])
    private let pendingChats = Mutex<Set<SessionRef>>([])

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
        guard pending.withLock({ $0.insert(ref).inserted }) else { return }
        hop { model in
            self.pending.withLock { _ = $0.remove(ref) }
            model.screenChanged(host: host, session: session)
        }
    }
    func settingsChanged(host: String) { hop { $0.settingsChanged(host: host) } }
    func notice(host: String, code: String) { hop { $0.notice = Notice(code: code) } }
    func attention(host: String, session: UInt64, name: String, state: AgentDot) {
        hop { $0.attention(SessionRef(host: host, session: session), name: name, state: state) }
    }

    func attentionGone(host: String, session: UInt64) {
        hop { $0.notifier?.retract(SessionRef(host: host, session: session)) }
    }
    func dictationDone(host: String, session: UInt64, text: String, delivered: Bool, notice: String) {
        hop { $0.dictationDone(text: text, delivered: delivered, notice: notice) }
    }
    func chatChanged(host: String, session: UInt64) {
        let ref = SessionRef(host: host, session: session)
        guard pendingChats.withLock({ $0.insert(ref).inserted }) else { return }
        hop { model in
            self.pendingChats.withLock { _ = $0.remove(ref) }
            model.chatChanged(ref)
        }
    }
}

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

    var hosts: [HostInfo] = []
    var sessions: [String: [SessionRow]] = [:]
    var currentID: String? {
        didSet { defaults.set(currentID, forKey: "host") }
    }
    var notify: NotifyMode {
        didSet { defaults.set(notify.rawValue, forKey: "notify") }
    }
    var path: [SessionRef] = [] {
        didSet {
            if oldValue.last != path.last {
                showing(from: oldValue.last)
            }
        }
    }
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
    var asChat: Set<SessionRef> = []
    var chat: ChatSnapshot?
    var chatCommands: [ChatCommandRow] = []
    var extraKeys: [String: [ExtraKeyRow]] = [:]
    var voice: [String: Bool] = [:]
    var sticky: UInt8 = 0
    var textLine = false
    var dictation: Dictation?
    var attaching = 0
    var renaming: SessionRef?
    var stopping: SessionRef?
    var notice: Notice?
    var showComputers = false
    var showSettings = false
    var showPair = false
    var reordering = false
    var pairing = false
    var pairFailure: PairFailure?

    init(core: any CoreProtocol, defaults: UserDefaults = .standard) {
        self.core = core
        self.defaults = defaults
        currentID = defaults.string(forKey: "host")
        notify = defaults.string(forKey: "notify").flatMap(NotifyMode.init) ?? .done
        hosts = core.hosts()
        if let host {
            sessions[host.id] = core.sessions(host: host.id)
        }
    }

    static weak var running: Model?

    static func live() -> Model {
        let bridge = CoreBridge()
        let core = Core(storage: KeychainStorage(), listener: bridge, deviceName: UIDevice.current.name)
        core.initLogging()
        let model = Model(core: core)
        bridge.model = model
        model.network = NetworkWatch { core.networkChanged() }
        model.notifier = Notifier(model: model)
        model.activities = LiveActivities()
        model.askForNotifications()
        running = model
        #if DEBUG
        if let fixture = ProcessInfo.processInfo.environment["MOLF_DICTATION"] {
            model.record = recording(URL(fileURLWithPath: fixture))
            model.mayRecord = { true }
        }
        #endif
        return model
    }

    var host: HostInfo? {
        hosts.first { $0.id == currentID } ?? hosts.first
    }

    var front: SessionRef? {
        path.last
    }

    var rows: [SessionRow] {
        host.flatMap { sessions[$0.id] } ?? []
    }

    func row(_ ref: SessionRef) -> SessionRow? {
        sessions[ref.host]?.first { $0.id == ref.session }
    }

    private func refreshHosts() {
        let now = core.hosts()
        if now != hosts {
            hosts = now
        }
    }

    private func store(_ titled: [SessionRow], for host: String) {
        let list = titled.map(untitled)
        if sessions[host] != list {
            sessions[host] = list
        }
    }

    func hostsChanged() {
        refreshHosts()
        askForNotifications()
        let known = Set(hosts.map(\.id))
        if sessions.keys.contains(where: { !known.contains($0) }) {
            sessions = sessions.filter { known.contains($0.key) }
        }
        if let host, sessions[host.id] == nil {
            store(core.sessions(host: host.id), for: host.id)
        }
        refreshActivity()
    }

    func sessionsChanged(host: String) {
        let list = core.sessions(host: host)
        store(list, for: host)
        refreshHosts()
        for ref in asChat where ref.host == host && !canChat(ref) {
            closeChat(ref)
        }
        if let front, front.host == host, !list.contains(where: { $0.id == front.session }) {
            path = []
        }
        refreshActivity()
    }

    func refreshActivity(alert: ActivityAlert? = nil) {
        activities?.show(activityState(hosts: hosts, sessions: sessions), alert: alert)
    }

    func resume(_ ref: SessionRef, _ command: String) {
        core.text(host: ref.host, session: ref.session, text: command)
        core.key(host: ref.host, session: ref.session, key: "enter", mods: 0, text: nil)
    }

    func answer(_ ref: SessionRef) async {
        let away = inFront != true
        if away {
            core.foreground()
        }
        let deadline = Date.now.addingTimeInterval(10)
        while Date.now < deadline, !(hosts.first { $0.id == ref.host }?.state == .connected && row(ref) != nil) {
            try? await Task.sleep(for: .milliseconds(100))
        }
        core.key(host: ref.host, session: ref.session, key: "enter", mods: 0, text: nil)
        let answered = Date.now.addingTimeInterval(5)
        while Date.now < answered, row(ref)?.agent?.state == .waiting {
            try? await Task.sleep(for: .milliseconds(100))
        }
        await activities?.settled()
        if away {
            core.background()
        }
    }

    func screenChanged(host: String, session: UInt64) {
        guard front == SessionRef(host: host, session: session) else { return }
        screen = core.screen(host: host, session: session)
    }

    func settingsChanged(host: String) {
        if let rows = core.extraKeys(host: host) {
            extraKeys[host] = rows
        }
        voice[host] = core.voiceEnabled(host: host)
    }

    func select(_ host: String) {
        currentID = host
        store(core.sessions(host: host), for: host)
    }

    func open(_ ref: SessionRef) {
        select(ref.host)
        path = [ref]
    }

    private func showing(from old: SessionRef?) {
        if let old {
            core.detach(host: old.host, session: old.session)
            if asChat.contains(old) {
                core.chatClose(host: old.host, session: old.session)
            }
        }
        chat = nil
        screen = nil
        sticky = 0
        textLine = false
        if let ref = front {
            core.markSeen(host: ref.host, session: ref.session)
            core.attach(host: ref.host, session: ref.session, cols: cells.cols, rows: cells.rows)
            if asChat.contains(ref) {
                openChat(ref)
            }
        }
    }

    func canChat(_ ref: SessionRef) -> Bool {
        row(ref)?.agent?.chat == true
    }

    var showsChat: Bool {
        front.map { asChat.contains($0) && canChat($0) } ?? false
    }

    func toggleChat(_ ref: SessionRef) {
        if asChat.contains(ref) {
            closeChat(ref)
        } else if canChat(ref) {
            asChat.insert(ref)
            openChat(ref)
        }
    }

    private func openChat(_ ref: SessionRef) {
        core.chatOpen(host: ref.host, session: ref.session)
        chat = core.chat(host: ref.host, session: ref.session)
        chatCommands = core.chatCommands(host: ref.host, session: ref.session)
    }

    private func closeChat(_ ref: SessionRef) {
        asChat.remove(ref)
        core.chatClose(host: ref.host, session: ref.session)
        if front == ref {
            chat = nil
        }
    }

    func chatChanged(_ ref: SessionRef) {
        guard front == ref, asChat.contains(ref) else { return }
        chat = core.chat(host: ref.host, session: ref.session)
        let commands = core.chatCommands(host: ref.host, session: ref.session)
        if commands != chatCommands {
            chatCommands = commands
        }
    }

    func commands(matching draft: String) -> [ChatCommandRow] {
        guard draft.hasPrefix("/"), !draft.contains(where: \.isWhitespace) else { return [] }
        let typed = draft.dropFirst().lowercased()
        return Array(chatCommands.filter { $0.name.lowercased().hasPrefix(typed) }.prefix(8))
    }

    func sendToChat(_ text: String) {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let ref = front, !text.isEmpty else { return }
        core.chatSend(host: ref.host, session: ref.session, text: text)
    }

    func answerChat(allow: Bool) {
        guard let ref = front, let question = chat?.question else { return }
        core.chatAnswer(host: ref.host, session: ref.session, ask: question.id, allow: allow)
    }

    func chooseModel(_ name: String) {
        guard let ref = front else { return }
        core.chatModel(host: ref.host, session: ref.session, name: name)
    }

    func chooseEffort(_ level: String) {
        guard let ref = front else { return }
        core.chatEffort(host: ref.host, session: ref.session, level: level)
    }

    func interruptChat() {
        guard let ref = front else { return }
        core.chatInterrupt(host: ref.host, session: ref.session)
    }

    func resize(cols: UInt16, rows: UInt16) {
        cells = (cols, rows)
        guard let ref = front else { return }
        if screen == nil {
            core.attach(host: ref.host, session: ref.session, cols: cols, rows: rows)
        } else {
            core.resize(host: ref.host, session: ref.session, cols: cols, rows: rows)
        }
    }

    func rename(_ ref: SessionRef, to name: String?) {
        renaming = nil
        let name = name?.trimmingCharacters(in: .whitespacesAndNewlines)
        core.rename(host: ref.host, session: ref.session, name: name?.isEmpty == false ? name : nil)
    }

    func setPinned(_ ref: SessionRef, _ pinned: Bool) {
        core.setPinned(host: ref.host, session: ref.session, pinned: pinned)
    }

    func askStop(_ ref: SessionRef) {
        if row(ref)?.agent != nil {
            stopping = ref
        } else {
            stop(ref)
        }
    }

    func stop(_ ref: SessionRef) {
        stopping = nil
        if front == ref {
            path = []
        }
        core.stopSession(host: ref.host, session: ref.session)
    }

    func startReordering() {
        path = []
        reordering = true
    }

    func move(_ items: [Item], from source: IndexSet, to destination: Int) {
        guard let host = host?.id else { return }
        guard let (session, index, pinned) = dropped(items, from: source, to: destination) else {
            sessions[host] = sessions[host]
            return
        }
        var moved = items
        moved.move(fromOffsets: source, toOffset: destination)
        let divider = moved.firstIndex(of: .divider) ?? moved.count
        let byId = Dictionary(uniqueKeysWithValues: rows.map { ($0.id, $0) })
        sessions[host] = moved.enumerated().compactMap { offset, item in
            guard case .row(let id) = item, var row = byId[id] else { return nil }
            row.pinned = offset < divider
            return row
        }
        core.reorder(host: host, session: session, index: index, pinned: pinned)
    }

    @discardableResult
    func forget(_ host: String) -> Task<Void, Never> {
        showComputers = false
        let core = core
        return Task.detached {
            core.forget(host: host)
        }
    }

    @discardableResult
    func toggleDictation() -> Task<Void, Never> {
        guard let dictation else { return Task { await startDictation() } }
        if !dictation.transcribing {
            return stopDictation()
        }
        return Task {}
    }

    func startDictation() async {
        guard let ref = front, voice[ref.host] == true, dictation == nil, await mayRecord(), dictation == nil else { return }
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

    func dictationDone(text: String, delivered: Bool, notice code: String) {
        if !delivered, !text.isEmpty {
            keep(text)
        }
        dictation = nil
        notice = Notice(code: code)
    }

    func askForNotifications() {
        guard !asked, !hosts.isEmpty, let notifier else { return }
        asked = true
        notifier.ask()
    }

    func attention(_ ref: SessionRef, name: String, state: AgentDot) {
        guard notify.admits(state) else { return }
        let computer = hosts.first { $0.id == ref.host }.map(hostTitle) ?? ""
        let said = row(ref).map(status(of:)) ?? (state == .waiting ? .waiting : .finished(since: nil))
        notifier?.show(ref, name: name, body: notificationBody(said, computer: computer))
        refreshActivity(alert: ActivityAlert(title: name, body: alertBody(said)))
    }

    func keys(for host: String) -> [ExtraKeyRow] {
        extraKeys[host] ?? defaultExtraKeys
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

    func trace(_ message: String, level: String = "info") {
        core.log(level: level, message: message)
    }

    func attach(_ items: [PhotosPickerItem]) async {
        trace("attach: \(items.count) picked")
        var images: [UIImage] = []
        for (index, item) in items.enumerated() {
            let started = ContinuousClock.now
            do {
                guard let data = try await item.loadTransferable(type: Data.self) else {
                    trace("attach: item \(index) gave no data, types \(item.supportedContentTypes.map(\.identifier))", level: "warn")
                    continue
                }
                guard let image = UIImage(data: data) else {
                    trace("attach: item \(index) is not an image, \(data.count) bytes", level: "warn")
                    continue
                }
                trace("attach: item \(index) loaded \(data.count) bytes, \(pixels(image)) in \(started.duration(to: .now).milliseconds) ms")
                images.append(image)
            } catch {
                trace("attach: item \(index) did not load: \(error)", level: "warn")
            }
        }
        attach(images)
    }

    @discardableResult
    func attach(_ images: [UIImage]) -> Task<Void, Never> {
        guard let ref = front, !images.isEmpty else {
            trace("attach: nothing to send, front \(front == nil ? "none" : "set"), \(images.count) images", level: "warn")
            return Task {}
        }
        let core = core
        attaching += 1
        return Task.detached {
            for (index, image) in images.enumerated() {
                let started = ContinuousClock.now
                guard let data = attachable(image) else {
                    core.log(level: "warn", message: "attach: image \(index) did not shrink, \(pixels(image))")
                    continue
                }
                core.log(level: "info", message: "attach: image \(index) \(pixels(image)) shrunk to \(data.count) bytes in \(started.duration(to: .now).milliseconds) ms")
                guard core.attachImage(host: ref.host, session: ref.session, data: data, format: "jpg") else { break }
            }
            await MainActor.run { self.attaching -= 1 }
        }
    }

    func scroll(rows: Float, col: UInt16, row: UInt16) -> ScrollPosition? {
        guard let ref = front else { return nil }
        return core.scroll(host: ref.host, session: ref.session, rows: rows, col: col, row: row)
    }

    func settle() -> ScrollPosition? {
        guard let ref = front else { return nil }
        return core.scrollSettle(host: ref.host, session: ref.session)
    }

    func wordAt(row: UInt64, col: UInt16) -> CellRange? {
        guard let ref = front else { return nil }
        return core.wordAt(host: ref.host, session: ref.session, row: row, col: col)
    }

    func linkAt(row: UInt64, col: UInt16) -> LinkRange? {
        guard let ref = front else { return nil }
        return core.linkRangeAt(host: ref.host, session: ref.session, row: row, col: col)
    }

    func text(of range: CellRange) async -> String? {
        guard let ref = front else { return nil }
        let core = core
        return await Task.detached { core.copySelection(host: ref.host, session: ref.session, range: range) }.value
    }

    @discardableResult
    func copy(_ range: CellRange) -> Task<Void, Never> {
        Task {
            if let text = await text(of: range) {
                keep(text)
            }
        }
    }

    func submit(_ line: String) {
        guard let ref = front else { return }
        if !line.isEmpty {
            core.paste(host: ref.host, session: ref.session, text: line)
        }
        core.key(host: ref.host, session: ref.session, key: "enter", mods: 0, text: nil)
    }

    @discardableResult
    func newSession() -> Task<Void, Never> {
        let core = core
        let cells = cells
        guard let host = host?.id else { return Task {} }
        return Task.detached {
            let spawned = Result { try core.spawn(host: host, cols: cells.cols, rows: cells.rows) }
            await MainActor.run {
                switch spawned {
                case .success(let session): self.path = [SessionRef(host: host, session: session)]
                case .failure: self.notice = .failed
                }
            }
        }
    }

    @discardableResult
    func pair(link: String) -> Task<Void, Never> {
        let core = core
        pairing = true
        pairFailure = nil
        return Task.detached {
            let paired = Result { try core.pair(link: link) }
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
        monitor.start(queue: DispatchQueue(label: "molf.network"))
    }
}
