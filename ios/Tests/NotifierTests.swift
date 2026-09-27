import Foundation
import Testing

@MainActor
struct NotifierTests {
    let core = ScriptedCore()

    final class Fake: Notifying {
        var log: [String] = []
        func ask() { log.append("ask") }
        func show(_ ref: SessionRef, name: String, waiting: Bool, computer: String) {
            log.append("show \(ref.session) \(name) \(waiting) \(computer)")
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

    @Test func anAgentThatWaitsOrFinishesIsToldWithItsComputerAndTakenBack() {
        core.scriptedHosts = [hostInfo("h1", name: "workstation")]
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        let fake = Fake()
        model.notifier = fake
        model.attention(SessionRef(host: "h1", session: 2), name: "fix the tests", state: .waiting)
        model.attention(SessionRef(host: "h1", session: 3), name: "review", state: .done)
        #expect(fake.log == ["show 2 fix the tests true workstation", "show 3 review false workstation"])
    }

    @Test func withoutANotifierAttentionIsNothing() {
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        model.attention(SessionRef(host: "h1", session: 2), name: "x", state: .waiting)
    }
}
