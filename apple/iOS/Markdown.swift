import SwiftUI

/// A block of an agent's answer. SwiftUI's `Text` draws the inline part of
/// Markdown — emphasis, code, links — from an `AttributedString`, but not
/// blocks: parsed in full, a list or a heading runs into the paragraph
/// before it. So the blocks are split here, line by line, and each is drawn
/// as its own view with its inline Markdown left to `AttributedString`.
enum MarkdownBlock: Equatable {
    case paragraph(String)
    case heading(level: Int, text: String)
    case code(String)
    case item(marker: String, text: String, depth: Int)
    case quote(String)
    case rule
    /// A table, kept as its lines: monospaced, they line up as written.
    case table([String])
}

func markdownBlocks(_ text: String) -> [MarkdownBlock] {
    var blocks: [MarkdownBlock] = []
    var paragraph: [String] = []
    var table: [String] = []
    var code: [String]?
    var fence = ""

    func flushParagraph() {
        if !paragraph.isEmpty {
            blocks.append(.paragraph(paragraph.joined(separator: "\n")))
            paragraph = []
        }
    }
    func flushTable() {
        if !table.isEmpty {
            blocks.append(.table(table))
            table = []
        }
    }

    for line in text.components(separatedBy: "\n") {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        if let open = code {
            if trimmed.hasPrefix(fence), trimmed.allSatisfy({ $0 == fence.first }) {
                blocks.append(.code(open.joined(separator: "\n")))
                code = nil
            } else {
                code = open + [line]
            }
            continue
        }
        if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
            flushParagraph()
            flushTable()
            fence = String(trimmed.prefix { $0 == trimmed.first })
            code = []
            continue
        }
        if trimmed.hasPrefix("|") {
            flushParagraph()
            table.append(trimmed)
            continue
        }
        flushTable()
        if trimmed.isEmpty {
            flushParagraph()
        } else if let heading = heading(trimmed) {
            flushParagraph()
            blocks.append(heading)
        } else if ["---", "***", "___"].contains(trimmed) {
            flushParagraph()
            blocks.append(.rule)
        } else if let item = listItem(line) {
            flushParagraph()
            blocks.append(item)
        } else if trimmed.hasPrefix(">") {
            flushParagraph()
            blocks.append(.quote(String(trimmed.dropFirst()).trimmingCharacters(in: .whitespaces)))
        } else {
            paragraph.append(trimmed)
        }
    }
    if let open = code {
        blocks.append(.code(open.joined(separator: "\n")))
    }
    flushTable()
    flushParagraph()
    return blocks
}

private func heading(_ line: String) -> MarkdownBlock? {
    let hashes = line.prefix { $0 == "#" }.count
    guard (1...6).contains(hashes), line.dropFirst(hashes).first == " " else { return nil }
    return .heading(level: hashes, text: line.dropFirst(hashes + 1).trimmingCharacters(in: .whitespaces))
}

private func listItem(_ line: String) -> MarkdownBlock? {
    let indent = line.prefix { $0 == " " || $0 == "\t" }.count
    let rest = line.dropFirst(indent)
    let depth = indent / 2
    for bullet in ["- ", "* ", "+ "] where rest.hasPrefix(bullet) {
        var text = String(rest.dropFirst(2))
        // A task list's box, as GitHub draws it.
        if text.hasPrefix("[ ] ") {
            return .item(marker: "☐", text: String(text.dropFirst(4)), depth: depth)
        }
        if text.hasPrefix("[x] ") || text.hasPrefix("[X] ") {
            text = String(text.dropFirst(4))
            return .item(marker: "☑", text: text, depth: depth)
        }
        return .item(marker: "•", text: text, depth: depth)
    }
    let digits = rest.prefix { $0.isNumber }
    if !digits.isEmpty, digits.count < 4 {
        let after = rest.dropFirst(digits.count)
        if after.hasPrefix(". ") || after.hasPrefix(") ") {
            return .item(marker: "\(digits).", text: String(after.dropFirst(2)), depth: depth)
        }
    }
    return nil
}

/// Inline Markdown — emphasis, `code`, links — with the line breaks kept:
/// an agent's answer breaks lines on purpose.
func inlineMarkdown(_ text: String) -> AttributedString {
    let options = AttributedString.MarkdownParsingOptions(
        allowsExtendedAttributes: false,
        interpretedSyntax: .inlineOnlyPreservingWhitespace,
        failurePolicy: .returnPartiallyParsedIfPossible
    )
    var parsed = (try? AttributedString(markdown: text, options: options)) ?? AttributedString(text)
    // `code` on the raised surface, as a code span reads in the window.
    for run in parsed.runs where run.inlinePresentationIntent?.contains(.code) == true {
        parsed[run.range].backgroundColor = Theme.raised
        parsed[run.range].foregroundColor = Theme.secondary
    }
    return parsed
}

struct MarkdownText: View {
    let text: String

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(markdownBlocks(text).enumerated()), id: \.offset) { _, block in
                view(block)
            }
        }
        .font(.system(size: 16))
        .foregroundStyle(Theme.text)
        .textSelection(.enabled)
    }

    @ViewBuilder
    private func view(_ block: MarkdownBlock) -> some View {
        switch block {
        case .paragraph(let text):
            Text(inlineMarkdown(text))
                .fixedSize(horizontal: false, vertical: true)
        case .heading(let level, let text):
            Text(inlineMarkdown(text))
                .font(.system(size: level == 1 ? 22 : level == 2 ? 19 : 17, weight: .bold))
                .padding(.top, 4)
        case .code(let code):
            CodeBlock(text: code, size: 13)
        case .item(let marker, let text, let depth):
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(verbatim: marker)
                    .foregroundStyle(Theme.muted)
                    .monospacedDigit()
                Text(inlineMarkdown(text))
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.leading, CGFloat(depth) * 16)
        case .quote(let text):
            HStack(spacing: 10) {
                RoundedRectangle(cornerRadius: 1.5)
                    .fill(Theme.muted)
                    .frame(width: 3)
                Text(inlineMarkdown(text))
                    .foregroundStyle(Theme.secondary)
            }
            .fixedSize(horizontal: false, vertical: true)
        case .rule:
            Rectangle()
                .fill(Theme.edge)
                .frame(height: 1)
        case .table(let lines):
            CodeBlock(text: lines.joined(separator: "\n"), size: 12)
        }
    }
}

/// Code as the window's terminal shows it: monospaced on the darkest
/// surface (#16161e), scrolled sideways rather than wrapped.
struct CodeBlock: View {
    let text: String
    let size: CGFloat

    var body: some View {
        ScrollView(.horizontal) {
            Text(verbatim: text)
                .font(.system(size: size, design: .monospaced))
                .foregroundStyle(Theme.text)
                .padding(12)
        }
        .background(Theme.sunken, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(Theme.edge, lineWidth: 0.5)
        }
    }
}
