import Foundation
import Testing

@MainActor
struct NotifierTests {
    let core = ScriptedCore()

    final class Fake: Notifying {
        var log: [String] = []
        func ask() { log.append("ask") }
        func show(_ ref: SessionRef, name: String, body: LocalizedStringResource) {
            log.append("show \(ref.session) \(name): \(String(localized: body))")
        }
        func retract(_ ref: SessionRef) { log.append("retract \(ref.session)") }
    }

    @Test func permissionIsAskedOnceTheFirstComputerIsThere() {
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        let fake = Fake()
        model.notifier = fake
        model.hostsChanged()
        #expect(fake.log.isEmpty)
        core.scriptedHosts = [hostInfo("h1")]
        model.hostsChanged()
        model.hostsChanged()
        #expect(fake.log == ["ask"])
    }

    @Test func aNotificationSaysWhatTheAgentAsksAndOnWhichComputer() {
        core.scriptedHosts = [hostInfo("h1", name: "workstation")]
        let ask = AgentRow(name: "claude", state: .waiting, seen: false, ask: .edit(path: "/p/src/remote.rs"))
        core.scriptedSessions["h1"] = [sessionRow(2, agent: ask), sessionRow(4)]
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        let fake = Fake()
        model.notifier = fake
        model.sessionsChanged(host: "h1")
        model.attention(SessionRef(host: "h1", session: 2), name: "fix the tests", state: .waiting)
        model.attention(SessionRef(host: "h1", session: 3), name: "review", state: .done)
        model.attention(SessionRef(host: "h1", session: 4), name: "build", state: .waiting)
        #expect(fake.log == [
            "show 2 fix the tests: Asks to edit remote.rs · workstation",
            "show 3 review: Finished · workstation",
            "show 4 build: Waiting for you · workstation",
        ])
    }

    @Test(arguments: [
        (NotifyMode.done, ["show 1 a: Waiting for you · workstation", "show 2 b: Finished · workstation"]),
        (.waiting, ["show 1 a: Waiting for you · workstation"]),
        (.never, []),
    ])
    func theModeChosenInSettingsDecidesWhatIsTold(mode: NotifyMode, told: [String]) {
        core.scriptedHosts = [hostInfo("h1", name: "workstation")]
        let defaults = UserDefaults(suiteName: UUID().uuidString)!
        Model(core: core, defaults: defaults).notify = mode
        let model = Model(core: core, defaults: defaults)
        let fake = Fake()
        model.notifier = fake
        model.attention(SessionRef(host: "h1", session: 1), name: "a", state: .waiting)
        model.attention(SessionRef(host: "h1", session: 2), name: "b", state: .done)
        #expect(model.notify == mode)
        #expect(fake.log == told)
    }

    @Test func withoutANotifierAttentionIsNothing() {
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        model.attention(SessionRef(host: "h1", session: 2), name: "x", state: .waiting)
    }
}
