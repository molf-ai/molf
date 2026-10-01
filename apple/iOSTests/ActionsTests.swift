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
        (AgentDot.waiting, false, true),
        (.waiting, true, true),
        (.done, false, true),
        (.done, true, false),
        (.working, false, false),
        (.present, false, false),
        (.unknown, false, false),
    ])
    func oneBlueDotMeansYourTurn(state: AgentDot, seen: Bool, dot: Bool) {
        #expect(needsYou(AgentRow(name: "claude", state: state, seen: seen)) == dot)
    }

    @Test(arguments: [
        (AgentDot.waiting, false, Signal.waiting),
        (.working, false, .working),
        (.done, false, .finished),
        (.done, true, .quiet),
        (.present, false, .quiet),
    ])
    func eachStateOfAnAgentHasItsOwnBadge(state: AgentDot, seen: Bool, badge: Signal) {
        #expect(signal(AgentRow(name: "claude", state: state, seen: seen)) == badge)
    }

    @Test func aTabShowsItsMostUrgentAgent() {
        #expect([Signal.working, .waiting, .finished].max() == .waiting)
        #expect([Signal.quiet, .working].max() == .working)
    }

    @Test func theTerminalTitleIsNotPartOfTheList() {
        var row = sessionRow(1)
        row.title = "✳ Fix the build"
        #expect(untitled(row) == sessionRow(1))
    }

    @Test func theLineUnderASessionSaysWhatItsAgentIsDoing() {
        let agent = { (state: AgentDot, ask: AgentAsk?) in AgentRow(name: "claude", state: state, seen: false, ask: ask, since: 100) }
        #expect(status(of: sessionRow(1, agent: agent(.waiting, .edit(path: "/p/molf-daemon/src/remote.rs")))) == .asksToEdit(file: "remote.rs"))
        #expect(status(of: sessionRow(1, agent: agent(.waiting, .run(command: "./deploy.sh")))) == .asksToRun(command: "./deploy.sh"))
        #expect(status(of: sessionRow(1, agent: agent(.waiting, nil))) == .waiting)
        #expect(status(of: sessionRow(1, agent: agent(.working, nil))) == .working)
        #expect(status(of: sessionRow(1, agent: agent(.done, nil))) == .finished(since: Date(timeIntervalSince1970: 100)))
        #expect(status(of: sessionRow(1, cwd: "/home/a/nixos", agent: agent(.present, nil))) == .folder("/home/a/nixos"))
        #expect(status(of: sessionRow(1, cwd: "/home/a")) == .folder("/home/a"))
    }

    @Test func finishedSaysHowLongAgoInWords() {
        let now = Date(timeIntervalSince1970: 1_000_000)
        #expect(ago(now.addingTimeInterval(-240), now: now) == "4 min. ago")
        #expect(ago(now.addingTimeInterval(-240), now: now, style: .abbreviated) == "4m ago")
        #expect(ago(now.addingTimeInterval(5), now: now) == "now")
        #expect(String(localized: .finishedAgo(time: "4 min. ago")) == "Finished · 4 min. ago")
        #expect(String(localized: .asksToEdit(file: "remote.rs")) == "Asks to edit remote.rs")
    }
}
