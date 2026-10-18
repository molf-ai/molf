import SwiftUI

func isDark(_ rgb: UInt32) -> Bool {
    let (red, green, blue) = (Double((rgb >> 16) & 0xFF), Double((rgb >> 8) & 0xFF), Double(rgb & 0xFF))
    return (0.2126 * red + 0.7152 * green + 0.0722 * blue) / 255 < 0.5
}

func scheme(on rgb: UInt32) -> ColorScheme {
    isDark(rgb) ? .dark : .light
}
