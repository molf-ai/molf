import SwiftUI
import UIKit

final class RustStore: Storage {
    func load() -> Data? {
        UserDefaults.standard.data(forKey: "molf.stored")
    }

    func save(bytes: Data) {
        UserDefaults.standard.set(bytes, forKey: "molf.stored")
    }
}

final class CoreBridge: Listener {
    weak var model: MolfModel?

    private func hop(_ run: @escaping @MainActor (MolfModel) -> Void) {
        Task { @MainActor in
            if let model = self.model {
                run(model)
            }
        }
    }

    func hostsChanged() {
        hop { $0.refresh() }
    }

    func sessionsChanged(host: String) {
        hop { $0.refresh() }
    }

    func screenChanged(host: String, session: UInt64) {
        hop { $0.screenArrived(host: host, session: session) }
    }

    func settingsChanged(host: String) {
        hop { $0.loadExtraKeys(host: host) }
    }

    func notice(host: String, code: String) {
        hop { $0.status = code }
    }

    func attention(host: String, session: UInt64, name: String, state: AgentDot) {}

    func attentionGone(host: String, session: UInt64) {}

    func dictationDone(host: String, session: UInt64, text: String, delivered: Bool, notice: String) {}
}

@MainActor
final class MolfModel: ObservableObject {
    @Published var hosts: [HostInfo] = []
    @Published var sessionsByHost: [String: [SessionRow]] = [:]
    @Published var screens: [UInt64: ScreenSnapshot] = [:]
    @Published var extraRows: [ExtraKeyRow] = []
    @Published var status = ""
    @Published var autoOpen: UInt64?

    let core: Core

    init() {
        let bridge = CoreBridge()
        core = Core(storage: RustStore(), listener: bridge, deviceName: UIDevice.current.name)
        core.initLogging()
        bridge.model = self
        refresh()
    }

    func refresh() {
        hosts = core.hosts()
        for host in hosts {
            sessionsByHost[host.id] = core.sessions(host: host.id)
        }
    }

    func pair(from url: URL) {
        do {
            let id = try core.pair(link: url.absoluteString)
            status = "paired \(id.prefix(8))"
        } catch {
            status = "pairing failed: \(error)"
        }
        refresh()
    }

    func spawn(on host: String, cols: UInt16, rows: UInt16) {
        do {
            autoOpen = try core.spawn(host: host, cols: cols, rows: rows)
        } catch {
            status = "spawn failed: \(error)"
        }
        refresh()
    }

    func screenArrived(host: String, session: UInt64) {
        screens[session] = core.screen(host: host, session: session)
    }

    func attach(host: String, session: UInt64, cols: UInt16, rows: UInt16) {
        core.attach(host: host, session: session, cols: cols, rows: rows)
        screens[session] = core.screen(host: host, session: session)
    }

    func loadExtraKeys(host: String) {
        extraRows = core.extraKeys(host: host) ?? []
    }

    func submit(host: String, session: UInt64, line: String) {
        if !line.isEmpty {
            core.paste(host: host, session: session, text: line)
        }
        core.key(host: host, session: session, key: "enter", mods: 0, text: nil)
    }
}
