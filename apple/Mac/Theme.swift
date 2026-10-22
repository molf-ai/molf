import AppKit

struct Look: Equatable {
    var light = "Aurora Light"
    var dark = "Ayu Dark"
    var mode = "system"
    var family = "Lilex"
    var size: CGFloat = 13
    var palette: [UInt32]?
    var cursor: UInt8 = 1
    var visualBell = true
    var confirmPaste = true
    var copyOnSelect = false
    var renderer = "ghostty"
    var notify = "done"
    var perAgent: [String: String] = [:]
    var custom: CustomTheme?

    static let customName = "Custom"

    private static let table: [String: [String: Any]] = {
        guard let url = Bundle.main.url(forResource: "Themes", withExtension: "json"),
              let data = try? Data(contentsOf: url)
        else { return [:] }
        return (try? JSONSerialization.jsonObject(with: data)) as? [String: [String: Any]] ?? [:]
    }()

    static let darkThemes = Set(table.filter { $0.value["dark"] as? Bool == true }.map(\.key))

    static let themes: [String: Colors] = {
        table.compactMapValues { entry in
            guard let fg = entry["fg"] as? UInt32, let bg = entry["bg"] as? UInt32, let palette = entry["palette"] as? [UInt32] else { return nil }
            return Colors(fg: fg, bg: bg, palette: palette)
        }
    }()

    init() {}

    init(values json: String, custom parse: (String) -> CustomTheme? = { _ in nil }) {
        guard let root = (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any] else { return }
        let appearance = root["appearance"] as? [String: Any] ?? [:]
        custom = (appearance["custom"] as? String).flatMap(parse)
        let terminal = root["terminal"] as? [String: Any] ?? [:]
        light = appearance["light"] as? String ?? light
        dark = appearance["dark"] as? String ?? dark
        mode = appearance["mode"] as? String ?? mode
        family = terminal["font_family"] as? String ?? family
        size = (terminal["font_size"] as? NSNumber).map { CGFloat($0.doubleValue) } ?? size
        palette = (terminal["palette"] as? [String]).flatMap { hex in
            let colors = hex.compactMap { UInt32($0.trimmingPrefix("#"), radix: 16) }
            return colors.count == 16 ? colors : nil
        }
        cursor = ["block": 1, "bar": 2, "underline": 3][terminal["cursor"] as? String ?? ""] ?? cursor
        visualBell = (terminal["bell"] as? String).map { $0 == "visual" } ?? visualBell
        confirmPaste = terminal["confirm_multiline_paste"] as? Bool ?? confirmPaste
        copyOnSelect = terminal["copy_on_select"] as? Bool ?? copyOnSelect
        renderer = terminal["renderer"] as? String ?? renderer
        notify = (root["agent"] as? [String: Any])?["notify"] as? String ?? notify
        perAgent = ((root["agent"] as? [String: Any])?["per_agent"] as? [String: Any] ?? [:]).compactMapValues { $0 as? String }
    }

    func darkMode(_ appearance: NSAppearance) -> Bool {
        switch mode {
        case "dark": true
        case "light": false
        default: appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        }
    }

    func colors(_ appearance: NSAppearance) -> Colors {
        let dark = darkMode(appearance)
        let name = dark ? self.dark : light
        var colors = Look.themes[name] ?? Look.themes[dark ? "Ayu Dark" : "Aurora Light"]
            ?? Colors(fg: dark ? 0xB3B1AD : 0x333333, bg: dark ? 0x0D1016 : 0xFFFFFF, palette: [])
        if name == Look.customName, let custom {
            let base = Look.themes[isDark(custom.bg) ? "Ayu Dark" : "Aurora Light"]?.palette ?? []
            colors = Colors(
                fg: custom.fg, bg: custom.bg,
                palette: base.count == 16 ? (0..<16).map { custom.palette[$0] ?? base[$0] } : custom.palette.compactMap { $0 },
                cursor: custom.cursor, cursorText: custom.cursorText,
                selectionBg: custom.selectionBg, selectionFg: custom.selectionFg
            )
        }
        if let palette {
            colors.palette = palette
        }
        return colors
    }

    func font(bold: Bool) -> NSFont {
        let size = max(6, min(72, size))
        let lilex = NSFont(name: bold ? "LilexNFM-Bold" : "LilexNFM-Regular", size: size)
        let named = family == "Lilex" ? nil : NSFontManager.shared.font(withFamily: family, traits: bold ? .boldFontMask : [], weight: bold ? 9 : 5, size: size)
        return named ?? lilex ?? .monospacedSystemFont(ofSize: size, weight: bold ? .bold : .regular)
    }
}

func lineHeight(_ font: NSFont) -> CGFloat {
    ceil(font.ascender - font.descender + font.leading) + 1
}
