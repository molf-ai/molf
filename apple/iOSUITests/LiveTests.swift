import XCTest

final class LiveTests: XCTestCase {
    private var app: XCUIApplication!
    private let env = ProcessInfo.processInfo.environment

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launchArguments = (env["MOLF_LINK"] ?? "").components(separatedBy: " ")
        if let dictation = env["MOLF_DICTATION"] {
            app.launchEnvironment["MOLF_DICTATION"] = dictation
        }
        app.launch()
    }

    private func shot(_ name: String) {
        let screenshot = XCUIScreen.main.screenshot()
        if let folder = env["MOLF_SHOTS"] {
            try? screenshot.pngRepresentation.write(to: URL(fileURLWithPath: folder).appendingPathComponent("\(name).png"))
        }
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    private func appears(_ element: XCUIElement, _ what: String) {
        XCTAssertTrue(element.waitForExistence(timeout: 20), "\(what) did not appear")
    }

    func testHome() {
        appears(app.staticTexts[env["MOLF_SESSION"] ?? "build"], "the daemon's session")
        shot("home")
        app.buttons["settings"].tap()
        appears(app.staticTexts["Version"], "the settings page")
        app.buttons["notify-waiting"].tap()
        XCTAssertTrue(app.buttons["notify-waiting"].isSelected, "the chosen way to be told")
        shot("settings")
        app.navigationBars.buttons.element(boundBy: 0).tap()
        appears(app.staticTexts[env["MOLF_SESSION"] ?? "build"], "the list after Settings")
        app.terminate()
        app.launchArguments = []
        app.launch()
        appears(app.staticTexts[env["MOLF_SESSION"] ?? "build"], "the session after a relaunch without the link")
        shot("home-again")
    }

    private var terminal: XCUIElement {
        app.descendants(matching: .any).matching(identifier: "terminal").firstMatch
    }

    private func screenShows(_ text: String, _ timeout: TimeInterval = 20) {
        let shown = NSPredicate(format: "value CONTAINS %@", text)
        let expectation = XCTNSPredicateExpectation(predicate: shown, object: terminal)
        XCTAssertEqual(XCTWaiter().wait(for: [expectation], timeout: timeout), .completed, "the terminal did not show \(text): \(terminal.value ?? "")")
    }

    private func screenLoses(_ text: String) {
        let gone = NSPredicate(format: "NOT (value CONTAINS %@)", text)
        let expectation = XCTNSPredicateExpectation(predicate: gone, object: terminal)
        XCTAssertEqual(XCTWaiter().wait(for: [expectation], timeout: 20), .completed, "the terminal still shows \(text)")
    }

    private func openSession() {
        let row = app.staticTexts[env["MOLF_SESSION"] ?? "work"]
        appears(row, "the session")
        row.tap()
        appears(terminal, "the terminal")
        terminal.tap()
    }

    func testChat() {
        let row = app.staticTexts[env["MOLF_SESSION"] ?? ""]
        appears(row, "the agent's session")
        row.tap()
        appears(terminal, "the terminal")
        let toggle = app.buttons["chat-toggle"]
        appears(toggle, "the chat toggle")
        toggle.tap()
        let question = app.descendants(matching: .any).matching(identifier: "chat-question").firstMatch
        appears(question, "the permission request")
        shot("chat-question")
        app.buttons["chat-allow"].tap()
        XCTAssertTrue(question.waitForNonExistence(timeout: 20), "the answered question stayed")
        let done = app.staticTexts.containing(NSPredicate(format: "label CONTAINS %@", "slow runner no longer fails")).firstMatch
        appears(done, "the reply after Allow")
        shot("chat-answered")
        let failing = app.descendants(matching: .any).matching(identifier: "chat-tool-2").firstMatch
        appears(failing, "the failing test's row")
        failing.buttons.firstMatch.tap()
        appears(app.staticTexts.containing(NSPredicate(format: "label CONTAINS %@", "still open after 200 ms")).firstMatch, "the tool's output")
        shot("chat-output")
        let field = app.textFields["chat-field"]
        appears(field, "the message field")
        field.tap()
        field.typeText("update the docs too")
        app.buttons["chat-send"].tap()
        appears(app.staticTexts.containing(NSPredicate(format: "label CONTAINS %@", "docs/spec/sessions.md")).firstMatch, "the reply to the message")
        shot("chat-reply")
        field.tap()
        field.typeText("/co")
        let suggestion = app.buttons["chat-command-compact"]
        appears(suggestion, "the command suggestion")
        XCTAssertTrue(app.buttons["chat-command-context"].exists, "every command the prefix fits")
        XCTAssertFalse(app.buttons["chat-command-review"].exists, "a command the prefix does not fit")
        shot("chat-commands")
        suggestion.tap()
        XCTAssertEqual(field.value as? String, "/compact ")
        toggle.tap()
        appears(terminal, "the terminal again")
        shot("chat-terminal")
    }

    func testTerminal() {
        openSession()
        app.typeText("seq 1 200000\n")
        screenShows("200000", 60)
        shot("seq")
        terminal.swipeDown(velocity: .slow)
        screenLoses("200000")
        shot("history")
        app.typeText("clear\n")
        screenLoses("199999")

        app.typeText("/bin/cat -v\n")
        app.buttons["key-esc"].tap()
        screenShows("^[")
        app.buttons["key-up"].tap()
        screenShows("^[[A")
        shot("keys")
        app.buttons["key-ctrl"].tap()
        app.typeText("c")
        app.typeText("printf '\\033[?1000h\\033[?1006h'; /bin/cat -v\n")
        sleep(1)
        terminal.swipeDown(velocity: .slow)
        screenShows("^[[<6")
        shot("wheel")
        app.buttons["key-ctrl"].tap()
        app.typeText("c")
        app.typeText("printf '\\033[?1000l\\033[?1006l'; clear\n")

        app.typeText("top\n")
        screenShows("PID")
        shot("top")
        app.typeText("q")
        app.typeText("clear\n")

        app.buttons["text-line-key"].tap()
        let line = app.textFields["text-line"]
        appears(line, "the text line")
        line.typeText("echo from-the-line\n")
        screenShows("from-the-line")
        shot("text-line")
    }

    private func row(_ text: String) -> Int {
        (terminal.value as? String)?.components(separatedBy: "\n").lastIndex { $0 == text } ?? 0
    }

    private func longPress(row: Int, x: CGFloat) {
        terminal.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: x, dy: (CGFloat(row) + 0.5) * 18))
            .press(forDuration: 0.8)
    }

    private func menu(_ title: String) -> XCUIElement {
        let item = app.menuItems[title]
        return item.waitForExistence(timeout: 5) ? item : app.buttons[title]
    }

    func testCopy() {
        openSession()
        let word = "molfcopymolfcopymolfcopymolfcopy"
        app.typeText("clear; printf 'molfcopy%.0s' 1 2 3 4; echo\n")
        screenShows(word)
        longPress(row: row(word), x: 40)
        let copy = menu("Copy")
        appears(copy, "Copy in the edit menu")
        shot("selection")
        copy.tap()
        app.typeText("echo ")
        longPress(row: 0, x: 300)
        let paste = menu("Paste")
        appears(paste, "Paste in the edit menu")
        paste.tap()
        app.typeText("\n")
        screenShows("echo \(word)")
        shot("pasted")

        let moving = "molfmovemolfmovemolfmovemolfmove"
        app.typeText("clear; seq 1 100; printf 'molfmove%.0s' 1 2 3 4; echo; sleep 4; printf '\\033[3J'\n")
        screenShows(moving)
        longPress(row: row(moving), x: 40)
        let stale = menu("Copy")
        appears(stale, "Copy over text that is about to move")
        sleep(6)
        stale.tap()
        appears(app.staticTexts["The text moved before it was copied. Select it again."], "the notice that the text moved")
        shot("moved")

        let address = "https://example.com/molf-link"
        app.typeText("clear; echo see \(address) now\n")
        screenShows("see \(address) now")
        longPress(row: row("see \(address) now"), x: 80)
        appears(menu("Share…"), "Share in the edit menu")
        let open = menu("Open Link")
        appears(open, "Open Link in the edit menu of a link")
        shot("link-menu")
        open.tap()
        let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
        XCTAssertTrue(safari.wait(for: .runningForeground, timeout: 20), "the link did not open in Safari")
    }

    private func menuAction(on row: String, _ action: String) {
        app.staticTexts[row].press(forDuration: 1.0)
        let button = app.buttons[action]
        appears(button, "\(action) in the menu of \(row)")
        button.tap()
    }

    private func cell(_ row: String) -> XCUIElement {
        app.cells.containing(.staticText, identifier: row).firstMatch
    }

    private func gone(_ element: XCUIElement, _ what: String) {
        let expectation = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: element)
        XCTAssertEqual(XCTWaiter().wait(for: [expectation], timeout: 20), .completed, "\(what) is still there")
    }

    func testActions() {
        let plain = env["MOLF_SESSION"] ?? ""
        appears(app.staticTexts[plain], "the plain shell")
        appears(app.staticTexts["fix the tests"], "the session with an agent")
        app.staticTexts[plain].press(forDuration: 1.0)
        appears(app.buttons["Rename"], "the menu")
        shot("menu")
        app.buttons["Rename"].tap()
        let field = app.alerts.textFields.firstMatch
        appears(field, "the name field")
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 8) + "renamed")
        sleep(1)
        shot("rename")
        app.alerts.buttons["Save"].tap()
        appears(app.staticTexts["renamed"], "the new name")

        menuAction(on: "renamed", "Pin")
        appears(app.staticTexts["Pinned"], "the pinned section")
        menuAction(on: "renamed", "Reset Name")
        appears(app.staticTexts[plain], "the automatic name")
        menuAction(on: plain, "Unpin")
        gone(app.staticTexts["Pinned"], "the pinned section")

        menuAction(on: "fix the tests", "Stop Session")
        appears(app.alerts.firstMatch, "the question before stopping an agent")
        shot("stop-question")
        app.alerts.buttons["Cancel"].tap()
        appears(app.staticTexts["fix the tests"], "the session after Cancel")
        menuAction(on: "fix the tests", "Stop Session")
        app.alerts.buttons["Stop"].tap()
        gone(app.staticTexts["fix the tests"], "the stopped agent's session")
        menuAction(on: plain, "Stop Session")
        gone(app.staticTexts[plain], "the stopped shell")
        appears(app.staticTexts["No Sessions"], "the empty list")
        shot("empty")

        app.buttons["New Session"].tap()
        appears(terminal, "the new session's terminal")
        app.buttons["Session Actions"].tap()
        appears(app.buttons["Pin"], "the session menu")
        shot("session-menu")
        app.buttons["Pin"].tap()
        let row = app.navigationBars.staticTexts.firstMatch.label
        app.navigationBars.buttons.element(boundBy: 0).tap()
        appears(app.staticTexts["Pinned"], "the pinned section")
        menuAction(on: row, "Unpin")
        gone(app.staticTexts["Pinned"], "the pinned section")
    }

    func testUnreachable() {
        appears(app.staticTexts[env["MOLF_SESSION"] ?? ""], "the session")
        if let folder = env["MOLF_SHOTS"] {
            FileManager.default.createFile(atPath: folder + "/connected", contents: nil)
        }
        appears(app.staticTexts["Unreachable · retrying"], "the computer gone from the phone")
        shot("unreachable")
    }

    func testComputers() {
        appears(app.staticTexts["alpha"], "the workstation's session")
        appears(app.staticTexts["laptop needs you"], "the agent waiting on the laptop")
        shot("waiting-elsewhere")
        app.buttons["switch-computer"].tap()
        appears(app.staticTexts["Computers"], "the computers sheet")
        shot("computers")
        app.buttons.matching(identifier: "Details").element(boundBy: 1).tap()
        appears(app.staticTexts["Address"], "the computer's details")
        shot("detail")
        app.buttons["Forget This Computer"].tap()
        appears(app.alerts.firstMatch, "the question before forgetting")
        shot("forget")
        app.alerts.buttons["Cancel"].tap()
        app.navigationBars["workstation"].buttons.firstMatch.tap()
        appears(app.staticTexts["laptop"], "the list of computers again")
        app.staticTexts["laptop"].tap()
        appears(app.staticTexts["fix the tests"], "the laptop's session")
        appears(app.staticTexts["Asks to run cargo test"], "what the laptop's agent asks")
        shot("asks")
        app.buttons["switch-computer"].tap()
        app.buttons.matching(identifier: "Details").element(boundBy: 0).tap()
        app.buttons["Forget This Computer"].tap()
        app.alerts.buttons["Forget"].tap()
        appears(app.staticTexts["alpha"], "the workstation, the one left")
        gone(app.staticTexts["fix the tests"], "the forgotten laptop's session")
        shot("forgotten")
    }

    func testReorder() {
        appears(app.staticTexts["gamma"], "the third session")
        menuAction(on: "beta", "Reorder")
        appears(app.buttons["reorder-done"], "the reorder mode")
        let handle = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Reorder' AND label CONTAINS 'gamma'")).firstMatch
        appears(handle, "gamma's handle")
        let pinned = app.staticTexts["Pinned"].frame
        let sessions = app.staticTexts["Sessions"].frame
        let between = app.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: sessions.midX, dy: (pinned.midY + sessions.midY) / 2))
        handle.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .press(forDuration: 0.6, thenDragTo: between, withVelocity: .slow, thenHoldForDuration: 1)
        shot("reorder")
        app.buttons["reorder-done"].tap()
        appears(app.buttons["New Session"], "the list out of the reorder mode")
        shot("reordered")
    }

    private func paste(_ link: String?) {
        UIPasteboard.general.string = link
        app.buttons["pair-paste"].tap()
        let prompt = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.firstMatch
        if prompt.waitForExistence(timeout: 5) {
            prompt.buttons.element(boundBy: prompt.buttons.count - 1).tap()
        }
    }

    func testPair() {
        appears(app.staticTexts["Connect Your Computer"], "the first launch")
        shot("welcome")
        app.buttons["Scan Code"].tap()
        let prompt = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.firstMatch
        if prompt.waitForExistence(timeout: 10) {
            prompt.buttons.element(boundBy: 0).tap()
        }
        appears(app.staticTexts["Camera Access Is Off"], "the camera-off screen")
        shot("camera-off")
        paste(env["MOLF_NOT_A_LINK"])
        appears(app.alerts["Not a Pairing Link"], "Not a Pairing Link")
        shot("not-a-link")
        app.alerts.buttons.firstMatch.tap()
        gone(app.alerts.firstMatch, "the not-a-link alert")
        for (link, title, name) in [
            (env["MOLF_REFUSED"], "Code Not Accepted", "refused"),
            (env["MOLF_UNREACHABLE"], "Can’t Reach the Computer", "unreachable"),
        ] {
            app.open(URL(string: link ?? "")!)
            appears(app.alerts[title], title)
            shot(name)
            app.alerts.buttons.firstMatch.tap()
            gone(app.alerts.firstMatch, "the \(name) alert")
        }
        app.open(URL(string: env["MOLF_VALID"] ?? "")!)
        appears(app.staticTexts[env["MOLF_SESSION"] ?? ""], "the paired computer's session")
        shot("paired")
    }

    func testVoice() {
        let row = app.staticTexts[env["MOLF_SESSION"] ?? "work"]
        appears(row, "the session")
        row.tap()
        let mic = app.buttons["mic"]
        appears(mic, "the microphone key")
        mic.tap()
        appears(app.buttons["discard"], "the recording row")
        sleep(1)
        app.buttons["discard"].tap()
        gone(app.buttons["discard"], "the recording row after the cross")
        mic.tap()
        appears(app.buttons["discard"], "the recording row")
        sleep(3)
        shot("recording")
        mic.tap()
        if env["MOLF_SPEECH"] == "1" {
            screenShows("canoe", 60)
            shot("typed")
        } else {
            appears(app.staticTexts["Dictation needs an API key on the computer: voice.gemini.api_key in daemon.json."], "the notice without a key")
            shot("no-key")
        }
    }

    func testNotification() {
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let prompt = springboard.alerts.firstMatch
        if prompt.waitForExistence(timeout: 15) {
            prompt.buttons.element(boundBy: prompt.buttons.count - 1).tap()
        }
        appears(app.staticTexts["fix the tests"], "the agent's session")
        app.staticTexts["work"].tap()
        appears(terminal, "the other session")
        if let folder = env["MOLF_SHOTS"] {
            FileManager.default.createFile(atPath: folder + "/ready", contents: nil)
        }
        let banner = springboard.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'fix the tests'")).firstMatch
        appears(banner, "the banner of the waiting agent")
        XCTAssertTrue(banner.label.contains("Asks to run cargo test"), "the banner says what the agent asks: \(banner.label)")
        shot("banner")
        banner.tap()
        appears(app.navigationBars.staticTexts["fix the tests"], "the agent's session opened from the banner")
        shot("opened")
    }

    func testLight() {
        let prompt = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.firstMatch
        if prompt.waitForExistence(timeout: 15) {
            prompt.buttons.element(boundBy: prompt.buttons.count - 1).tap()
        }
        appears(app.staticTexts["Asks to run cargo test"], "what the agent asks")
        shot("home")
        app.buttons["switch-computer"].tap()
        appears(app.staticTexts["Computers"], "the computers sheet")
        shot("computers")
        app.buttons["Close"].tap()
        app.staticTexts["fix the tests"].press(forDuration: 1.0)
        appears(app.buttons["Rename"], "the menu")
        shot("menu")
        app.buttons["Rename"].tap()
        appears(app.alerts.firstMatch, "the rename alert")
        shot("alert")
        app.alerts.buttons["Cancel"].tap()
        app.staticTexts["fix the tests"].tap()
        appears(terminal, "the terminal")
        screenShows("waiting for permission")
        shot("terminal")
        app.navigationBars.buttons.element(boundBy: 0).tap()
        app.buttons["settings"].tap()
        appears(app.staticTexts["Version"], "the settings page")
        shot("settings")
    }

    func testActivity() {
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let prompt = springboard.alerts.firstMatch
        if prompt.waitForExistence(timeout: 15) {
            prompt.buttons.element(boundBy: prompt.buttons.count - 1).tap()
        }
        appears(app.staticTexts["Asks to run cargo test"], "what the agent asks")
        sleep(2)
        XCUIDevice.shared.press(.home)
        sleep(2)
        shot("island")
        XCUIDevice.shared.perform(NSSelectorFromString("pressLockButton"))
        sleep(2)
        XCUIDevice.shared.press(.home)
        let yes = springboard.buttons["Yes"]
        appears(yes, "Yes on the Lock Screen")
        shot("lock")
        yes.tap()
        if let folder = env["MOLF_SHOTS"] {
            FileManager.default.createFile(atPath: folder + "/answered", contents: nil)
        }
        sleep(3)
        shot("answered")
        XCUIDevice.shared.press(.home)
        sleep(1)
        XCUIDevice.shared.press(.home)
    }
}
