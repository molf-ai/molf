import CoreGraphics
import CoreText
import Foundation

enum Attrs {
    static let bold: UInt8 = 1
    static let italic: UInt8 = 2
    static let underline: UInt8 = 4
    static let strikethrough: UInt8 = 8
    static let faint: UInt8 = 16
}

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

func character(_ screen: ScreenSnapshot, col: Int, row: Int) -> String? {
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

func row(_ screen: ScreenSnapshot, _ absolute: UInt64) -> RowSnapshot? {
    let index = Int(absolute) - Int(screen.firstRow)
    return screen.rows.indices.contains(index) ? screen.rows[index] : nil
}

func cursorLine(_ screen: ScreenSnapshot, at: ScrollPosition) -> Int? {
    screen.cursor.map { Int(screen.scrollOffset) + Int($0.row) - Int(at.top) }
}

func changedLines(from old: ScreenSnapshot?, at oldAt: ScrollPosition?, to new: ScreenSnapshot?, at newAt: ScrollPosition?, lines: Int) -> IndexSet? {
    guard let old, let new, let oldAt, let newAt, oldAt == newAt, old.cols == new.cols, old.fg == new.fg, old.bg == new.bg,
          old.search == new.search, old.cursorColor == new.cursorColor, old.cursorText == new.cursorText,
          old.selectionBg == new.selectionBg, old.selectionFg == new.selectionFg
    else { return nil }
    var changed = IndexSet((0...lines).filter { row(old, newAt.top + UInt64($0)) != row(new, newAt.top + UInt64($0)) })
    if old.cursor != new.cursor || old.scrollOffset != new.scrollOffset {
        for line in [cursorLine(old, at: oldAt), cursorLine(new, at: newAt)].compactMap({ $0 }) where (0...lines).contains(line) {
            changed.insert(line)
        }
    }
    return changed
}

final class Painter {
    private struct Glyphs {
        let font: CTFont
        let glyphs: [CGGlyph]
        let positions: [CGPoint]
    }

    private struct Run {
        let x: CGFloat
        let width: CGFloat
        let fg: UInt32?
        let bg: UInt32?
        let attrs: UInt8
        let glyphs: [Glyphs]
    }

    let cellWidth: CGFloat
    let cellHeight: CGFloat
    let textTop: CGFloat
    private let ascent: CGFloat
    private let fonts: [CTFont]
    private let underline: (offset: CGFloat, thickness: CGFloat)
    private var runs: [RowSnapshot: [Run]] = [:]
    private var colors: [UInt32: CGColor] = [:]

    init(regular: CTFont, bold: CTFont, cellWidth: CGFloat, cellHeight: CGFloat) {
        self.cellWidth = cellWidth
        self.cellHeight = cellHeight
        ascent = CTFontGetAscent(regular)
        textTop = (cellHeight - (ascent + CTFontGetDescent(regular))) / 2
        fonts = [regular, bold, slanted(regular), slanted(bold)]
        underline = (-CTFontGetUnderlinePosition(regular), max(1, CTFontGetUnderlineThickness(regular)))
    }

    func color(_ rgb: UInt32) -> CGColor {
        if let known = colors[rgb] { return known }
        let made = CGColor(srgbRed: CGFloat((rgb >> 16) & 0xFF) / 255, green: CGFloat((rgb >> 8) & 0xFF) / 255, blue: CGFloat(rgb & 0xFF) / 255, alpha: 1)
        colors[rgb] = made
        return made
    }

    func paintSelection(_ row: RowSnapshot?, from: Int, to: Int, left: CGFloat, top: CGFloat, fill: CGColor, ink: CGColor?, in context: CGContext) {
        let area = CGRect(x: left + CGFloat(from) * cellWidth, y: top, width: CGFloat(to - from + 1) * cellWidth, height: cellHeight)
        context.setFillColor(fill)
        context.fill(area)
        guard let row, let ink else { return }
        context.saveGState()
        context.clip(to: area)
        paint(row, left: left, top: top, foreground: ink, override: true, in: context)
        context.restoreGState()
    }

    func paint(_ row: RowSnapshot, left: CGFloat, top: CGFloat, foreground: CGColor, override: Bool = false, in context: CGContext) {
        let runs = runs(of: row)
        for run in runs where !override {
            guard let bg = run.bg else { continue }
            context.setFillColor(color(bg))
            context.fill(CGRect(x: left + run.x, y: top, width: run.width, height: cellHeight))
        }
        let baseline = top + textTop + ascent
        for run in runs where !run.glyphs.isEmpty || run.attrs & (Attrs.underline | Attrs.strikethrough) != 0 {
            let ink = override ? foreground : run.fg.map { color($0) } ?? foreground
            context.setFillColor(run.attrs & Attrs.faint != 0 ? ink.copy(alpha: 0.55) ?? ink : ink)
            if !run.glyphs.isEmpty {
                context.saveGState()
                context.translateBy(x: left, y: baseline)
                context.scaleBy(x: 1, y: -1)
                context.textMatrix = .identity
                for glyphs in run.glyphs {
                    CTFontDrawGlyphs(glyphs.font, glyphs.glyphs, glyphs.positions, glyphs.glyphs.count, context)
                }
                context.restoreGState()
            }
            if run.attrs & Attrs.underline != 0 {
                context.fill(CGRect(x: left + run.x, y: baseline + underline.offset, width: run.width, height: underline.thickness))
            }
            if run.attrs & Attrs.strikethrough != 0 {
                context.fill(CGRect(x: left + run.x, y: baseline - ascent * 0.3, width: run.width, height: underline.thickness))
            }
        }
    }

    func paint(_ text: String, bold: Bool, x: CGFloat, top: CGFloat, color ink: CGColor, in context: CGContext) {
        context.textMatrix = CGAffineTransform(scaleX: 1, y: -1)
        context.setFillColor(ink)
        context.textPosition = CGPoint(x: x, y: top + textTop + ascent)
        CTLineDraw(line(text, font: fonts[bold ? 1 : 0]), context)
    }

    private func runs(of row: RowSnapshot) -> [Run] {
        if let known = runs[row] { return known }
        var made: [Run] = []
        var col = 0
        for span in row.spans {
            let width = spanWidth(span)
            let x = CGFloat(col) * cellWidth
            let font = fonts[Int(span.attrs & (Attrs.bold | Attrs.italic))]
            let glyphs = span.text.allSatisfy { $0 == " " } ? [] : onGrid(span, from: col, font: font)
            made.append(Run(x: x, width: CGFloat(width) * cellWidth, fg: span.fg, bg: span.bg, attrs: span.attrs, glyphs: glyphs))
            col += width
        }
        if runs.count > 2048 {
            runs.removeAll(keepingCapacity: true)
        }
        runs[row] = made
        return made
    }

    private func onGrid(_ span: SpanSnapshot, from first: Int, font: CTFont) -> [Glyphs] {
        let step = span.cells == 1 ? 2 : span.cells >= 2 ? 0 : 1
        var columns: [Int] = []
        for (index, scalar) in span.text.unicodeScalars.enumerated() {
            columns += repeatElement(first + index * step, count: scalar.utf16.count)
        }
        let runs = CTLineGetGlyphRuns(line(span.text, font: font)) as? [CTRun] ?? []
        var natural: [Int: CGFloat] = [:]
        return runs.map { run in
            let count = CTRunGetGlyphCount(run)
            var glyphs = [CGGlyph](repeating: 0, count: count)
            var points = [CGPoint](repeating: .zero, count: count)
            var indices = [CFIndex](repeating: 0, count: count)
            CTRunGetGlyphs(run, CFRange(), &glyphs)
            CTRunGetPositions(run, CFRange(), &points)
            CTRunGetStringIndices(run, CFRange(), &indices)
            let positions = zip(points, indices).map { point, index in
                let column = columns[min(index, columns.count - 1)]
                let start = natural[column] ?? point.x
                natural[column] = start
                return CGPoint(x: CGFloat(column) * cellWidth + point.x - start, y: 0)
            }
            let used = (CTRunGetAttributes(run) as NSDictionary)[kCTFontAttributeName].map { $0 as! CTFont } ?? font
            return Glyphs(font: used, glyphs: glyphs, positions: positions)
        }
    }

    private func line(_ text: String, font: CTFont) -> CTLine {
        let attributes: [CFString: Any] = [kCTFontAttributeName: font, kCTForegroundColorFromContextAttributeName: true]
        return CTLineCreateWithAttributedString(CFAttributedStringCreate(nil, text as CFString, attributes as CFDictionary))
    }
}

private func slanted(_ font: CTFont) -> CTFont {
    if let italic = CTFontCreateCopyWithSymbolicTraits(font, 0, nil, .traitItalic, .traitItalic) {
        return italic
    }
    var skew = CGAffineTransform(a: 1, b: 0, c: 0.2, d: 1, tx: 0, ty: 0)
    return CTFontCreateCopyWithAttributes(font, 0, &skew, nil)
}
