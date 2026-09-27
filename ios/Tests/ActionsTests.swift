import Foundation
import Testing

@MainActor
struct ActionsTests {
    let core = ScriptedCore()
    let agent = AgentRow(name: "claude", state: .waiting, seen: false)

    func model() -> Model {
        core.scriptedHosts = [hostInfo("h1")]
        core.scriptedSessions = ["h1": [sessionRow(1), sessionRow(2, name: "fix the tests", agent: agent)]]
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        core.clear()
        return model
    }

    @Test func aShellStopsWithoutAQuestion() {
        let model = model()
        model.askStop(SessionRef(host: "h1", session: 1))
        #expect(model.stopping == nil)
        #expect(core.calls == ["stopSession h1 1"])
    }

    @Test func aSessionWithAnAgentAsksFirst() {
        let model = model()
        let ref = SessionRef(host: "h1", session: 2)
        model.askStop(ref)
        #expect(model.stopping == ref)
        #expect(core.calls.isEmpty)
        model.stop(ref)
        #expect(model.stopping == nil)
        #expect(core.calls == ["stopSession h1 2"])
    }

    @Test func stoppingTheSessionInFrontGoesBackFirst() {
        let model = model()
        let ref = SessionRef(host: "h1", session: 1)
        model.path = [ref]
        core.clear()
        model.stop(ref)
        #expect(model.path.isEmpty)
        #expect(core.calls == ["detach h1 1", "stopSession h1 1"])
    }

    @Test(arguments: [("  build  ", "build"), ("", "nil"), ("   ", "nil")])
    func aNameIsTrimmedAndAnEmptyOneGivesTheAutomaticNameBack(typed: String, sent: String) {
        let model = model()
        let ref = SessionRef(host: "h1", session: 1)
        model.renaming = ref
        model.rename(ref, to: typed)
        #expect(model.renaming == nil)
        #expect(core.calls == ["rename h1 1 \(sent)"])
    }

    @Test func pinningGoesToTheSessionsHost() {
        let model = model()
        model.setPinned(SessionRef(host: "h1", session: 2), true)
        #expect(core.calls == ["setPinned h1 2 true"])
    }

    @Test(arguments: [
        (AgentDot.waiting, false, Dot?.some(.waiting)),
        (.working, false, .working),
        (.done, false, .done),
        (.done, true, nil),
        (.present, false, nil),
        (.unknown, false, nil),
    ])
    func theDotFollowsTheDesign(state: AgentDot, seen: Bool, dot: Dot?) {
        #expect(Dot(AgentRow(name: "claude", state: state, seen: seen)) == dot)
    }
}
