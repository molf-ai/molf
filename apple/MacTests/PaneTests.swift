import Foundation
import Testing
@testable import molf

struct PaneTests {
    @Test func splittingAlongTheSameAxisAddsASiblingNotALevel() {
        let one = Pane.session(1).splitting(1, with: 2, .across)
        #expect(one == .split(.across, [.session(1), .session(2)]))
        #expect(one.splitting(1, with: 3, .across) == .split(.across, [.session(1), .session(3), .session(2)]))
        #expect(one.splitting(2, with: 3, .down) == .split(.across, [.session(1), .split(.down, [.session(2), .session(3)])]))
    }

    @Test func removingCollapsesWhatIsLeftAlone() {
        let tree = Pane.split(.across, [.session(1), .split(.down, [.session(2), .session(3)])])
        #expect(tree.removing(2) == .split(.across, [.session(1), .session(3)]))
        #expect(tree.removing(1) == .split(.down, [.session(2), .session(3)]))
        #expect(Pane.session(1).removing(1) == nil)
        #expect(tree.removing(1)?.removing(2)?.removing(3) == nil)
    }

    @Test func aSplitLeftWithTheSameAxisAsItsParentMerges() {
        let tree = Pane.split(.across, [.session(1), .split(.down, [.session(2), .split(.across, [.session(3), .session(4)])])])
        #expect(tree.removing(2) == .split(.across, [.session(1), .session(3), .session(4)]))
    }

    @Test func theTreeSurvivesARoundTripAndKeepsItsOrder() throws {
        let tree = Pane.split(.down, [.session(7), .split(.across, [.session(8), .session(9)])])
        let back = try JSONDecoder().decode(Pane.self, from: JSONEncoder().encode(tree))
        #expect(back == tree)
        #expect(back.sessions == [7, 8, 9])
        #expect(back.replacing(8, with: 5).sessions == [7, 5, 9])
    }
}
