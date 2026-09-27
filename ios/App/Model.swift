import Foundation
import Network
import Observation
import SwiftUI
import UIKit

struct SessionRef: Hashable {
    let host: String
    let session: UInt64
}

enum Sheet: String, Identifiable {
    case pair

    var id: String { rawValue }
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
    func screenChanged(host: String, session: UInt64) { hop { $0.screenChanged(host: host, session: session) } }
    func settingsChanged(host: String) { hop { $0.settingsChanged(host: host) } }
    func notice(host: String, code: String) { hop { $0.notice = Notice(code: code) } }
    func attention(host: String, session: UInt64, name: String, state: AgentDot) {}
    func attentionGone(host: String, session: UInt64) {}
    func dictationDone(host: String, session: UInt64, text: String, delivered: Bool, notice: String) {}
}

@Observable @MainActor
final class Model {
    @ObservationIgnored let core: any CoreProtocol
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored var keep: (String) -> Void = { UIPasteboard.general.string = $0 }
    @ObservationIgnored private var cells: (cols: UInt16, rows: UInt16) = (40, 20)
    @ObservationIgnored private var network: NetworkWatch?

    var hosts: [HostInfo] = []
    var sessions: [String: [SessionRow]] = [:]
    var currentID: String? {
        didSet { defaults.set(currentID, forKey: "host") }
    }
    var path: [SessionRef] = [] {
        didSet {
            if oldValue.last != path.last {
                showing(from: oldValue.last)
            }
        }
    }
    var screen: ScreenSnapshot?
    var extraKeys: [String: [ExtraKeyRow]] = [:]
    var voice: [String: Bool] = [:]
    var sticky: UInt8 = 0
    var textLine = false
    var notice: Notice?
    var sheet: Sheet?
    var pairing = false
    var pairFailure: PairFailure?

    init(core: any CoreProtocol, defaults: UserDefaults = .standard) {
        self.core = core
        self.defaults = defaults
        currentID = defaults.string(forKey: "host")
        hosts = core.hosts()
        if let host {
            sessions[host.id] = core.sessions(host: host.id)
        }
    }

    static func live() -> Model {
        let bridge = CoreBridge()
        let core = Core(storage: KeychainStorage(), listener: bridge, deviceName: UIDevice.current.name)
        core.initLogging()
        let model = Model(core: core)
        bridge.model = model
        model.network = NetworkWatch { core.networkChanged() }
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

    func hostsChanged() {
        hosts = core.hosts()
        let known = Set(hosts.map(\.id))
        sessions = sessions.filter { known.contains($0.key) }
        if let host, sessions[host.id] == nil {
            sessions[host.id] = core.sessions(host: host.id)
        }
    }

    func sessionsChanged(host: String) {
        let list = core.sessions(host: host)
        sessions[host] = list
        hosts = core.hosts()
        if let front, front.host == host, !list.contains(where: { $0.id == front.session }) {
            path = []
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
        sessions[host] = core.sessions(host: host)
    }

    func open(_ ref: SessionRef) {
        select(ref.host)
        path = [ref]
    }

    private func showing(from old: SessionRef?) {
        if let old {
            core.detach(host: old.host, session: old.session)
        }
        screen = nil
        sticky = 0
        textLine = false
        if let ref = front {
            core.markSeen(host: ref.host, session: ref.session)
            core.attach(host: ref.host, session: ref.session, cols: cells.cols, rows: cells.rows)
        }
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

    @discardableResult
    func copy(_ range: CellRange) -> Task<Void, Never> {
        guard let ref = front else { return Task {} }
        let core = core
        return Task.detached {
            let text = core.copySelection(host: ref.host, session: ref.session, range: range)
            await MainActor.run {
                if let text {
                    self.keep(text)
                }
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
                    self.hosts = core.hosts()
                    self.select(host)
                    self.sheet = nil
                case .failure(let error):
                    self.pairFailure = PairFailure(error)
                }
            }
        }
    }

    func phase(_ phase: ScenePhase) {
        switch phase {
        case .active: core.foreground()
        case .background: core.background()
        default: break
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
