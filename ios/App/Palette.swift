import SwiftUI
import UIKit

enum Palette {
    static let ground = Color(rgb: 0x000000)
    static let card = Color(rgb: 0x1C1C1E)
    static let raised = Color(rgb: 0x2C2C2E)
    static let key = Color(rgb: 0x3A3A3C)
    static let separator = Color(rgb: 0x38383A)
    static let secondary = Color(rgb: 0x98989F)
    static let chevron = Color(rgb: 0x5A5A5F)
    static let link = Color(rgb: 0x409CFF)
    static let action = Color(rgb: 0x0071E3)
    static let waiting = Color(rgb: 0xFF9F0A)
    static let working = Color(rgb: 0x409CFF)
    static let done = Color(rgb: 0x30D158)
    static let danger = Color(rgb: 0xFF6961)
    static let destructive = Color(rgb: 0xD70015)
    static let pin = Color(rgb: 0x0040DD)
    static let terminal: UInt32 = 0x0B0E14
    static let text: UInt32 = 0xD5D2C8
    static let cursorRecording: UInt32 = 0xFF6961
}

extension Color {
    init(rgb: UInt32) {
        self.init(uiColor: UIColor(rgb: rgb))
    }
}

extension UIColor {
    convenience init(rgb: UInt32, alpha: CGFloat = 1) {
        self.init(
            red: CGFloat((rgb >> 16) & 0xFF) / 255,
            green: CGFloat((rgb >> 8) & 0xFF) / 255,
            blue: CGFloat(rgb & 0xFF) / 255,
            alpha: alpha
        )
    }
}
