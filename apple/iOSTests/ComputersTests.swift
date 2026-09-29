import Foundation
import Testing

@MainActor
struct ComputersTests {
    let core = ScriptedCore()

    @Test(arguments: [
        (HostState.offline, [UInt32](), Subtitle.unreachable),
        (.connecting, [], .connecting),
        (.connected, [], .address("192.168.1.20")),
        (.connected, [0, 0], .address("192.168.1.20")),
        (.connected, [1, 0], .needsYou("laptop1")),
        (.connected, [2, 1], .manyNeedYou(2)),
        (.offline, [1], .unreachable),
    ])
    func theSubtitleSaysTheMostPressingThing(state: HostState, others: [UInt32], expected: Subtitle) {
        let current = hostInfo("h0", state: state, needsYou: 3)
        let hosts = [current] + others.enumerated().map { hostInfo("h\($0.offset + 1)", name: "laptop\($0.offset + 1)", needsYou: $0.element) }
        #expect(subtitle(of: current, among: hosts) == expected)
    }

    @Test(arguments: [
        (HostState.offline, UInt32(2), HostLine.unreachable),
        (.connected, 2, .needsYou(2, sessions: 5)),
        (.connecting, 0, .address("192.168.1.20", sessions: 5)),
        (.connected, 0, .address("192.168.1.20", sessions: 5)),
    ])
    func aComputerLineIsItsStateThenWhoNeedsYouThenItsAddress(state: HostState, needsYou: UInt32, expected: HostLine) {
        #expect(hostLine(hostInfo("h1", state: state, sessions: 5, needsYou: needsYou)) == expected)
    }

    @Test func theLinesReadAsTheDesignWrites() {
        #expect(String(localized: .hostNeedsYou(computer: "laptop")) == "laptop needs you")
        #expect(String(localized: .computersNeedYou(count: 2)) == "2 computers need you")
        #expect(String(localized: .hostNeedsYouLine(count: 1, sessions: 3)) == "1 needs you · 3 sessions")
        #expect(String(localized: .hostNeedsYouLine(count: 2, sessions: 5)) == "2 need you · 5 sessions")
    }

    let items: [Item] = [.pinnedTitle, .row(1), .divider, .row(2), .row(3)]

    @Test func aRowDraggedUpOneLandsAtTheIndexItTakes() {
        let landed = dropped(items, from: [4], to: 3)
        #expect(landed?.session == 3 && landed?.index == 1 && landed?.pinned == false)
    }

    @Test func crossingTheDividerPinsAndUnpins() {
        let pinned = dropped(items, from: [3], to: 2)
        #expect(pinned?.session == 2 && pinned?.index == 1 && pinned?.pinned == true)
        let loose = dropped(items, from: [1], to: 5)
        #expect(loose?.session == 1 && loose?.index == 2 && loose?.pinned == false)
    }

    @Test func aRowPutBackWhereItWasSendsNothing() {
        #expect(dropped(items, from: [3], to: 3) == nil)
        #expect(dropped(items, from: [3], to: 4) == nil)
        #expect(dropped(items, from: [2], to: 0) == nil)
        #expect(dropped(items, from: [0], to: 3) == nil)
    }

    @Test func theListShowsTheDropAtOnceAndTheDaemonHearsIt() {
        core.scriptedHosts = [hostInfo("h1")]
        core.scriptedSessions = ["h1": [sessionRow(1, pinned: true), sessionRow(2), sessionRow(3)]]
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        core.clear()
        let items = reorderItems(model.rows)
        #expect(items == self.items)
        model.move(items, from: [4], to: 2)
        #expect(model.rows.map(\.id) == [1, 3, 2])
        #expect(model.rows.map(\.pinned) == [true, true, false])
        #expect(core.calls == ["reorder h1 3 1 true"])
    }

    @Test func reorderingFromTheTerminalGoesBackToTheList() {
        core.scriptedHosts = [hostInfo("h1")]
        core.scriptedSessions = ["h1": [sessionRow(1), sessionRow(2)]]
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        model.path = [SessionRef(host: "h1", session: 1)]
        model.startReordering()
        #expect(model.path.isEmpty)
        #expect(model.reordering)
    }

    @Test func forgettingClosesTheSheetAndTellsTheCore() async {
        core.scriptedHosts = [hostInfo("h1")]
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        model.showComputers = true
        await model.forget("h1").value
        #expect(!model.showComputers)
        #expect(core.calls == ["forget h1"])
    }
}
