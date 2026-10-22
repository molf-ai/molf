import Testing
@testable import molf

struct PasteTests {
    @Test func pathsKeepTheirSpacesAndQuotesAsOneWord() {
        #expect(shellEscaped("/Users/a/.cache/shot.png") == "/Users/a/.cache/shot.png")
        #expect(shellEscaped("/tmp/Screen Shot (2).png") == #"/tmp/Screen\ Shot\ \(2\).png"#)
        #expect(shellEscaped("/tmp/it's $HOME") == #"/tmp/it\'s\ \$HOME"#)
    }
}
