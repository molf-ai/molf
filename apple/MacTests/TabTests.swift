import AppKit
import Testing
@testable import molf

@MainActor
struct TabTests {
    private let order = (0..<5).map { _ in UUID() }

    @Test func tabsToTheRightAreEverythingAfterTheClickedOne() {
        #expect(rightOf(order[2], in: order) == Array(order[3...]))
        #expect(rightOf(order[4], in: order).isEmpty)
        #expect(rightOf(UUID(), in: order).isEmpty)
    }

    @Test func tabsSavedWithoutAPlaceStillLoadAndPlacesRoundTrip() throws {
        let plain = try JSONDecoder().decode(Tab.self, from: JSONEncoder().encode(Tab(tree: .session(7), focus: 7)))
        #expect(plain.place == nil)
        let placed = Tab(tree: .session(7), focus: 7, place: 3)
        #expect(try JSONDecoder().decode(Tab.self, from: JSONEncoder().encode(placed)) == placed)
    }
}
