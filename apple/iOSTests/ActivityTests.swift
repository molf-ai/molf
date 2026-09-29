import Foundation
import Testing

@MainActor
struct ActivityTests {
    let core = ScriptedCore()

    final class Fake: ActivityShowing {
        var shown: [AgentsActivity.ContentState?] = []
        var alerts: [String] = []

        func show(_ state: AgentsActivity.ContentState?, alert: ActivityAlert?) {
            shown.append(state)
            if let alert {
                alerts.append("\(alert.title): \(String(localized: alert.body))")
            }
        }

        func settled() async {}
    }

    private func agent(_ state: AgentDot, seen: Bool = false, ask: AgentAsk? = nil, since: UInt64 = 100) -> AgentRow {
        AgentRow(name: "claude", state: state, seen: seen, ask: ask, since: since)
    }

    @Test func nothingWorkingAndNothingWaitingShowsNoActivity() {
        let hosts = [hostInfo("h1")]
        let quiet = ["h1": [sessionRow(1), sessionRow(2, agent: agent(.done, seen: true)), sessionRow(3, agent: agent(.present))]]
        #expect(activityState(hosts: hosts, sessions: quiet) == nil)
    }

    @Test func aWaitingAgentComesBeforeAFinishedOneAndTheNewestFirst() {
        let hosts = [hostInfo("h1", name: "workstation"), hostInfo("h2", name: "laptop")]
        let sessions = [
            "h1": [
                sessionRow(1, name: "review", agent: agent(.done, since: 900)),
                sessionRow(2, name: "fix the tests", cwd: "/p/molf", agent: agent(.waiting, ask: .edit(path: "/p/molf/molf-daemon/src/remote.rs"), since: 500)),
                sessionRow(3, name: "nixos", agent: agent(.working)),
            ],
            "h2": [sessionRow(4, name: "deploy", agent: agent(.waiting, ask: .run(command: "./deploy.sh"), since: 400))],
        ]
        let state = activityState(hosts: hosts, sessions: sessions)
        #expect(state?.needing == 3)
        #expect(state?.working == ["nixos"])
        #expect(state?.focus == AgentsActivity.Focus(
            host: "h1", session: 2, name: "fix the tests", computer: "workstation",
            question: .edit("molf-daemon/src/remote.rs"), since: Date(timeIntervalSince1970: 500)
        ))
    }

    @Test func onlyWorkingAgentsShowAnActivityWithoutAFocus() {
        let state = activityState(hosts: [hostInfo("h1")], sessions: ["h1": [sessionRow(1, name: "logs", agent: agent(.working))]])
        #expect(state == AgentsActivity.ContentState(focus: nil, needing: 0, working: ["logs"]))
    }

    @Test(arguments: [
        ("/p/molf/src/a.rs", "/p/molf", "src/a.rs"),
        ("/p/molf/src/a.rs", "/p/molf/", "src/a.rs"),
        ("/etc/hosts", "/p/molf", "/etc/hosts"),
        ("/p/molfish/a.rs", "/p/molf", "/p/molfish/a.rs"),
    ])
    func aFileIsNamedFromTheSessionsFolder(path: String, folder: String, shown: String) {
        #expect(relative(path, to: folder) == shown)
    }

    @Test func openingASessionFromTheActivityRoundTrips() {
        let url = openURL(host: "ab cd", session: 42)
        #expect(opened(url)! == ("ab cd", 42))
        #expect(opened(URL(string: "molf://pair?addr=1")!) == nil)
    }

    @Test func aTurnThatFinishesUpdatesTheActivityWithAnAlert() {
        core.scriptedHosts = [hostInfo("h1", name: "workstation")]
        core.scriptedSessions["h1"] = [sessionRow(1, name: "review", agent: agent(.done))]
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        let fake = Fake()
        model.activities = fake
        model.sessionsChanged(host: "h1")
        model.attention(SessionRef(host: "h1", session: 1), name: "review", state: .done)
        #expect(fake.shown.last??.focus?.question == .finished)
        #expect(fake.alerts == ["review: Finished"])
    }

    @Test func yesFromTheLockScreenWakesTheAppSendsEnterAndLetsItSleep() async {
        core.scriptedHosts = [hostInfo("h1")]
        core.scriptedSessions["h1"] = [sessionRow(7, agent: agent(.waiting, ask: .run(command: "cargo test")))]
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        model.sessionsChanged(host: "h1")
        core.clear()
        Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(200))
            core.scriptedSessions["h1"] = [sessionRow(7, agent: agent(.working))]
            model.sessionsChanged(host: "h1")
        }
        let started = Date.now
        await model.answer(SessionRef(host: "h1", session: 7))
        #expect(Date.now.timeIntervalSince(started) < 3, "Yes waits for the answer to land, not for its deadline")
        #expect(core.calls == ["foreground", "key h1 7 enter 0 nil", "background"])
    }
}
