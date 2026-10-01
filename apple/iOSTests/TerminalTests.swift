import Foundation
import Testing
import UIKit

@MainActor
struct TerminalTests {
    let core = ScriptedCore()

    func open() -> Model {
        core.scriptedHosts = [hostInfo("h1")]
        core.scriptedSessions = ["h1": [sessionRow(1)]]
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        model.path = [SessionRef(host: "h1", session: 1)]
        core.clear()
        return model
    }

    @Test(arguments: [
        ("a", UInt8(0), Typed.text("a")),
        ("hello", 2, .text("hello")),
        ("\n", 0, .key("enter", 0, nil)),
        ("\n", 2, .key("enter", 2, nil)),
        ("C", 2, .key("c", 2, "C")),
        (" ", 4, .key("space", 4, " ")),
    ])
    func typingFollowsTheLatchedModifiers(text: String, sticky: UInt8, expected: Typed) {
        #expect(typed(text, sticky: sticky) == expected)
    }

    @Test func ctrlFromTheRowsHoldsForTheNextTypedKey() {
        let model = open()
        model.tap(ExtraKeyInfo(key: "ctrl", popup: nil, role: .ctrl))
        #expect(model.sticky == 2)
        model.type("c")
        model.type("d")
        #expect(core.calls == ["key h1 1 c 2 c", "text h1 1 d"])
        #expect(model.sticky == 0)
    }

    @Test func aLatchTappedTwiceIsReleased() {
        let model = open()
        let alt = ExtraKeyInfo(key: "alt", popup: nil, role: .alt)
        model.tap(alt)
        model.tap(alt)
        #expect(model.sticky == 0)
    }

    @Test func aKeyOfTheRowsGoesToTheCoreWithTheLatchAndReleasesIt() {
        let model = open()
        model.tap(ExtraKeyInfo(key: "ctrl", popup: nil, role: .ctrl))
        model.tap(ExtraKeyInfo(key: "up", popup: nil, role: .engine))
        model.tap(ExtraKeyInfo(key: "-", popup: "|", role: .text), popup: "|")
        #expect(core.calls == ["extraKey h1 1 up 2", "extraKey h1 1 | 0"])
    }

    @Test func aHardwareKeyAddsTheLatch() {
        let model = open()
        model.tap(ExtraKeyInfo(key: "shift", popup: nil, role: .shift))
        model.press("up", mods: 2)
        model.press("backspace")
        #expect(core.calls == ["key h1 1 up 3 nil", "key h1 1 backspace 0 nil"])
    }

    @Test func theLatchAndTheTextLineDoNotOutliveTheSession() {
        let model = open()
        model.tap(ExtraKeyInfo(key: "ctrl", popup: nil, role: .ctrl))
        model.textLine = true
        model.path = [SessionRef(host: "h1", session: 2)]
        #expect(model.sticky == 0)
        #expect(!model.textLine)
    }

    @Test func aSwipeNamesTheCellUnderTheFinger() {
        let model = open()
        core.scrolled = ScrollPosition(top: 3, fraction: 0.5)
        #expect(model.scroll(rows: -1.5, col: 4, row: 7) == ScrollPosition(top: 3, fraction: 0.5))
        #expect(model.settle() == ScrollPosition(top: 3, fraction: 0.5))
        #expect(core.calls == ["scroll h1 1 -1.5 4 7", "scrollSettle h1 1"])
    }

    @Test func nothingIsSentWithoutASessionInFront() {
        let model = open()
        model.path = []
        core.clear()
        model.type("x")
        model.paste("y")
        #expect(model.scroll(rows: 1, col: 0, row: 0) == nil)
        #expect(core.calls.isEmpty)
    }

