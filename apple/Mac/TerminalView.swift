import AppKit
import SwiftUI

func engineName(_ keyCode: UInt16) -> String? {
    switch keyCode {
    case 36, 76: "enter"
    case 48: "tab"
    case 51: "backspace"
    case 117: "delete"
    case 53: "escape"
    case 123: "left"
    case 124: "right"
    case 125: "down"
    case 126: "up"
    case 115: "home"
    case 119: "end"
    case 116: "pageup"
    case 121: "pagedown"
    case 114: "insert"
    default: [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111].firstIndex(of: keyCode).map { "f\($0 + 1)" }
    }
}

func modifierBits(_ flags: NSEvent.ModifierFlags) -> UInt8 {
    (flags.contains(.shift) ? 1 : 0) | (flags.contains(.control) ? 2 : 0) | (flags.contains(.option) ? 4 : 0)
}

extension NSColor {
    convenience init(rgb: UInt32, alpha: CGFloat = 1) {
        self.init(
            srgbRed: CGFloat((rgb >> 16) & 0xFF) / 255,
            green: CGFloat((rgb >> 8) & 0xFF) / 255,
            blue: CGFloat(rgb & 0xFF) / 255,
            alpha: alpha
        )
    }
}

struct TerminalPane: NSViewRepresentable {
    let model: Model
    let session: UInt64
    let focused: Bool
    let onFocus: () -> Void

    func makeNSView(context: Context) -> TerminalView {
        TerminalView(model: model, session: session)
    }

    func updateNSView(_ view: TerminalView, context: Context) {
        view.onFocus = onFocus
        view.wanted = focused
    }

    static func dismantleNSView(_ view: TerminalView, coordinator: ()) {
        view.leave()
    }
}

final class TerminalView: NSView, NSTextInputClient, NSMenuItemValidation {
    private unowned let model: Model
    let session: UInt64
    private var regular: NSFont
    private var painter: Painter
    private let pad = CGSize(width: 10, height: 8)
    private var cellWidth: CGFloat { painter.cellWidth }
    private var cellHeight: CGFloat { painter.cellHeight }
    private var cols: UInt16 = 0
    private var rows: UInt16 = 0
    private var attached = false
    private var screen: ScreenSnapshot?
    private var selection: SelectionSnapshot?
    private var position: ScrollPosition?
    private var scrolling = false
    private var marked = NSAttributedString()
    private var bells: UInt64?
    private var blink: Timer?
    private var blinkedOff = false
    var onFocus: () -> Void = {}
    var wanted = false {
        didSet { if wanted, !oldValue { take() } }
    }

    init(model: Model, session: UInt64) {
        self.model = model
        self.session = session
        regular = model.look.font(bold: false)
        painter = paint(with: model.look)
        super.init(frame: .zero)
        clipsToBounds = true
        model.terminals[session] = Weak(value: self)
        setAccessibilityRole(.textArea)
        setAccessibilityIdentifier("terminal")
    }

    required init?(coder: NSCoder) { nil }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    override var isOpaque: Bool { true }

    func restyle() {
        regular = model.look.font(bold: false)
        painter = paint(with: model.look)
        needsLayout = true
        needsDisplay = true
    }

    func leave() {
        if model.terminals[session]?.value === self {
            model.terminals[session] = nil
            model.core.detach(host: local, session: session)
        }
    }

    private func take() {
        guard let window, window.firstResponder !== self else { return }
        window.makeFirstResponder(self)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if wanted {
            DispatchQueue.main.async { [weak self] in self?.take() }
        }
    }

    override func becomeFirstResponder() -> Bool {
        needsDisplay = true
        DispatchQueue.main.async { [weak self] in self?.keepBlinking() }
        onFocus()
        return true
    }

    override func resignFirstResponder() -> Bool {
        needsDisplay = true
        DispatchQueue.main.async { [weak self] in self?.keepBlinking() }
        return true
    }

    override func layout() {
        super.layout()
        let newCols = UInt16(max(1, Int((bounds.width - pad.width * 2) / cellWidth)))
        let newRows = UInt16(max(1, Int((bounds.height - pad.height * 2) / cellHeight)))
        guard (newCols, newRows) != (cols, rows) else { return }
        (cols, rows) = (newCols, newRows)
        if attached {
            model.core.resize(host: local, session: session, cols: cols, rows: rows)
        } else {
            attached = true
            model.terminals[session] = Weak(value: self)
            model.core.setColors(host: local, session: session, colors: model.colors)
            model.core.attach(host: local, session: session, cols: cols, rows: rows)
        }
    }

