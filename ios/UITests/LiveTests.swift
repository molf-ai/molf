import XCTest

final class LiveTests: XCTestCase {
    private var app: XCUIApplication!
    private let env = ProcessInfo.processInfo.environment

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launchArguments = [env["MOLF_LINK"] ?? ""]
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
}
