import AppKit
import SwiftUI

enum Palette {
    static let dot = Color(nsColor: NSColor(name: nil) { appearance in
        NSColor(rgb: appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? 0x409CFF : 0x007AFF)
    })
}

func fuzzyScore(_ query: String, _ text: String) -> Int? {
    let hay = Array(text.lowercased())
    var total = 0
    for word in query.lowercased().split(whereSeparator: \.isWhitespace) {
        var offset = 0
        var last: Int?
        for needle in word {
            guard let found = hay[offset...].firstIndex(of: needle) else { return nil }
            total += last.map { found - $0 - 1 } ?? found
            last = found
            offset = found + 1
        }
    }
    return total
}

enum PaletteMode {
    case sessions
    case commands
}

struct Command: Identifiable {
    let title: LocalizedStringResource
    let keys: String
    let run: @MainActor () -> Void
    var id: String { title.key }
}

enum Pick: Identifiable {
    case session(SessionRow)
    case command(Command)

    var id: String {
        switch self {
        case .session(let row): "s\(row.id)"
        case .command(let command): "c\(command.id)"
        }
    }
}

struct PaletteView: View {
    @Bindable var model: Model
    let mode: PaletteMode
    let commands: [Command]
    @State private var query = ""
    @State private var chosen = 0
    @FocusState private var focused: Bool

    private var picks: [Pick] {
        let sessions = model.sessions.compactMap { row in fuzzyScore(query, row.name).map { ($0, Pick.session(row)) } }
        let found = commands.compactMap { command in
            fuzzyScore(query, String(localized: command.title)).map { ($0, Pick.command(command)) }
        }
        let ranked = { (list: [(Int, Pick)]) in list.enumerated().sorted { ($0.element.0, $0.offset) < ($1.element.0, $1.offset) }.map(\.element.1) }
        return mode == .sessions ? ranked(sessions) + ranked(found) : ranked(found) + ranked(sessions)
    }

    var body: some View {
        let picks = picks
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                TextField(.paletteField, text: $query)
                    .textFieldStyle(.plain)
                    .font(.title3)
                    .focused($focused)
                    .onSubmit { choose(picks) }
                    .onChange(of: query) { chosen = 0 }
                    .onKeyPress(.downArrow) {
                        chosen = min(chosen + 1, max(picks.count - 1, 0))
                        return .handled
                    }
                    .onKeyPress(.upArrow) {
                        chosen = max(chosen - 1, 0)
                        return .handled
                    }
                    .onKeyPress(.escape) {
                        model.palette = nil
                        return .handled
                    }
            }
            .padding(14)
            if !picks.isEmpty {
                Divider()
                ScrollViewReader { scroller in
                    ScrollView {
                        VStack(spacing: 2) {
                            ForEach(Array(picks.enumerated()), id: \.element.id) { index, pick in
                                row(pick, on: index == chosen)
                                    .id(index)
                                    .onTapGesture { chosen = index; choose(picks) }
                            }
                        }
                        .padding(6)
                    }
                    .frame(maxHeight: 340)
                    .onChange(of: chosen) { scroller.scrollTo(chosen) }
                }
            }
        }
        .frame(width: 560)
        .glassEffect(in: .rect(cornerRadius: 18))
        .shadow(radius: 24, y: 8)
        .onAppear { focused = true }
    }

    @ViewBuilder
    private func row(_ pick: Pick, on: Bool) -> some View {
        HStack(spacing: 10) {
            switch pick {
            case .session(let row):
                Image(systemName: "terminal").frame(width: 18)
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: row.name)
                    line(status(of: row)).font(.caption).foregroundStyle(on ? .white.opacity(0.8) : .secondary)
                }
                Spacer()
                if needsYou(row.agent) { NeedsYouDot(shown: true).scaleEffect(0.8) }
            case .command(let command):
                Image(systemName: "command").frame(width: 18)
                Text(command.title)
                Spacer()
                Text(verbatim: command.keys).foregroundStyle(on ? .white.opacity(0.8) : .secondary)
            }
        }
        .lineLimit(1)
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .foregroundStyle(on ? .white : .primary)
        .background(on ? Color.accentColor : .clear, in: .rect(cornerRadius: 8))
        .contentShape(Rectangle())
    }

    private func choose(_ picks: [Pick]) {
        guard picks.indices.contains(chosen) else { return }
        model.palette = nil
        switch picks[chosen] {
        case .session(let row): model.openRequest(row.id)
        case .command(let command): command.run()
        }
    }
}