    var debugState: String {
        "cols \(cols) rows \(rows) cell \(cellWidth)x\(cellHeight) screen \(screen.map { "\($0.cols)x\($0.scrollLen) rows \($0.rows.count) top \($0.position.top)" } ?? "nil") selection \(String(describing: selection))"
    }

    func refresh() {
        let (before, beforeAt, selected) = (screen, position, selection)
        screen = model.core.screen(host: local, session: session)
        selection = model.core.selection(host: local, session: session)
        if !scrolling {
            position = screen?.position
        }
        let changed = selection == selected ? changedLines(from: before, at: beforeAt, to: screen, at: position, lines: Int(rows)) : nil
        if let rung = screen?.bells, let heard = bells, rung > heard, model.look.visualBell {
            flash()
        }
        bells = screen?.bells
        keepBlinking()
        if model.finding == session, model.found != screen?.search?.found {
            model.found = screen?.search?.found
        }
        guard let changed else { return needsDisplay = true }
        changed.forEach { setNeedsDisplay(lineRect($0)) }
    }

    private func lineRect(_ line: Int) -> NSRect {
        let shift = CGFloat((position ?? screen?.position)?.fraction ?? 0) * cellHeight
        return NSRect(x: 0, y: pad.height + CGFloat(line) * cellHeight - shift - 1, width: bounds.width, height: cellHeight + 2)
    }

    private var foreground: NSColor { NSColor(rgb: screen?.fg ?? model.colors.fg) }
    private var background: NSColor { NSColor(rgb: screen?.bg ?? model.colors.bg) }

    override func draw(_ dirtyRect: NSRect) {
        background.setFill()
        dirtyRect.fill()
        guard let screen, let context = NSGraphicsContext.current?.cgContext else { return }
        let at = position ?? screen.position
        let shift = CGFloat(at.fraction) * cellHeight
        let first = max(0, Int(((dirtyRect.minY - pad.height + shift) / cellHeight).rounded(.down)))
        let last = min(Int(rows), Int(((dirtyRect.maxY - pad.height + shift) / cellHeight).rounded(.up)))
        let ink = painter.color(screen.fg)
        for line in first...max(first, last) {
            guard let content = row(screen, at.top + UInt64(line)) else { continue }
            let top = pad.height + CGFloat(line) * cellHeight - shift
            painter.paint(content, left: pad.width, top: top, foreground: ink, in: context)
            tint(row: at.top + UInt64(line), top: top)
        }
        drawCursor(screen, at: at, shift: shift, in: context)
    }

    private func flash() {
        wantsLayer = true
        let veil = CALayer()
        veil.frame = bounds
        veil.backgroundColor = foreground.withAlphaComponent(0.12).cgColor
        layer?.addSublayer(veil)
        CATransaction.begin()
        CATransaction.setCompletionBlock { veil.removeFromSuperlayer() }
        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = 1
        fade.toValue = 0
        fade.duration = 0.3
        veil.opacity = 0
        veil.add(fade, forKey: "fade")
        CATransaction.commit()
    }

    private var focused: Bool {
        window?.isKeyWindow == true && window?.firstResponder === self
    }

