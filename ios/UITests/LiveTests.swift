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
}
