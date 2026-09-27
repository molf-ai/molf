import SwiftUI
import UIKit

enum Typed: Equatable {
    case text(String)
    case key(String, UInt8, String?)
}

func typed(_ text: String, sticky: UInt8) -> Typed {
    if text == "\n" {
        return .key("enter", sticky, nil)
    }
    guard sticky != 0, text.unicodeScalars.count == 1 else { return .text(text) }
    return text == " " ? .key("space", sticky, " ") : .key(text.lowercased(), sticky, text)
}

func engineName(_ usage: UIKeyboardHIDUsage) -> String? {
    switch usage {
    case .keyboardReturnOrEnter, .keypadEnter: "enter"
    case .keyboardDeleteOrBackspace: "backspace"
    case .keyboardDeleteForward: "delete"
    case .keyboardTab: "tab"
    case .keyboardEscape: "escape"
    case .keyboardUpArrow: "up"
    case .keyboardDownArrow: "down"
    case .keyboardLeftArrow: "left"
    case .keyboardRightArrow: "right"
    case .keyboardHome: "home"
    case .keyboardEnd: "end"
    case .keyboardPageUp: "pageup"
    case .keyboardPageDown: "pagedown"
    case .keyboardInsert: "insert"
    default:
        (1...12).first { usage.rawValue == UIKeyboardHIDUsage.keyboardF1.rawValue + $0 - 1 }.map { "f\($0)" }
    }
}

func modifierBits(_ flags: UIKeyModifierFlags) -> UInt8 {
    (flags.contains(.shift) ? 1 : 0) | (flags.contains(.control) ? 2 : 0) | (flags.contains(.alternate) ? 4 : 0)
}

let defaultExtraKeys: [ExtraKeyRow] = [
    ExtraKeyRow(keys: [
        ExtraKeyInfo(key: "esc", popup: nil, role: .engine), ExtraKeyInfo(key: "/", popup: nil, role: .text),
        ExtraKeyInfo(key: "-", popup: "|", role: .text), ExtraKeyInfo(key: "home", popup: nil, role: .engine),
        ExtraKeyInfo(key: "up", popup: nil, role: .engine), ExtraKeyInfo(key: "end", popup: nil, role: .engine),
        ExtraKeyInfo(key: "pgup", popup: nil, role: .engine),
    ]),
    ExtraKeyRow(keys: [
        ExtraKeyInfo(key: "tab", popup: nil, role: .engine), ExtraKeyInfo(key: "ctrl", popup: nil, role: .ctrl),
        ExtraKeyInfo(key: "alt", popup: nil, role: .alt), ExtraKeyInfo(key: "left", popup: nil, role: .engine),
        ExtraKeyInfo(key: "down", popup: nil, role: .engine), ExtraKeyInfo(key: "right", popup: nil, role: .engine),
        ExtraKeyInfo(key: "pgdn", popup: nil, role: .engine),
    ]),
]

func spanWidth(_ span: SpanSnapshot) -> Int {
    switch span.cells {
    case 0: span.text.unicodeScalars.count
    case 1: span.text.unicodeScalars.count * 2
    case 2: 1
    default: 2
    }
}

func viewportText(_ screen: ScreenSnapshot) -> String {
    let start = Int(screen.scrollOffset) - Int(screen.firstRow)
    return screen.rows.dropFirst(max(0, start)).prefix(Int(screen.scrollLen))
        .map { $0.spans.map(\.text).joined().replacing(/\s+$/, with: "") }
        .joined(separator: "\n")
}

struct TerminalRepresentable: UIViewRepresentable {
    let model: Model
    let screen: ScreenSnapshot?
    let red: Bool

    func makeUIView(context: Context) -> TerminalView {
        TerminalView(model: model)
    }

    func updateUIView(_ view: TerminalView, context: Context) {
        view.red = red
        view.show(screen)
    }
}

final class TerminalView: UIView, UIKeyInput {
    private unowned let model: Model
    private let regular = UIFont(name: "LilexNFM-Regular", size: 13) ?? .monospacedSystemFont(ofSize: 13, weight: .regular)
    private let bold = UIFont(name: "LilexNFM-Bold", size: 13) ?? .monospacedSystemFont(ofSize: 13, weight: .bold)
    private let cellHeight: CGFloat = 18
    private lazy var cellWidth = ("M" as NSString).size(withAttributes: [.font: regular]).width
    private var cols = 0
    private var rows = 0
    private var screen: ScreenSnapshot?
    private var position: ScrollPosition?
    private var panning = false
    private var velocity: CGFloat = 0
    private var fling: CADisplayLink?
    private var lastFrame: CFTimeInterval = 0
    private var finger = CGPoint.zero

