import AppKit
import Testing
@testable import molf

private func row(_ id: UInt64, _ state: AgentDot?, running: Bool = true) -> SessionRow {
    SessionRow(id: id, incarnation: 1, name: "s\(id)", cwd: "/tmp", pinned: false, running: running, agent: state.map { AgentRow(name: "claude", state: $0, seen: false) })
}

private final class Recorder: NSObject, NSWindowDelegate {
    var resized = 0
    var shouldClose = true

    func windowDidResize(_ notification: Notification) {
        resized += 1
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        shouldClose
    }
}

@MainActor
struct LeavingTests {
    @Test func onlyWorkingAndWaitingAgentsHoldAWindow() {
        let rows: [UInt64: SessionRow] = [1: row(1, .working), 2: row(2, .waiting), 3: row(3, .done), 4: row(4, nil), 5: row(5, .present)]
        #expect(countBusyAgents([1, 2, 3, 4, 5], rows: { rows[$0] }) == 2)
        #expect(countBusyAgents([3, 4], rows: { rows[$0] }) == 0)
    }

    @Test func quitAsksOnlyWhileASessionRuns() {
        #expect(shouldAskQuit([row(1, nil), row(2, nil, running: false)]))
        #expect(!shouldAskQuit([row(1, nil, running: false)]))
        #expect(!shouldAskQuit([]))
    }

    @Test func theGuardForwardsEverythingButTheQuestion() {
        let inner = Recorder()
        var asked = false
        let closeGuard = CloseGuard(inner: inner) { _ in asked = true; return false }
        let window = NSWindow()
        #expect(closeGuard.responds(to: #selector(NSWindowDelegate.windowDidResize(_:))))
        #expect(!closeGuard.responds(to: #selector(NSWindowDelegate.windowDidMove(_:))))
        (closeGuard as NSWindowDelegate).windowDidResize?(Notification(name: NSWindow.didResizeNotification))
        #expect(inner.resized == 1)
        #expect(!closeGuard.windowShouldClose(window))
        #expect(asked)

        let open = CloseGuard(inner: inner) { _ in true }
        #expect(open.windowShouldClose(window))
        inner.shouldClose = false
        #expect(!open.windowShouldClose(window))
    }
}
