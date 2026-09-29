import AppKit
import SwiftUI

enum Palette {
    static let dot = Color(nsColor: NSColor(name: nil) { appearance in
        NSColor(rgb: appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? 0x409CFF : 0x007AFF)
    })
}