    var red = false {
        didSet { if red != oldValue { setNeedsDisplay() } }
    }

    init(model: Model) {
        self.model = model
        super.init(frame: .zero)
        backgroundColor = UIColor(rgb: Palette.terminal)
        contentMode = .redraw
        isAccessibilityElement = true
        accessibilityIdentifier = "terminal"
        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped))
        let pan = UIPanGestureRecognizer(target: self, action: #selector(panned(_:)))
        addGestureRecognizer(tap)
        addGestureRecognizer(pan)
    }

    required init?(coder: NSCoder) { nil }

    func show(_ snapshot: ScreenSnapshot?) {
        screen = snapshot
        if !panning, fling == nil {
            position = snapshot?.position
        }
        accessibilityValue = snapshot.map(viewportText)
        setNeedsDisplay()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let newCols = max(1, Int(bounds.width / cellWidth))
        let newRows = max(1, Int(bounds.height / cellHeight))
        if (newCols, newRows) != (cols, rows) {
            (cols, rows) = (newCols, newRows)
            model.resize(cols: UInt16(cols), rows: UInt16(rows))
        }
    }

    override func draw(_ rect: CGRect) {
        guard let screen, let context = UIGraphicsGetCurrentContext() else { return }
        let at = position ?? screen.position
        let shift = CGFloat(at.fraction) * cellHeight
        let foreground = UIColor(rgb: Palette.text)
        for line in 0...rows {
            let index = Int(at.top) + line - Int(screen.firstRow)
            guard screen.rows.indices.contains(index) else { continue }
            let top = CGFloat(line) * cellHeight - shift
            var col = 0
            for span in screen.rows[index].spans {
                let width = spanWidth(span)
                let left = CGFloat(col) * cellWidth
                if let bg = span.bg {
                    context.setFillColor(UIColor(rgb: bg).cgColor)
                    context.fill(CGRect(x: left, y: top, width: CGFloat(width) * cellWidth, height: cellHeight))
                }
                let attributes = attributes(span, color: span.fg.map { UIColor(rgb: $0) } ?? foreground)
                if span.cells == 1 {
                    for (offset, scalar) in span.text.unicodeScalars.enumerated() {
                        draw(String(scalar), at: left + CGFloat(offset * 2) * cellWidth, top: top, attributes)
                    }
                } else {
                    draw(span.text, at: left, top: top, attributes)
                }
                col += width
            }
        }
        drawCursor(screen, at: at, shift: shift, context: context, foreground: foreground)
    }

    private func attributes(_ span: SpanSnapshot, color: UIColor) -> [NSAttributedString.Key: Any] {
        var attributes: [NSAttributedString.Key: Any] = [
            .font: span.attrs & 1 != 0 ? bold : regular,
            .foregroundColor: span.attrs & 16 != 0 ? color.withAlphaComponent(0.55) : color,
        ]
        if span.attrs & 4 != 0 {
            attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue
        }
        if span.attrs & 8 != 0 {
            attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue
        }
        return attributes
    }

    private func draw(_ text: String, at left: CGFloat, top: CGFloat, _ attributes: [NSAttributedString.Key: Any]) {
        (text as NSString).draw(at: CGPoint(x: left, y: top + (cellHeight - regular.lineHeight) / 2), withAttributes: attributes)
    }

    private func drawCursor(_ screen: ScreenSnapshot, at: ScrollPosition, shift: CGFloat, context: CGContext, foreground: UIColor) {
        guard let cursor = screen.cursor else { return }
        let absolute = Int(screen.scrollOffset) + Int(cursor.row)
        let line = absolute - Int(at.top)
        guard (0...rows).contains(line) else { return }
        let left = CGFloat(cursor.col) * cellWidth
        let top = CGFloat(line) * cellHeight - shift
        context.setFillColor((red ? UIColor(rgb: Palette.cursorRecording) : foreground).cgColor)
        switch cursor.shape {
        case 2: context.fill(CGRect(x: left, y: top, width: 2, height: cellHeight))
        case 3: context.fill(CGRect(x: left, y: top + cellHeight - 2, width: cellWidth, height: 2))
        default:
            context.fill(CGRect(x: left, y: top, width: cellWidth, height: cellHeight))
            if let under = cell(screen, col: Int(cursor.col), row: absolute - Int(screen.firstRow)) {
                draw(under, at: left, top: top, [.font: regular, .foregroundColor: UIColor(rgb: Palette.terminal)])
            }
        }
    }

    private func cell(_ screen: ScreenSnapshot, col: Int, row: Int) -> String? {
        guard screen.rows.indices.contains(row) else { return nil }
        var at = 0
        for span in screen.rows[row].spans {
            let step = span.cells == 1 || span.cells == 3 ? 2 : 1
            if span.cells >= 2 {
                if col == at { return span.text }
                at += step
                continue
            }
            for scalar in span.text.unicodeScalars {
                if col == at { return String(scalar) }
                at += step
            }
        }
        return nil
    }

    @objc private func tapped() {
        if isFirstResponder {
            resignFirstResponder()
        } else {
            becomeFirstResponder()
        }
    }

    override func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
        guard let pan = gesture as? UIPanGestureRecognizer else { return true }
        let velocity = pan.velocity(in: self)
        return abs(velocity.y) > abs(velocity.x)
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        stopFling()
        super.touchesBegan(touches, with: event)
    }

    @objc private func panned(_ pan: UIPanGestureRecognizer) {
        finger = pan.location(in: self)
        switch pan.state {
        case .began:
            stopFling()
            panning = true
        case .changed:
            let dy = pan.translation(in: self).y
            pan.setTranslation(.zero, in: self)
            move(by: -dy)
        case .ended:
            panning = false
            velocity = -pan.velocity(in: self).y
            if abs(velocity) > 50 {
                startFling()
            } else {
                settle()
            }
        default:
            panning = false
            settle()
        }
    }

    @discardableResult
    private func move(by pixels: CGFloat) -> Bool {
        let col = UInt16(max(0, min(cols - 1, Int(finger.x / cellWidth))))
        let row = UInt16(max(0, min(rows - 1, Int(finger.y / cellHeight))))
        guard let moved = model.scroll(rows: Float(pixels / cellHeight), col: col, row: row) else { return true }
        guard moved != position else { return false }
        position = moved
        setNeedsDisplay()
        return true
    }

    private func settle() {
        guard let rest = model.settle(), rest != position else { return }
        position = rest
        setNeedsDisplay()
    }

    private func startFling() {
        lastFrame = CACurrentMediaTime()
        let link = CADisplayLink(target: self, selector: #selector(flingStep(_:)))
        link.add(to: .main, forMode: .common)
        fling = link
    }

    private func stopFling() {
        fling?.invalidate()
        fling = nil
    }

    @objc private func flingStep(_ link: CADisplayLink) {
        let now = link.targetTimestamp
        let elapsed = now - lastFrame
        lastFrame = now
        let moved = move(by: velocity * elapsed)
        velocity *= pow(0.998, elapsed * 1000)
        if !moved || abs(velocity) < 20 {
            stopFling()
            settle()
        }
    }

    override var canBecomeFirstResponder: Bool { true }

    var hasText: Bool { true }

    func insertText(_ text: String) {
        model.type(text)
    }

    func deleteBackward() {
        model.press("backspace")
    }

    var autocorrectionType: UITextAutocorrectionType { get { .no } set {} }
    var autocapitalizationType: UITextAutocapitalizationType { get { .none } set {} }
    var spellCheckingType: UITextSpellCheckingType { get { .no } set {} }
    var smartQuotesType: UITextSmartQuotesType { get { .no } set {} }
    var smartDashesType: UITextSmartDashesType { get { .no } set {} }
    var smartInsertDeleteType: UITextSmartInsertDeleteType { get { .no } set {} }
    var keyboardAppearance: UIKeyboardAppearance { get { .dark } set {} }
    var inlinePredictionType: UITextInlinePredictionType { get { .no } set {} }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        var unhandled = Set<UIPress>()
        for press in presses {
            guard let key = press.key, !key.modifierFlags.contains(.command) else {
                unhandled.insert(press)
                continue
            }
            let mods = modifierBits(key.modifierFlags)
            if let name = engineName(key.keyCode) {
                model.press(name, mods: mods)
            } else if mods & 6 != 0, let char = key.charactersIgnoringModifiers.first {
                let text = String(char)
                model.press(text == " " ? "space" : text.lowercased(), mods: mods, text: text)
            } else {
                unhandled.insert(press)
            }
        }
        if !unhandled.isEmpty {
            super.pressesBegan(unhandled, with: event)
        }
    }

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        action == #selector(paste(_:)) ? UIPasteboard.general.hasStrings : super.canPerformAction(action, withSender: sender)
    }

    override func paste(_ sender: Any?) {
        model.paste(UIPasteboard.general.string ?? "")
    }
}