    @Test func theRowsFallBackToTermuxsUntilTheDaemonSendsItsOwn() {
        let model = open()
        #expect(model.keys(for: "h1").map { $0.keys.map(\.key) } == [
            ["esc", "/", "-", "home", "up", "end", "pgup"], ["tab", "ctrl", "alt", "left", "down", "right", "pgdn"],
        ])
    }

    @Test(arguments: [
        (UIKeyboardHIDUsage.keyboardReturnOrEnter, "enter"),
        (.keypadEnter, "enter"),
        (.keyboardDeleteOrBackspace, "backspace"),
        (.keyboardEscape, "escape"),
        (.keyboardUpArrow, "up"),
        (.keyboardPageDown, "pagedown"),
        (.keyboardF1, "f1"),
        (.keyboardF12, "f12"),
    ])
    func hardwareKeysAreNamedAsTheEngineNamesThem(usage: UIKeyboardHIDUsage, name: String) {
        #expect(engineName(usage) == name)
    }

    @Test func printableHardwareKeysHaveNoEngineName() {
        #expect(engineName(.keyboardA) == nil)
    }

    @Test func modifiersAreBitsOfTheProtocol() {
        #expect(modifierBits([.shift, .alternate]) == 5)
        #expect(modifierBits([.control, .command]) == 2)
    }

    @Test func cellsGiveTheWidthOfASpan() {
        #expect(spanWidth(SpanSnapshot(text: "abc", fg: nil, bg: nil, attrs: 0, cells: 0)) == 3)
        #expect(spanWidth(SpanSnapshot(text: "日本", fg: nil, bg: nil, attrs: 0, cells: 1)) == 4)
        #expect(spanWidth(SpanSnapshot(text: "e\u{301}", fg: nil, bg: nil, attrs: 0, cells: 2)) == 1)
        #expect(spanWidth(SpanSnapshot(text: "👍🏽", fg: nil, bg: nil, attrs: 0, cells: 3)) == 2)
    }

    @Test func onlyRowsThatChangedAreRepainted() {
        let row = { (text: String) in RowSnapshot(spans: [SpanSnapshot(text: text, fg: nil, bg: nil, attrs: 0, cells: 0)]) }
        var before = snapshot()
        before.rows = [row("a"), row("b"), row("c")]
        before.cursor = CursorSnapshot(col: 0, row: 0, shape: 1, blink: false)
        var after = before
        after.rows[2] = row("C")
        let at = before.position
        #expect(changedLines(from: before, at: at, to: after, at: at, lines: 2) == IndexSet([2]))
        after.cursor = CursorSnapshot(col: 1, row: 1, shape: 1, blink: false)
        #expect(changedLines(from: before, at: at, to: after, at: at, lines: 2) == IndexSet([0, 1, 2]))
        #expect(changedLines(from: before, at: at, to: before, at: at, lines: 2) == IndexSet())
    }

    @Test func aMovedPictureIsRepaintedWhole() {
        let before = snapshot()
        #expect(changedLines(from: before, at: before.position, to: before, at: ScrollPosition(top: 1, fraction: 0), lines: 2) == nil)
        #expect(changedLines(from: nil, at: nil, to: before, at: before.position, lines: 2) == nil)
    }

    @Test func theViewportIsReadWithoutTheRowsAroundIt() {
        let row = { (text: String) in RowSnapshot(spans: [SpanSnapshot(text: text, fg: nil, bg: nil, attrs: 0, cells: 0)]) }
        var screen = snapshot()
        screen.rows = [row("above"), row("one  "), row("two"), row("below")]
        screen.firstRow = 10
        screen.scrollOffset = 11
        screen.scrollLen = 2
        #expect(viewportText(screen) == "one\ntwo")
    }
}

@MainActor
struct SelectionTests {
    let core = ScriptedCore()
    let word = CellRange(revision: 3, startRow: 40, startCol: 6, endRow: 40, endCol: 23)

    func open() -> Model {
        core.scriptedHosts = [hostInfo("h1")]
        core.scriptedSessions = ["h1": [sessionRow(1)]]
        let model = Model(core: core, defaults: UserDefaults(suiteName: UUID().uuidString)!)
        model.path = [SessionRef(host: "h1", session: 1)]
        core.clear()
        return model
    }

    @Test func aLongPressAsksTheCoreForTheWordOfTheSessionInFront() {
        let model = open()
        core.word = word
        #expect(model.wordAt(row: 40, col: 9) == word)
        #expect(core.calls == ["wordAt h1 1 40 9"])
    }

    @Test func aLongPressAsksTheCoreForTheLinkUnderTheFinger() {
        let model = open()
        core.link = LinkRange(url: "https://example.com/a", range: word)
        #expect(model.linkAt(row: 40, col: 9) == LinkRange(url: "https://example.com/a", range: word))
        #expect(core.calls == ["linkRangeAt h1 1 40 9"])
    }

    @Test func copiedTextIsKept() async {
        let model = open()
        var kept: [String] = []
        model.keep = { kept.append($0) }
        core.copied = "./src/main_file.rs"
        await model.copy(word).value
        core.copied = nil
        await model.copy(word).value
        #expect(kept == ["./src/main_file.rs"])
        #expect(core.calls == ["copySelection h1 1 40:6-40:23", "copySelection h1 1 40:6-40:23"])
    }

    @Test func aHandleMovesItsEndAndCrossingSwapsThem() {
        let (moved, handle) = extend(word, moving: .end, to: (41, 2))
        #expect((moved.startRow, moved.startCol, moved.endRow, moved.endCol, handle) == (40, 6, 41, 2, .end))
        let (crossed, other) = extend(word, moving: .start, to: (40, 30))
        #expect((crossed.startRow, crossed.startCol, crossed.endRow, crossed.endCol, other) == (40, 23, 40, 30, .end))
        #expect(crossed.revision == 3)
    }
}
