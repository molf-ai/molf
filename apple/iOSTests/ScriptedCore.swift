import Foundation

final class ScriptedCore: CoreProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var log: [String] = []
    var scriptedHosts: [HostInfo] = []
    var scriptedSessions: [String: [SessionRow]] = [:]
    var scriptedScreen: ScreenSnapshot?
    var scriptedExtraKeys: [ExtraKeyRow]?
    var scriptedVoice = false
    var spawned: Result<UInt64, CoreError> = .success(7)
    var paired: Result<String, CoreError> = .success("h1")
    var scrolled: ScrollPosition?
    var word: CellRange?
    var link: LinkRange?
    var copied: String?

    var calls: [String] {
        lock.withLock { log }
    }

    func clear() {
        lock.withLock { log = [] }
    }

    private func record(_ call: String) {
        lock.withLock { log.append(call) }
    }

    func background() { record("background") }
    func closeSession(host: String, session: UInt64) -> String? { record("close \(session)"); return nil }
    func connectLocal(dirsArgs: [String], daemon: String?, launchd: String?) { record("local") }
    func setColors(host: String, session: UInt64, colors: Colors) { record("colors \(session)") }
    func spawnIn(host: String, folder: String, cols: UInt16, rows: UInt16, colors: Colors?) throws -> UInt64 { try spawn(host: host, cols: cols, rows: rows) }
    func selectStart(host: String, session: UInt64, col: Float, row: UInt64, clicks: UInt8) -> SelectionSnapshot? { nil }
    func selectClear(host: String, session: UInt64) {}
    func linkAt(host: String, session: UInt64, col: Float, row: UInt64) -> String? { nil }
    func mouse(host: String, session: UInt64, kind: UInt8, button: UInt8, mods: UInt8, x: Float, y: Float, cellWidth: Float, cellHeight: Float) {}
    func openPairing(host: String) -> Pairing? { nil }
    func search(host: String, session: UInt64, query: String, backward: Bool) {}
    func searchClose(host: String, session: UInt64) {}
    func setSetting(file: SettingsFile, key: [String], value: String) -> String? { nil }
    func settings(file: SettingsFile) -> String { "{}" }
    func customTheme(text: String) -> CustomTheme? { nil }
    func shutdown(host: String) {}
    func shutdownAndWait(host: String) -> Bool { true }
    func takeOpened(host: String) -> [UInt64] { [] }
    func problems(host: String) -> [DaemonIssue] { [] }
    func restartSession(host: String, session: UInt64, folder: String?) {}
    func selectExtend(host: String, session: UInt64, col: Float, row: UInt64) -> SelectionSnapshot? { nil }
    func selectHold(host: String, session: UInt64, end: Bool) -> SelectionSnapshot? { nil }
    func selection(host: String, session: UInt64) -> SelectionSnapshot? { nil }
    func selectionTake(host: String, session: UInt64) -> SelectionRead? { nil }
    func selectionText(host: String, session: UInt64, read: SelectionRead) -> String? { nil }
    func selectWord(host: String, session: UInt64, col: Float, row: UInt64) -> SelectionSnapshot? { nil }
    func fingerprint() -> String? { nil }
    func foreground() { record("foreground") }
    func forget(host: String) { record("forget \(host)") }
    func hosts() -> [HostInfo] { scriptedHosts }
    func initLogging() {}
    func log(level: String, message: String) {}
    func markSeen(host: String, session: UInt64) { record("markSeen \(host) \(session)") }
    var scriptedChat: ChatSnapshot?
    func chatOpen(host: String, session: UInt64) { record("chatOpen \(host) \(session)") }
    func chatClose(host: String, session: UInt64) { record("chatClose \(host) \(session)") }
    func chat(host: String, session: UInt64) -> ChatSnapshot? { scriptedChat }
    var scriptedCommands: [ChatCommandRow] = []
    func chatCommands(host: String, session: UInt64) -> [ChatCommandRow] { scriptedCommands }
    func chatSend(host: String, session: UInt64, text: String) { record("chatSend \(host) \(session) \(text)") }
    func chatAnswer(host: String, session: UInt64, ask: String, allow: Bool) { record("chatAnswer \(host) \(session) \(ask) \(allow)") }
    func chatModel(host: String, session: UInt64, name: String) { record("chatModel \(host) \(session) \(name)") }
    func chatEffort(host: String, session: UInt64, level: String) { record("chatEffort \(host) \(session) \(level)") }
    func chatInterrupt(host: String, session: UInt64) { record("chatInterrupt \(host) \(session)") }
    func networkChanged() { record("networkChanged") }
    func pair(link: String) throws -> String {
        record("pair \(link)")
        return try paired.get()
    }
    func rename(host: String, session: UInt64, name: String?) { record("rename \(host) \(session) \(name ?? "nil")") }
    func reorder(host: String, session: UInt64, index: UInt32, pinned: Bool) {
        record("reorder \(host) \(session) \(index) \(pinned)")
    }
    func sessions(host: String) -> [SessionRow] { scriptedSessions[host] ?? [] }
    func setPinned(host: String, session: UInt64, pinned: Bool) { record("setPinned \(host) \(session) \(pinned)") }
    func spawn(host: String, cols: UInt16, rows: UInt16) throws -> UInt64 {
        record("spawn \(host) \(cols) \(rows)")
        return try spawned.get()
    }
    func start() { record("start") }
    func stop() { record("stop") }
    func stopSession(host: String, session: UInt64) { record("stopSession \(host) \(session)") }
    func dictationDiscard() { record("dictationDiscard") }
    func dictationFeed(pcm: Data) -> Float {
        record("dictationFeed \(pcm.count)")
        return 0.5
    }
    func dictationSeconds() -> Float { 1 }
    func dictationStart(host: String, session: UInt64) { record("dictationStart \(host) \(session)") }
    func dictationStop() { record("dictationStop") }
    func attach(host: String, session: UInt64, cols: UInt16, rows: UInt16) {
        record("attach \(host) \(session) \(cols) \(rows)")
    }
    func detach(host: String, session: UInt64) { record("detach \(host) \(session)") }
    func extraKey(host: String, session: UInt64, name: String, mods: UInt8) {
        record("extraKey \(host) \(session) \(name) \(mods)")
    }
    func extraKeys(host: String) -> [ExtraKeyRow]? { scriptedExtraKeys }
    func key(host: String, session: UInt64, key: String, mods: UInt8, text: String?) {
        record("key \(host) \(session) \(key) \(mods) \(text ?? "nil")")
    }
    func paste(host: String, session: UInt64, text: String) { record("paste \(host) \(session) \(text)") }
    func resize(host: String, session: UInt64, cols: UInt16, rows: UInt16) {
        record("resize \(host) \(session) \(cols) \(rows)")
    }
    func screen(host: String, session: UInt64) -> ScreenSnapshot? { scriptedScreen }
    func scroll(host: String, session: UInt64, rows: Float, col: UInt16, row: UInt16) -> ScrollPosition? {
        record("scroll \(host) \(session) \(rows) \(col) \(row)")
        return scrolled
    }
    func scrollSettle(host: String, session: UInt64) -> ScrollPosition? {
        record("scrollSettle \(host) \(session)")
        return scrolled
    }
    func text(host: String, session: UInt64, text: String) { record("text \(host) \(session) \(text)") }
    func voiceEnabled(host: String) -> Bool { scriptedVoice }
    func wordAt(host: String, session: UInt64, row: UInt64, col: UInt16) -> CellRange? {
        record("wordAt \(host) \(session) \(row) \(col)")
        return word
    }
    func linkRangeAt(host: String, session: UInt64, row: UInt64, col: UInt16) -> LinkRange? {
        record("linkRangeAt \(host) \(session) \(row) \(col)")
        return link
    }
    func attachImage(host: String, session: UInt64, data: Data, format: String) -> Bool {
        record("attachImage \(host) \(session) \(format)")
        return true
    }
    func copySelection(host: String, session: UInt64, range: CellRange) -> String? {
        record("copySelection \(host) \(session) \(range.startRow):\(range.startCol)-\(range.endRow):\(range.endCol)")
        return copied
    }
}

func hostInfo(_ id: String, name: String = "workstation", state: HostState = .connected, sessions: UInt32 = 0, needsYou: UInt32 = 0) -> HostInfo {
    HostInfo(id: id, name: name, addrs: ["192.168.1.20:7337"], state: state, sessions: sessions, waiting: 0, needsYou: needsYou)
}

func sessionRow(_ id: UInt64, name: String = "build", cwd: String = "/home/a", pinned: Bool = false, agent: AgentRow? = nil) -> SessionRow {
    SessionRow(id: id, incarnation: 1, name: name, cwd: cwd, pinned: pinned, running: true, agent: agent)
}

func snapshot(generation: UInt64 = 1) -> ScreenSnapshot {
    ScreenSnapshot(
        generation: generation, cols: 40, rows: [], firstRow: 0,
        position: ScrollPosition(top: 0, fraction: 0), cursor: nil, fg: 0, bg: 0,
        scrollTotal: 20, scrollOffset: 0, scrollLen: 20, mouse: false
    )
}
