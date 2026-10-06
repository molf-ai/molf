import Foundation
import Testing

@MainActor
struct ChatTests {
    let core = ScriptedCore()
    let ref = SessionRef(host: "h1", session: 2)

    private func agent(chat: Bool, state: AgentDot = .working) -> AgentRow {
        AgentRow(name: "claude", state: state, seen: true, ask: nil, since: nil, chat: chat)
    }

    private func model(chat: Bool = true) -> Model {
        core.scriptedHosts = [hostInfo("h1")]
        core.scriptedSessions = ["h1": [sessionRow(1), sessionRow(2, agent: agent(chat: chat))]]
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        model.path = [ref]
        core.clear()
        return model
    }

    @Test func theToggleOpensTheChatAndGivesTheTerminalBack() {
        let model = model()
        model.toggleChat(ref)
        #expect(model.showsChat)
        model.toggleChat(ref)
        #expect(!model.showsChat)
        #expect(core.calls == ["chatOpen h1 2", "chatClose h1 2"])
    }

    @Test func anAgentWithoutThePluginHasNoChat() {
        let model = model(chat: false)
        model.toggleChat(ref)
        #expect(!model.showsChat)
        #expect(core.calls.isEmpty)
    }

    @Test func leavingClosesTheChatAndComingBackOpensItAgain() {
        let model = model()
        model.toggleChat(ref)
        core.clear()
        model.path = []
        #expect(core.calls == ["detach h1 2", "chatClose h1 2"])
        core.clear()
        model.path = [ref]
        #expect(core.calls == ["markSeen h1 2", "attach h1 2 40 20", "chatOpen h1 2"])
        #expect(model.showsChat)
    }

    @Test func anAgentThatStopsReportingFallsBackToTheTerminal() {
        let model = model()
        model.toggleChat(ref)
        core.scriptedSessions = ["h1": [sessionRow(1), sessionRow(2, agent: agent(chat: false))]]
        model.sessionsChanged(host: "h1")
        #expect(!model.showsChat)
        #expect(core.calls.contains("chatClose h1 2"))
    }

    @Test func theAnswerNamesTheQuestionOnViewAndAMessageIsTrimmed() {
        let model = model()
        core.scriptedChat = ChatSnapshot(
            entries: [.user(number: 0, text: "fix it")],
            streaming: "",
            question: ChatQuestion(id: "q1", tool: "Bash", summary: "cargo test", detail: []),
            model: "opus",
            mode: "default"
        )
        model.toggleChat(ref)
        model.answerChat(allow: true)
        model.sendToChat("  and the docs \n")
        model.sendToChat("   ")
        #expect(core.calls == ["chatOpen h1 2", "chatAnswer h1 2 q1 true", "chatSend h1 2 and the docs"])
    }

    @Test func newsOfAnotherSessionDoesNotRedrawThisChat() {
        let model = model()
        model.toggleChat(ref)
        core.scriptedChat = ChatSnapshot(entries: [], streaming: "typing", question: nil, model: nil, mode: nil)
        model.chatChanged(SessionRef(host: "h1", session: 1))
        #expect(model.chat == nil)
        model.chatChanged(ref)
        #expect(model.chat?.streaming == "typing")
    }

    @Test func aSlashSuggestsCommandsUntilTheArgumentsBegin() {
        let model = model()
        core.scriptedCommands = [
            ChatCommandRow(name: "compact", description: "Clear the history"),
            ChatCommandRow(name: "context", description: "Show context"),
            ChatCommandRow(name: "review", description: "Review a PR"),
        ]
        model.toggleChat(ref)
        #expect(model.commands(matching: "/co").map(\.name) == ["compact", "context"])
        #expect(model.commands(matching: "/").count == 3)
        #expect(model.commands(matching: "/compact now").isEmpty)
        #expect(model.commands(matching: "co").isEmpty)
    }
}