    private func keepBlinking() {
        let wanted = screen?.cursor?.blink == true && focused
        guard wanted != (blink != nil) else { return }
        blink?.invalidate()
        blink = nil
        blinkedOff = false
        guard wanted else { return }
        blink = Timer.scheduledTimer(withTimeInterval: 0.6, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.blinkedOff.toggle()
                self.invalidateCursor()
            }
        }
    }

    private func invalidateCursor() {
        guard let screen, let line = cursorLine(screen, at: position ?? screen.position) else { return }
        setNeedsDisplay(lineRect(line))
    }

    func focusAgain() {
        window?.makeFirstResponder(self)
    }

    var search: SearchSnapshot? { screen?.search }

    private var screenCols: Int { max(Int(screen?.cols ?? cols), 1) }

    private func mark(_ found: CellMatch, top: CGFloat, row: UInt64, color: NSColor) {
        let columns = screenCols
        let start = Int(found.row) * columns + Int(found.col)
        let end = start + Int(found.len)
        let from = max(start, Int(row) * columns)
        let to = min(end, (Int(row) + 1) * columns)
        guard from < to else { return }
        color.setFill()
        NSRect(x: pad.width + CGFloat(from - Int(row) * columns) * cellWidth, y: top, width: CGFloat(to - from) * cellWidth, height: cellHeight)
            .fill(using: .sourceOver)
    }

    private func tint(row absolute: UInt64, top: CGFloat) {
        if let search {
            for found in search.matches where found.row <= absolute && absolute <= found.row + UInt64(found.len) / UInt64(screenCols) + 1 {
                let current = found == search.current
                mark(found, top: top, row: absolute, color: current ? NSColor.systemOrange.withAlphaComponent(0.6) : NSColor.systemYellow.withAlphaComponent(0.3))
            }
        }
        guard let selection, (selection.startRow...selection.endRow).contains(absolute) else { return }
        let from = absolute == selection.startRow ? Int(selection.startCol) : 0
        let to = absolute == selection.endRow ? Int(selection.endCol) : screenCols - 1
        guard let screen, let fill = screen.selectionBg, let context = NSGraphicsContext.current?.cgContext else {
            NSColor.selectedTextBackgroundColor.withAlphaComponent(0.6).setFill()
            NSRect(x: pad.width + CGFloat(from) * cellWidth, y: top, width: CGFloat(to - from + 1) * cellWidth, height: cellHeight)
                .fill(using: .plusLighter)
            return
        }
        painter.paintSelection(
            row(screen, absolute), from: from, to: to, left: pad.width, top: top,
            fill: painter.color(fill), ink: screen.selectionFg.map(painter.color), in: context
        )
    }

    private var cursorCell: (x: CGFloat, y: CGFloat)? {
        guard let screen, let cursor = screen.cursor else { return nil }
        let at = position ?? screen.position
        let line = Int(screen.scrollOffset) + Int(cursor.row) - Int(at.top)
        guard (0...Int(rows)).contains(line) else { return nil }
        return (pad.width + CGFloat(cursor.col) * cellWidth, pad.height + CGFloat(line) * cellHeight - CGFloat(at.fraction) * cellHeight)
    }

    private func drawCursor(_ screen: ScreenSnapshot, at: ScrollPosition, shift: CGFloat, in context: CGContext) {
        guard let cursor = screen.cursor, let (left, top) = cursorCell else { return }
        if blinkedOff, marked.length == 0 {
            return
        }
        let color = model.dictating == session ? NSColor.systemRed : screen.cursorColor.map { NSColor(rgb: $0) } ?? foreground
        color.setFill()
        if marked.length > 0 {
            let text = NSMutableAttributedString(attributedString: marked)
            text.addAttributes([.font: regular, .foregroundColor: foreground, .underlineStyle: NSUnderlineStyle.single.rawValue], range: NSRange(location: 0, length: text.length))
            background.setFill()
            NSRect(x: left, y: top, width: text.size().width, height: cellHeight).fill()
            text.draw(at: CGPoint(x: left, y: top + painter.textTop))
            return
        }
        switch cursor.shape {
        case 2: NSRect(x: left, y: top, width: 2, height: cellHeight).fill()
        case 3: NSRect(x: left, y: top + cellHeight - 2, width: cellWidth, height: 2).fill()
        default:
            if !focused {
                NSBezierPath(rect: NSRect(x: left + 0.5, y: top + 0.5, width: cellWidth - 1, height: cellHeight - 1)).stroke()
                return
            }
            NSRect(x: left, y: top, width: cellWidth, height: cellHeight).fill()
            let absolute = Int(screen.scrollOffset) + Int(cursor.row) - Int(screen.firstRow)
            if let under = character(screen, col: Int(cursor.col), row: absolute) {
                painter.paint(under, bold: false, x: left, top: top, color: screen.cursorText.map(painter.color) ?? background.cgColor, in: context)
            }
        }
    }

    private func cell(at point: NSPoint) -> (col: Float, row: UInt64)? {
        guard let screen else { return nil }
        let at = position ?? screen.position
        let line = Int64(((point.y - pad.height) / cellHeight + CGFloat(at.fraction)).rounded(.down))
        let row = Int64(at.top) + line
        guard row >= 0 else { return nil }
        return (Float(max(0, (point.x - pad.width) / cellWidth)), UInt64(row))
    }

    private func grid(at point: NSPoint) -> (col: UInt16, row: UInt16) {
        let col = max(0, min(Int(cols) - 1, Int((point.x - pad.width) / cellWidth)))
        let row = max(0, min(Int(rows) - 1, Int((point.y - pad.height) / cellHeight)))
        return (UInt16(col), UInt16(row))
    }

    private var linkClicked = false

    private func programHasMouse(_ event: NSEvent) -> Bool {
        screen?.mouse == true && !event.modifierFlags.contains(.shift)
    }

    private func report(_ event: NSEvent, kind: UInt8, button: UInt8) {
        let point = convert(event.locationInWindow, from: nil)
        let x = Float(max(0, min(point.x - pad.width, CGFloat(cols) * cellWidth - 1)))
        let y = Float(max(0, min(point.y - pad.height, CGFloat(rows) * cellHeight - 1)))
        model.core.mouse(
            host: local, session: session, kind: kind, button: button, mods: modifierBits(event.modifierFlags),
            x: x, y: y, cellWidth: Float(cellWidth), cellHeight: Float(cellHeight)
        )
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        trackingAreas.forEach(removeTrackingArea)
        addTrackingArea(NSTrackingArea(rect: bounds, options: [.mouseMoved, .activeInKeyWindow, .inVisibleRect, .cursorUpdate], owner: self))
    }

    override func cursorUpdate(with event: NSEvent) {
        NSCursor.iBeam.set()
    }

    override func mouseMoved(with event: NSEvent) {
        if programHasMouse(event) {
            report(event, kind: 2, button: 0)
        }
    }

    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        let point = convert(event.locationInWindow, from: nil)
        linkClicked = false
        if event.modifierFlags.contains(.command), let (col, row) = cell(at: point),
           let url = model.core.linkAt(host: local, session: session, col: col, row: row).flatMap(URL.init(string:)) {
            linkClicked = true
            NSWorkspace.shared.open(url)
            return
        }
        if programHasMouse(event) {
            return report(event, kind: 0, button: 1)
        }
        guard let (col, row) = cell(at: point) else { return }
        selection = model.core.selectStart(host: local, session: session, col: col, row: row, clicks: UInt8(min(event.clickCount, 3)))
        needsDisplay = true
    }

    override func mouseDragged(with event: NSEvent) {
        if linkClicked { return }
        if programHasMouse(event) {
            return report(event, kind: 2, button: 1)
        }
        guard let (col, row) = cell(at: convert(event.locationInWindow, from: nil)) else { return }
        selection = model.core.selectExtend(host: local, session: session, col: col, row: row)
        needsDisplay = true
    }

    override func mouseUp(with event: NSEvent) {
        if linkClicked {
            linkClicked = false
            return
        }
        if programHasMouse(event) {
            report(event, kind: 1, button: 1)
        }
    }

    override func rightMouseDown(with event: NSEvent) {
        guard programHasMouse(event) else { return super.rightMouseDown(with: event) }
        report(event, kind: 0, button: 3)
    }

    override func rightMouseUp(with event: NSEvent) {
        guard programHasMouse(event) else { return super.rightMouseUp(with: event) }
        report(event, kind: 1, button: 3)
    }

    override func otherMouseDown(with event: NSEvent) {
        if programHasMouse(event) {
            report(event, kind: 0, button: 2)
        }
    }

    override func otherMouseUp(with event: NSEvent) {
        if programHasMouse(event) {
            report(event, kind: 1, button: 2)
        }
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        let menu = NSMenu()
        menu.addItem(withTitle: String(localized: .copy), action: #selector(copy(_:)), keyEquivalent: "")
        menu.addItem(withTitle: String(localized: .paste), action: #selector(paste(_:)), keyEquivalent: "")
        return menu
    }

    override func scrollWheel(with event: NSEvent) {
        let pixels = event.hasPreciseScrollingDeltas ? event.scrollingDeltaY : event.scrollingDeltaY * cellHeight
        let (col, row) = grid(at: convert(event.locationInWindow, from: nil))
        scrolling = true
        if let moved = model.core.scroll(host: local, session: session, rows: Float(-pixels / cellHeight), col: col, row: row) {
            position = moved
            needsDisplay = true
        }
        let over = event.momentumPhase == .ended || (event.momentumPhase == [] && (event.phase == .ended || event.phase == []))
        if over {
            scrolling = false
            if let rest = model.core.scrollSettle(host: local, session: session) {
                position = rest
                needsDisplay = true
            }
        }
    }

    override func keyDown(with event: NSEvent) {
        let mods = modifierBits(event.modifierFlags)
        if !hasMarkedText(), let name = engineName(event.keyCode) {
            clearSelection()
            model.core.key(host: local, session: session, key: name, mods: mods, text: nil)
            return
        }
        if !hasMarkedText(), !event.modifierFlags.isDisjoint(with: [.control, .option]), let char = event.charactersIgnoringModifiers?.first {
            clearSelection()
            let text = String(char)
            let typed = event.modifierFlags.contains(.control) ? text : event.characters ?? text
            model.core.key(host: local, session: session, key: text == " " ? "space" : text.lowercased(), mods: mods, text: typed)
            return
        }
        interpretKeyEvents([event])
    }

    override func doCommand(by selector: Selector) {}

    private func clearSelection() {
        guard selection != nil else { return }
        selection = nil
        needsDisplay = true
    }

    @objc func copy(_ sender: Any?) {
        guard let read = model.core.selectionTake(host: local, session: session) else { return }
        clearSelection()
        let core = model.core
        let session = session
        Task {
            if let text = await Task.detached(operation: { core.selectionText(host: local, session: session, read: read) }).value {
                model.copy(text)
            }
        }
    }

    @objc func paste(_ sender: Any?) {
        guard let text = pastedPaths() ?? NSPasteboard.general.string(forType: .string), !text.isEmpty else { return pasteImage() }
        let lines = text.split(whereSeparator: \.isNewline).count
        guard model.look.confirmPaste, lines > 1, let window else {
            return model.core.paste(host: local, session: session, text: text)
        }
        let alert = NSAlert()
        alert.messageText = String(localized: .pasteTitle)
        alert.informativeText = String(localized: .pasteBody(lines: lines))
        alert.addButton(withTitle: String(localized: .pasteConfirm))
        alert.addButton(withTitle: String(localized: .cancel))
        alert.beginSheetModal(for: window) { [weak self] answer in
            guard answer == .alertFirstButtonReturn, let self else { return }
            MainActor.assumeIsolated { self.model.core.paste(host: local, session: self.session, text: text) }
        }
    }

    private func pastedPaths() -> String? {
        let urls = NSPasteboard.general.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
        return urls.isEmpty ? nil : urls.map { shellEscaped($0.path) }.joined(separator: " ")
    }

    private func pasteImage() {
        let pasteboard = NSPasteboard.general
        guard let data = pasteboard.data(forType: .png)
            ?? pasteboard.data(forType: .tiff).flatMap({ NSBitmapImageRep(data: $0)?.representation(using: .png, properties: [:]) })
        else { return }
        let (core, session) = (model.core, session)
        Task.detached { _ = core.attachImage(host: local, session: session, data: data, format: "png") }
    }

    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        switch item.action {
        case #selector(copy(_:)): selection != nil
        case #selector(paste(_:)): NSPasteboard.general.availableType(from: [.fileURL, .string, .png, .tiff]) != nil
        default: true
        }
    }

    func insertText(_ string: Any, replacementRange: NSRange) {
        let text = (string as? NSAttributedString)?.string ?? string as? String ?? ""
        marked = NSAttributedString()
        guard !text.isEmpty else { return }
        clearSelection()
        model.core.text(host: local, session: session, text: text)
        needsDisplay = true
    }

    func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
        marked = (string as? NSAttributedString) ?? NSAttributedString(string: string as? String ?? "")
        needsDisplay = true
    }

    func unmarkText() {
        marked = NSAttributedString()
        needsDisplay = true
    }

    func selectedRange() -> NSRange { NSRange(location: NSNotFound, length: 0) }
    func markedRange() -> NSRange { marked.length > 0 ? NSRange(location: 0, length: marked.length) : NSRange(location: NSNotFound, length: 0) }
    func hasMarkedText() -> Bool { marked.length > 0 }
    func attributedSubstring(forProposedRange range: NSRange, actualRange: NSRangePointer?) -> NSAttributedString? { nil }
    func validAttributesForMarkedText() -> [NSAttributedString.Key] { [] }
    func characterIndex(for point: NSPoint) -> Int { NSNotFound }

    func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect {
        let (left, top) = cursorCell ?? (pad.width, pad.height)
        let local = NSRect(x: left, y: top, width: cellWidth, height: cellHeight)
        return window?.convertToScreen(convert(local, to: nil)) ?? .zero
    }

    override func accessibilityValue() -> Any? {
        screen.map(viewportText)
    }
}

@MainActor
private func paint(with look: Look) -> Painter {
    let regular = look.font(bold: false)
    return Painter(
        regular: regular,
        bold: look.font(bold: true),
        cellWidth: ceil(("M" as NSString).size(withAttributes: [.font: regular]).width * 100) / 100,
        cellHeight: lineHeight(regular)
    )
}

func shellEscaped(_ path: String) -> String {
    String(path.flatMap { #" \'"`$&|;<>()[]{}*?!#~"#.contains($0) ? ["\\", $0] : [$0] })
}
