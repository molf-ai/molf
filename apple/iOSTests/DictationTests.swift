import Foundation
import Testing

@MainActor
struct DictationTests {
    let core = ScriptedCore()

    final class Fake: @unchecked Sendable {
        var feed: (@Sendable (Data) -> Void)?
        var stopped = false
    }

    func open(voice: Bool = true) -> (Model, Fake) {
        core.scriptedHosts = [hostInfo("h1")]
        core.scriptedSessions = ["h1": [sessionRow(1)]]
        core.scriptedVoice = voice
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        let fake = Fake()
        model.record = { feed in
            fake.feed = feed
            return { fake.stopped = true }
        }
        model.mayRecord = { true }
        model.settingsChanged(host: "h1")
        model.path = [SessionRef(host: "h1", session: 1)]
        core.clear()
        return (model, fake)
    }

    @Test func aHostWithoutVoiceNeverStarts() async {
        let (model, _) = open(voice: false)
        await model.toggleDictation().value
        #expect(model.dictation == nil)
        #expect(core.calls.isEmpty)
    }

    @Test func theMicrophoneStartsForTheSessionInFrontAndItsChunksReachTheCore() async throws {
        let (model, fake) = open()
        await model.toggleDictation().value
        #expect(model.dictation?.ref == SessionRef(host: "h1", session: 1))
        fake.feed?(Data(count: 3200))
        try await Task.sleep(for: .milliseconds(50))
        #expect(core.calls == ["dictationStart h1 1", "dictationFeed 3200"])
        #expect(model.dictation?.levels.last == 0.5)
        #expect(model.dictation?.seconds == 1)
    }

    @Test func theSecondTapStopsAndSends() async {
        let (model, fake) = open()
        await model.toggleDictation().value
        await model.toggleDictation().value
        #expect(fake.stopped)
        #expect(model.dictation?.transcribing == true)
        #expect(core.calls.last == "dictationStop")
    }

    @Test func theCrossThrowsItAwayWithoutSending() async {
        let (model, fake) = open()
        await model.toggleDictation().value
        model.discardDictation()
        #expect(fake.stopped)
        #expect(model.dictation == nil)
        #expect(core.calls == ["dictationStart h1 1", "dictationDiscard"])
    }

    @Test func textThatFoundNoTerminalGoesToTheClipboard() {
        let (model, _) = open()
        var kept: [String] = []
        model.keep = { kept.append($0) }
        model.dictation = Dictation(ref: SessionRef(host: "h1", session: 1), transcribing: true)
        model.dictationDone(text: "hello there", delivered: false, notice: "voice_terminal_gone")
        model.dictationDone(text: "typed", delivered: true, notice: "")
        #expect(kept == ["hello there"])
        #expect(model.dictation == nil)
        #expect(model.notice == nil)
    }

    @Test func aRefusalIsSaid() {
        let (model, _) = open()
        model.dictationDone(text: "", delivered: false, notice: "voice_no_api_key")
        #expect(model.notice == .noApiKey)
    }

    @Test func chunksAreATenthOfASecondAndTheRestComesAtTheEnd() {
        let chunks = Chunks()
        #expect(chunks.add(Data(count: 1000)).isEmpty)
        #expect(chunks.add(Data(count: 6000)).map(\.count) == [3200, 3200])
        #expect(chunks.rest()?.count == 600)
        #expect(chunks.rest() == nil)
    }
}
