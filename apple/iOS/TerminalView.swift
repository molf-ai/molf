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

enum Handle {
    case start
    case end
}

func extend(_ range: CellRange, moving handle: Handle, to cell: (UInt64, UInt16)) -> (CellRange, Handle) {
    var start = (range.startRow, range.startCol)
    var end = (range.endRow, range.endCol)
    var handle = handle
    switch handle {
    case .start: start = cell
    case .end: end = cell
    }
    if end < start {
        swap(&start, &end)
        handle = handle == .start ? .end : .start
    }
    let moved = CellRange(revision: range.revision, startRow: start.0, startCol: start.1, endRow: end.0, endCol: end.1)
    return (moved, handle)
}

struct TerminalRepresentable: UIViewRepresentable {
    let model: Model
    let red: Bool

    func makeUIView(context: Context) -> TerminalView {
        let view = TerminalView(model: model)
        model.terminal = view
        view.show(model.screen)
        return view
    }

    func updateUIView(_ view: TerminalView, context: Context) {
        view.red = red
    }
}

final class TerminalView: UIView, UIKeyInput, UIEditMenuInteractionDelegate {
    private unowned let model: Model
    private let painter: Painter = {
        let regular = UIFont(name: "LilexNFM-Regular", size: 13) ?? .monospacedSystemFont(ofSize: 13, weight: .regular)
        let bold = UIFont(name: "LilexNFM-Bold", size: 13) ?? .monospacedSystemFont(ofSize: 13, weight: .bold)
        return Painter(regular: regular, bold: bold, cellWidth: ("M" as NSString).size(withAttributes: [.font: regular]).width, cellHeight: 18)
    }()
    private var cellHeight: CGFloat { painter.cellHeight }
    private var cellWidth: CGFloat { painter.cellWidth }
    private var cols = 0
    private var rows = 0
    private var screen: ScreenSnapshot?
    private var position: ScrollPosition?
    private var panning = false
    private var velocity: CGFloat = 0
    private var fling: CADisplayLink?
    private var lastFrame: CFTimeInterval = 0
    private var finger = CGPoint.zero
    private var selection: CellRange?
    private var link: URL?
    private var dragging: Handle?
    private lazy var editMenu = UIEditMenuInteraction(delegate: self)

    var red = false {
        didSet { if red != oldValue { setNeedsDisplay() } }
    }

