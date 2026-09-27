import SwiftUI

struct HomeView: View {
    @Bindable var model: Model

    var body: some View {
        Group {
            if model.reordering {
                List {
                    headerRow
                    reorderSection
                }
                .environment(\.editMode, .constant(.active))
            } else {
                List {
                    headerRow
                    section(.pinned, model.rows.filter(\.pinned))
                    section(.sessions, model.rows.filter { !$0.pinned })
                }
            }
        }
        .overlay {
            if model.rows.isEmpty, let host = model.host {
                ContentUnavailableView {
                    Text(.noSessions)
                } description: {
                    Text(host.state == .offline ? .unreachableEmpty(computer: hostTitle(host)) : .noSessionsHere)
                }
            }
        }
        .listStyle(.insetGrouped)
        .listSectionSpacing(0)
        .contentMargins(.top, 0, for: .scrollContent)
        .scrollContentBackground(.hidden)
        .background(Palette.ground)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                if model.reordering {
                    Button(role: .confirm) { model.reordering = false }
                        .accessibilityIdentifier("reorder-done")
                } else {
                    Button(.newSession, systemImage: "plus") { model.newSession() }
                        .tint(.white)
                }
            }
        }
        .sheet(isPresented: $model.showComputers) {
            ComputersSheet(model: model)
        }
    }

    private var headerRow: some View {
        header
            .listRowBackground(Color.clear)
            .listRowInsets(EdgeInsets(top: 0, leading: 4, bottom: 6, trailing: 4))
            .listRowSeparator(.hidden)
    }

    @ViewBuilder
    private var header: some View {
        if let host = model.host {
            VStack(alignment: .leading, spacing: 0) {
                Button { model.showComputers = true } label: {
                    HStack(spacing: 8) {
                        Text(verbatim: hostTitle(host))
                            .font(.system(size: 34, weight: .bold))
                            .tracking(0.37)
                            .lineLimit(1)
                        Image(systemName: "chevron.down")
                            .font(.system(size: 13, weight: .bold))
                            .foregroundStyle(Palette.secondary)
                            .frame(width: 26, height: 26)
                            .background(Palette.raised, in: Circle())
                    }
                    .frame(height: 44, alignment: .leading)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("switch-computer")
                .accessibilityHint(Text(.switchComputer))
                SubtitleView(subtitle: subtitle(of: host, among: model.hosts))
                    .font(.system(size: 15))
                    .frame(height: 20)
            }
        }
    }

    @ViewBuilder
    private func section(_ title: LocalizedStringResource, _ rows: [SessionRow]) -> some View {
        if !rows.isEmpty, let host = model.host {
            Section {
                ForEach(rows, id: \.id) { row in
                    let ref = SessionRef(host: host.id, session: row.id)
                    NavigationLink(value: ref) {
                        SessionRowView(row: row)
                            .opacity(host.state == .connected ? 1 : 0.4)
                    }
                    .listRowBackground(Palette.card)
                    .contextMenu { SessionActions(model: model, ref: ref) }
                    .tint(.white)
                    .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                        Button { model.askStop(ref) } label: { Label(.stop, systemImage: "stop.circle") }
                            .tint(Palette.destructive)
                        Button { model.setPinned(ref, !row.pinned) } label: {
                            Label(row.pinned ? .unpin : .pin, systemImage: row.pinned ? "pin.slash" : "pin")
                        }
                        .tint(Palette.pin)
                    }
                }
            } header: {
                SectionTitle(title: title)
            }
        }
    }

    private var reorderSection: some View {
        let items = reorderItems(model.rows)
        let rows = Dictionary(uniqueKeysWithValues: model.rows.map { ($0.id, $0) })
        return Section {
            ForEach(items, id: \.self) { item in
                switch item {
                case .row(let id):
                    if let row = rows[id] {
                        SessionRowView(row: row)
                            .listRowBackground(Palette.card)
                    }
                case .pinnedTitle:
                    SectionTitle(title: .pinned)
                        .listRowBackground(Palette.ground)
                case .divider:
                    SectionTitle(title: .sessions)
                        .listRowBackground(Palette.ground)
                }
            }
            .onMove { model.move(items, from: $0, to: $1) }
        }
    }
}

struct SectionTitle: View {
    let title: LocalizedStringResource

    var body: some View {
        Text(title)
            .font(.system(size: 20, weight: .bold))
            .foregroundStyle(.white)
            .textCase(nil)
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
