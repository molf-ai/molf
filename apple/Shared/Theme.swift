import SwiftUI
import UIKit

/// Tokyo Night, the window's own theme (D335), named for what each colour
/// does as the window names its `Chrome` (D289): three surfaces, three inks,
/// one accent, and four colours for what agents do. Colour is spent on agent
/// state; the rest is the surfaces and the inks. One place: the app, the
/// terminal and the Live Activity read it from here.
enum Theme {
    // Surfaces, darkest first.
    /// Code blocks and the terminal's black (#16161e).
    static let sunken = Color(rgb: 0x16161e)
    /// The screen itself (#1a1b26): the window's island.
    static let background = Color(rgb: 0x1a1b26)
    /// Cards: a folder's rows, a tool's row (#1f2335).
    static let surface = Color(rgb: 0x1f2335)
    /// Raised: fields, keys, the chevron's chip (#24283b).
    static let raised = Color(rgb: 0x24283b)
    /// Lines between rows and round a card (#292e42).
    static let edge = Color(rgb: 0x292e42)

    // Inks.
    static let text = Color(rgb: 0xc0caf5)
    static let secondary = Color(rgb: 0xa9b1d6)
    static let muted = Color(rgb: 0x565f89)

    /// Focus, links, the send button, the person's own messages (#7aa2f7).
    static let accent = Color(rgb: 0x7aa2f7)

    // What agents do — the only colour in the list (D289).
    static let working = Color(rgb: 0x7dcfff)
    static let needsYou = Color(rgb: 0xe0af68)
    static let done = Color(rgb: 0x9ece6a)
    static let error = Color(rgb: 0xf7768e)

    /// The same, for UIKit and Core Graphics: the terminal draws with them.
    enum UI {
        static let background = UIColor(rgb: 0x1a1b26)
        static let text = UIColor(rgb: 0xc0caf5)
        static let accent = UIColor(rgb: 0x7aa2f7)
        /// Selected text in the terminal (#33467c).
        static let selection = UIColor(rgb: 0x33467c)
        static let error = UIColor(rgb: 0xf7768e)
    }
}

/// The colours the window gives a repository with no project's colour of
/// its own (`COLORS` in `molf/src/gui/shell/projects.rs`), in its order: the
/// same repository is the same colour on the desk and in the hand.
private let projectColors: [UInt32] = [0x7aa2f7, 0x7dcfff, 0xbb9af7, 0x9ece6a, 0xe0af68, 0xf7768e, 0xff9e64, 0x73daca, 0xc0caf5, 0xec4899]

/// The window's `default_color`: FNV-1a of the name, stable across builds
/// and machines.
func projectColor(_ name: String) -> Color {
    var hash: UInt64 = 0xcbf2_9ce4_8422_2325
    for byte in name.utf8 {
        hash = (hash ^ UInt64(byte)) &* 0x100_0000_01b3
    }
    return Color(rgb: projectColors[Int(hash % UInt64(projectColors.count))])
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

extension View {
    /// A list drawn on the theme's background, its sections as cards.
    func themedList() -> some View {
        scrollContentBackground(.hidden)
            .background(Theme.background)
    }

    /// A row of such a list: a card's fill, and lines in the edge colour.
    func themedRow() -> some View {
        listRowBackground(Theme.surface)
            .listRowSeparatorTint(Theme.edge)
    }
}
