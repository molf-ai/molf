import SwiftUI
import UIKit

enum Palette {
    static let secondary = Color(uiColor: .secondaryLabel)
    static let chip = Color(uiColor: .systemGray5)
    static let link = Color(uiColor: UIColor(light: 0x0066CC, dark: 0x409CFF))
    static let dot = Color(uiColor: UIColor(light: 0x007AFF, dark: 0x409CFF))
    static let action = Color(rgb: 0x0071E3)
    static let danger = Color(uiColor: UIColor(light: 0xD70015, dark: 0xFF6961))
    static let destructive = Color(rgb: 0xD70015)
    static let notice = Color(uiColor: .systemOrange)
    static let raised = Color(uiColor: UIColor(light: 0xFFFFFF, dark: 0x2C2C2E))
    static let panel = Color(uiColor: UIColor(light: 0xD1D3D9, dark: 0x1C1C1E))
    static let key = Color(uiColor: UIColor(light: 0xFFFFFF, dark: 0x3A3A3C))
    static let keyShadow = Color(uiColor: UIColor(light: 0x000000, dark: 0x000000, lightAlpha: 0.3, darkAlpha: 0))
    static let terminal = UIColor(light: 0xFFFFFF, dark: 0x0B0E14)
    static let text = UIColor(light: 0x020617, dark: 0xD5D2C8)
    static let cursorRecording = UIColor(light: 0xD70015, dark: 0xFF6961)
    static let code = Color(uiColor: UIColor(light: 0xEBEBF0, dark: 0x26262A))
    static let tool = Color(uiColor: UIColor(light: 0xF5F5F7, dark: 0x161618))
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

    convenience init(light: UInt32, dark: UInt32, lightAlpha: CGFloat = 1, darkAlpha: CGFloat = 1) {
        self.init { traits in
            traits.userInterfaceStyle == .dark ? UIColor(rgb: dark, alpha: darkAlpha) : UIColor(rgb: light, alpha: lightAlpha)
        }
    }
}