    init(model: Model) {
        self.model = model
        super.init(frame: .zero)
        backgroundColor = Palette.terminal
        contentMode = .redraw
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (view: TerminalView, _: UITraitCollection) in
            view.setNeedsDisplay()
        }
        isAccessibilityElement = true
        accessibilityIdentifier = "terminal"
        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped))
        let pan = UIPanGestureRecognizer(target: self, action: #selector(panned(_:)))
        let press = UILongPressGestureRecognizer(target: self, action: #selector(pressed(_:)))
        press.minimumPressDuration = 0.4
        addGestureRecognizer(tap)
        addGestureRecognizer(pan)
        addGestureRecognizer(press)
        addInteraction(editMenu)
    }

    required init?(coder: NSCoder) { nil }

    func show(_ snapshot: ScreenSnapshot?) {
        let (before, beforeAt) = (screen, position)
        screen = snapshot
        if let bg = snapshot?.bg, bg != before?.bg {
            backgroundColor = UIColor(rgb: bg)
        }
        if !panning, fling == nil {
            position = snapshot?.position
        }
        guard let changed = changedLines(from: before, at: beforeAt, to: screen, at: position, lines: rows) else { return setNeedsDisplay() }
        let shift = CGFloat(position?.fraction ?? 0) * cellHeight
        for line in changed {
            setNeedsDisplay(CGRect(x: 0, y: CGFloat(line) * cellHeight - shift - 1, width: bounds.width, height: cellHeight + 2))
        }
    }

    override var accessibilityValue: String? {
        get { screen.map(viewportText) }
        set {}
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
        let foreground = UIColor(rgb: screen.fg)
        let ink = foreground.cgColor
        let first = max(0, Int(((rect.minY + shift) / cellHeight).rounded(.down)))
        let last = min(rows, Int(((rect.maxY + shift) / cellHeight).rounded(.up)))
        for line in first...max(first, last) {
            guard let content = row(screen, at.top + UInt64(line)) else { continue }
            let top = CGFloat(line) * cellHeight - shift
            painter.paint(content, left: 0, top: top, foreground: ink, in: context)
            tint(row: at.top + UInt64(line), top: top, context: context)
        }
        drawCursor(screen, at: at, shift: shift, context: context, foreground: foreground)
        drawHandles(context: context)
    }

    private func tint(row absolute: UInt64, top: CGFloat, context: CGContext) {
        guard let selection, (selection.startRow...selection.endRow).contains(absolute) else { return }
        let from = absolute == selection.startRow ? Int(selection.startCol) : 0
        let to = absolute == selection.endRow ? Int(selection.endCol) : Int(screen?.cols ?? UInt16(cols)) - 1
        if let screen, let fill = screen.selectionBg {
            painter.paintSelection(
                row(screen, absolute), from: from, to: to, left: 0, top: top,
                fill: painter.color(fill), ink: screen.selectionFg.map(painter.color), in: context
            )
            return
        }
        context.setFillColor(UIColor(red: 10 / 255, green: 132 / 255, blue: 1, alpha: 0.3).cgColor)
        context.fill(CGRect(x: CGFloat(from) * cellWidth, y: top, width: CGFloat(to - from + 1) * cellWidth, height: cellHeight))
    }

    private func drawHandles(context: CGContext) {
        guard let selection, let start = cellOrigin(selection.startRow, selection.startCol),
              let end = cellOrigin(selection.endRow, selection.endCol + 1)
        else { return }
        context.setFillColor(UIColor(red: 10 / 255, green: 132 / 255, blue: 1, alpha: 1).cgColor)
        context.fill(CGRect(x: start.x - 1, y: start.y - 2, width: 2, height: cellHeight + 2))
        context.fillEllipse(in: CGRect(x: start.x - 5, y: start.y - 10, width: 10, height: 10))
        context.fill(CGRect(x: end.x - 1, y: end.y, width: 2, height: cellHeight + 2))
        context.fillEllipse(in: CGRect(x: end.x - 5, y: end.y + cellHeight, width: 10, height: 10))
    }

    private func cellOrigin(_ row: UInt64, _ col: UInt16) -> CGPoint? {
        guard let screen else { return nil }
        let at = position ?? screen.position
        let line = CGFloat(Int64(row) - Int64(at.top)) - CGFloat(at.fraction)
        return CGPoint(x: CGFloat(col) * cellWidth, y: line * cellHeight)
    }

    private func cell(at point: CGPoint) -> (UInt64, UInt16)? {
        guard let screen else { return nil }
        let at = position ?? screen.position
        let line = Int64(((point.y / cellHeight) + CGFloat(at.fraction)).rounded(.down))
        let row = Int64(at.top) + line
        guard row >= 0 else { return nil }
        let col = max(0, min(cols - 1, Int(point.x / cellWidth)))
        return (UInt64(row), UInt16(col))
    }

    private var selectionRect: CGRect? {
        guard let selection, let start = cellOrigin(selection.startRow, selection.startCol),
              let end = cellOrigin(selection.endRow, selection.endCol + 1)
        else { return nil }
        let left = selection.startRow == selection.endRow ? start.x : 0
        let right = selection.startRow == selection.endRow ? end.x : bounds.width
        return CGRect(x: left, y: start.y, width: right - left, height: end.y + cellHeight - start.y)
    }

    private func handle(near point: CGPoint) -> Handle? {
        guard let selection, let start = cellOrigin(selection.startRow, selection.startCol),
              let end = cellOrigin(selection.endRow, selection.endCol + 1)
        else { return nil }
        let reach: CGFloat = 24
        if hypot(point.x - start.x, point.y - start.y) < reach { return .start }
        if hypot(point.x - end.x, point.y - (end.y + cellHeight)) < reach { return .end }
        return nil
    }

    @objc private func pressed(_ press: UILongPressGestureRecognizer) {
        guard press.state == .began, let cell = cell(at: press.location(in: self)) else { return }
        if let found = model.linkAt(row: cell.0, col: cell.1) {
            selection = found.range
            link = URL(string: found.url)
        } else if let word = model.wordAt(row: cell.0, col: cell.1) {
            selection = word
            link = nil
        } else {
            return
        }
        setNeedsDisplay()
        showMenu()
    }

    private func showMenu() {
        guard let rect = selectionRect else { return }
        editMenu.presentEditMenu(with: UIEditMenuConfiguration(identifier: nil, sourcePoint: CGPoint(x: rect.midX, y: rect.minY)))
    }

    private func clearSelection() {
        selection = nil
        link = nil
        dragging = nil
        editMenu.dismissMenu()
        setNeedsDisplay()
    }

    func editMenuInteraction(_ interaction: UIEditMenuInteraction, targetRectFor configuration: UIEditMenuConfiguration) -> CGRect {
        selectionRect ?? .zero
    }

    func editMenuInteraction(_ interaction: UIEditMenuInteraction, menuFor configuration: UIEditMenuConfiguration, suggestedActions: [UIMenuElement]) -> UIMenu? {
        guard let selection else { return UIMenu(children: suggestedActions) }
        var actions: [UIMenuElement] = []
        if let link {
            actions.append(UIAction(title: String(localized: .openLink), image: UIImage(systemName: "safari")) { [weak self] _ in
                UIApplication.shared.open(link)
                self?.clearSelection()
            })
        }
        actions += suggestedActions
        actions.append(UIAction(title: String(localized: .shareEllipsis), image: UIImage(systemName: "square.and.arrow.up")) { [weak self] _ in
            self?.share(selection)
        })
        return UIMenu(children: actions)
    }

    private func share(_ range: CellRange) {
        let anchor = selectionRect ?? bounds
        let link = link
        Task {
            let item: Any? = if let link { link } else { await model.text(of: range) }
            guard let item, let presenter = window?.rootViewController.map(topmost) else { return }
            let sheet = UIActivityViewController(activityItems: [item], applicationActivities: nil)
            sheet.popoverPresentationController?.sourceView = self
            sheet.popoverPresentationController?.sourceRect = anchor
            presenter.present(sheet, animated: true)
            clearSelection()
        }
    }

    private func drawCursor(_ screen: ScreenSnapshot, at: ScrollPosition, shift: CGFloat, context: CGContext, foreground: UIColor) {
        guard let cursor = screen.cursor else { return }
        let absolute = Int(screen.scrollOffset) + Int(cursor.row)
        let line = absolute - Int(at.top)
        guard (0...rows).contains(line) else { return }
        let left = CGFloat(cursor.col) * cellWidth
        let top = CGFloat(line) * cellHeight - shift
        context.setFillColor((red ? Palette.cursorRecording.resolvedColor(with: traitCollection) : screen.cursorColor.map { UIColor(rgb: $0) } ?? foreground).cgColor)
        switch cursor.shape {
        case 2: context.fill(CGRect(x: left, y: top, width: 2, height: cellHeight))
        case 3: context.fill(CGRect(x: left, y: top + cellHeight - 2, width: cellWidth, height: 2))
        default:
            context.fill(CGRect(x: left, y: top, width: cellWidth, height: cellHeight))
            if let under = character(screen, col: Int(cursor.col), row: absolute - Int(screen.firstRow)) {
                painter.paint(under, bold: false, x: left, top: top, color: painter.color(screen.cursorText ?? screen.bg), in: context)
            }
        }
    }

    @objc private func tapped() {
        if selection != nil {
            clearSelection()
        } else if isFirstResponder {
            resignFirstResponder()
        } else {
            becomeFirstResponder()
        }
    }

    override func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
        guard let pan = gesture as? UIPanGestureRecognizer else { return true }
        dragging = handle(near: pan.location(in: self))
        if dragging != nil {
            return true
        }
        let velocity = pan.velocity(in: self)
        return abs(velocity.y) > abs(velocity.x)
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        stopFling()
        super.touchesBegan(touches, with: event)
    }

    @objc private func panned(_ pan: UIPanGestureRecognizer) {
        finger = pan.location(in: self)
        if let handle = dragging, let selection {
            if let cell = cell(at: finger) {
                (self.selection, dragging) = extend(selection, moving: handle, to: cell)
                link = nil
                setNeedsDisplay()
            }
            if pan.state == .ended || pan.state == .cancelled {
                dragging = nil
                showMenu()
            }
            return
        }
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
        switch action {
        case #selector(copy(_:)): selection != nil
        case #selector(paste(_:)): UIPasteboard.general.hasStrings || UIPasteboard.general.hasImages
        default: false
        }
    }

    override func copy(_ sender: Any?) {
        guard let selection else { return }
        model.copy(selection)
        clearSelection()
    }

    override func paste(_ sender: Any?) {
        if let images = UIPasteboard.general.images, !images.isEmpty {
            model.trace("attach: \(images.count) pasted")
            model.attach(images)
        } else {
            model.paste(UIPasteboard.general.string ?? "")
        }
        clearSelection()
    }
}

@MainActor
private func topmost(_ controller: UIViewController) -> UIViewController {
    controller.presentedViewController.map(topmost) ?? controller
}
