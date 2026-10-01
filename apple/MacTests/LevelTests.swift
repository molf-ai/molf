import Testing
@testable import molf

struct LevelTests {
    @Test func loudnessSpansFiftyDecibels() {
        #expect(loudness(0) == 0)
        #expect(loudness(1) == 1)
        #expect(loudness(2) == 1)
        #expect(abs(loudness(0.1) - 0.6) < 0.0001)
        #expect(abs(loudness(0.01) - 0.2) < 0.0001)
        #expect(loudness(0.001) == 0)
    }
}
