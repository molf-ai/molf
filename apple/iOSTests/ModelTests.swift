import Foundation
import Testing

@MainActor
struct ModelTests {
    let core = ScriptedCore()

    func model(hosts: [HostInfo] = [hostInfo("h1")], sessions: [String: [SessionRow]] = ["h1": [sessionRow(1), sessionRow(2)]]) -> Model {
        core.scriptedHosts = hosts
        core.scriptedSessions = sessions
        return Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
    }

    @Test func startsOnTheFirstHostWithItsSessions() {
        let model = model()
        #expect(model.host?.id == "h1")
        #expect(model.rows.map(\.id) == [1, 2])
    }

    @Test func aChosenHostIsRemembered() {
        let defaults = UserDefaults(suiteName: UUID().uuidString)!
        core.scriptedHosts = [hostInfo("h1"), hostInfo("h2")]
        Model(core: core, defaults: defaults).select("h2")
        #expect(Model(core: core, defaults: defaults).host?.id == "h2")
    }

    @Test func openingASessionMarksItSeenAndAttachesAtTheLastSize() {
        let model = model()
        model.path = [SessionRef(host: "h1", session: 2)]
        #expect(core.calls == ["markSeen h1 2", "attach h1 2 40 20"])
    }

    @Test func goingBackDetaches() {
        let model = model()
        model.path = [SessionRef(host: "h1", session: 2)]
        core.clear()
        model.path = []
        #expect(core.calls == ["detach h1 2"])
    }

    @Test func aSizeBeforeTheFirstScreenAttachesAndAfterItResizes() {
        let model = model()
        model.path = [SessionRef(host: "h1", session: 1)]
        core.clear()
        model.resize(cols: 50, rows: 30)
        core.scriptedScreen = snapshot()
        model.screenChanged(host: "h1", session: 1)
        model.resize(cols: 51, rows: 30)
        #expect(core.calls == ["attach h1 1 50 30", "resize h1 1 51 30"])
    }

    @Test func aScreenIsTakenOnlyForTheSessionInFront() {
        let model = model()
        core.scriptedScreen = snapshot()
        model.screenChanged(host: "h1", session: 1)
        #expect(model.screen == nil)
        model.path = [SessionRef(host: "h1", session: 1)]
        model.screenChanged(host: "h1", session: 1)
        #expect(model.screen?.generation == 1)
    }

    @Test func theSessionInFrontEndingBringsTheListBack() {
        let model = model()
        model.path = [SessionRef(host: "h1", session: 2)]
        core.scriptedSessions["h1"] = [sessionRow(1)]
        model.sessionsChanged(host: "h1")
        #expect(model.path.isEmpty)
        #expect(model.rows.map(\.id) == [1])
    }

    @Test func anotherHostsListLeavesTheFrontAlone() {
        let model = model(hosts: [hostInfo("h1"), hostInfo("h2")])
        model.path = [SessionRef(host: "h1", session: 2)]
        core.scriptedSessions["h2"] = [sessionRow(9)]
        model.sessionsChanged(host: "h2")
        #expect(model.path == [SessionRef(host: "h1", session: 2)])
        #expect(model.sessions["h2"]?.map(\.id) == [9])
    }

    @Test func settingsAreKeptPerHost() {
        let model = model()
        core.scriptedExtraKeys = [ExtraKeyRow(keys: [ExtraKeyInfo(key: "esc", popup: nil, role: .engine)])]
        core.scriptedVoice = true
        model.settingsChanged(host: "h1")
        core.scriptedExtraKeys = nil
        model.settingsChanged(host: "h1")
        #expect(model.extraKeys["h1"]?.first?.keys.first?.key == "esc")
        #expect(model.voice["h1"] == true)
    }

    @Test func aLineIsPastedThenEntered() {
        let model = model()
        model.path = [SessionRef(host: "h1", session: 1)]
        core.clear()
        model.submit("ls")
        model.submit("")
        #expect(core.calls == ["paste h1 1 ls", "key h1 1 enter 0 nil", "key h1 1 enter 0 nil"])
    }

    @Test func aNewSessionIsSpawnedAtTheLastSizeAndOpened() async {
        let model = model()
        await model.newSession().value
        #expect(core.calls.first == "spawn h1 40 20")
        #expect(model.path == [SessionRef(host: "h1", session: 7)])
    }

    @Test func aRefusedSpawnSaysSo() async {
        let model = model()
        core.spawned = .failure(.Failed(message: "no"))
        await model.newSession().value
        #expect(model.path.isEmpty)
        #expect(model.notice == .failed)
    }

    @Test func aPairedHostBecomesCurrent() async {
        let model = model(hosts: [])
        model.showPair = true
        core.scriptedHosts = [hostInfo("h1"), hostInfo("h2")]
        core.paired = .success("h2")
        await model.pair(link: "molf://pair?x").value
        #expect(model.host?.id == "h2")
        #expect(!model.showPair)
        #expect(!model.pairing)
    }

    @Test(arguments: [
        (CoreError.NotAPairingLink(message: ""), PairFailure.notALink),
        (.Unreachable(message: ""), .unreachable),
        (.PairingRefused(message: ""), .refused),
        (.Failed(message: ""), .failed),
    ])
    func aFailedPairingSaysWhy(error: CoreError, failure: PairFailure) async {
        let model = model(hosts: [])
        model.showPair = true
        core.paired = .failure(error)
        await model.pair(link: "x").value
        #expect(model.pairFailure == failure)
        #expect(model.showPair)
    }

    @Test(arguments: [
        ("no_such_session", Notice.sessionGone),
        ("failed", .failed),
        ("stale", .selectionMoved),
        ("voice_nothing_heard", .nothingHeard),
        ("voice_terminal_gone", .dictationTargetGone),
        ("voice_no_api_key", .noApiKey),
        ("voice_disabled", .voiceOff),
        ("voice_too_long", .tooLong),
        ("voice_refused", .speechRefused),
        ("voice_failed", .speechFailed),
        ("input_rejected", .inputRejected),
        ("anything else", .inputRejected),
    ])
    func noticesComeFromCodes(code: String, notice: Notice) {
        #expect(Notice(code: code) == notice)
    }

    @Test func anEmptyCodeIsNoNotice() {
        #expect(Notice(code: "") == nil)
    }

    @Test(arguments: [
        (["192.168.1.20:7337"], "192.168.1.20"),
        (["[fd7a::1]:7337", "10.0.0.2:7337"], "fd7a::1"),
        (["laptop"], "laptop"),
    ])
    func theFirstAddressIsShownWithoutItsPort(addrs: [String], shown: String) {
        #expect(address(of: addrs) == shown)
    }

    @Test func aSystemAlertAtLaunchStillConnectsAndEachTripIsToldOnce() {
        let model = model()
        core.clear()
        model.phase(.inactive)
        model.phase(.active)
        model.phase(.inactive)
        model.phase(.background)
        model.phase(.background)
        model.phase(.active)
        #expect(core.calls == ["foreground", "background", "foreground"])
    }
}
