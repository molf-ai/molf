import SwiftUI

struct HomeView: View {
    let model: Model

    var body: some View {
        List {
            header
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets(top: 0, leading: 4, bottom: 6, trailing: 4))
                .listRowSeparator(.hidden)
            section(.pinned, model.rows.filter(\.pinned))
            section(.sessions, model.rows.filter { !$0.pinned })
        }
        .listStyle(.insetGrouped)
        .listSectionSpacing(0)
        .contentMargins(.top, 0, for: .scrollContent)
        .scrollContentBackground(.hidden)
        .background(Palette.ground)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button(.newSession, systemImage: "plus") { model.newSession() }
                    .tint(.white)
            }
        }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(verbatim: model.host.map(hostTitle) ?? "")
                .font(.system(size: 34, weight: .bold))
                .tracking(0.37)
                .frame(height: 44, alignment: .leading)
            Text(verbatim: model.host.flatMap { address(of: $0.addrs) } ?? "")
                .font(.system(size: 15))
                .foregroundStyle(Palette.secondary)
                .frame(height: 20)
        }
    }

    @ViewBuilder
    private func section(_ title: LocalizedStringResource, _ rows: [SessionRow]) -> some View {
        if !rows.isEmpty, let host = model.host {
            Section {
                ForEach(rows, id: \.id) { row in
                    NavigationLink(value: SessionRef(host: host.id, session: row.id)) {
                        SessionRowView(row: row)
                    }
                    .listRowBackground(Palette.card)
                }
            } header: {
                Text(title)
                    .font(.system(size: 20, weight: .bold))
                    .foregroundStyle(.white)
                    .textCase(nil)
            }
        }
    }
}

struct SessionRowView: View {
    let row: SessionRow

    var body: some View {
        HStack(spacing: 12) {
            AgentDotView(agent: row.agent)
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: row.name)
                    .font(.system(size: 17))
                    .tracking(-0.4)
                Text(verbatim: row.cwd)
                    .font(.system(size: 15))
                    .foregroundStyle(Palette.secondary)
                    .tracking(-0.2)
            }
            .lineLimit(1)
            .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] }
        }
        .frame(minHeight: 44)
    }
}

struct AgentDotView: View {
    let agent: AgentRow?

    var body: some View {
        ZStack {
            switch agent.flatMap(Dot.init) {
            case .waiting: Circle().strokeBorder(Palette.waiting, lineWidth: 2)
            case .working: Circle().fill(Palette.working)
            case .done: Circle().fill(Palette.done)
            case .none: Color.clear
            }
        }
        .frame(width: 10, height: 10)
    }
}

enum Dot {
    case waiting
    case working
    case done

    init?(_ agent: AgentRow) {
        switch agent.state {
        case .waiting: self = .waiting
        case .working: self = .working
        case .done where !agent.seen: self = .done
        default: return nil
        }
    }
}

func hostTitle(_ host: HostInfo) -> String {
    host.name.isEmpty ? String(host.id.prefix(8)) : host.name
}

func address(of addrs: [String]) -> String? {
    guard let first = addrs.first else { return nil }
    if first.hasPrefix("["), let end = first.firstIndex(of: "]") {
        return String(first[first.index(after: first.startIndex)..<end])
    }
    guard let colon = first.lastIndex(of: ":") else { return first }
    return String(first[..<colon])
}
