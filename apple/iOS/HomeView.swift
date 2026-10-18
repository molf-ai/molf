import SwiftUI

struct HomeView: View {
    @Bindable var model: Model

    var body: some View {
        List {
            headerRow
            ForEach(model.shownGroups, id: \.project) { group in
                section(group)
            }
        }
        .overlay {
            if model.shownGroups.isEmpty, let host = model.host {
                ContentUnavailableView {
                    Text(.noSessions)
                } description: {
                    Text(host.status.kind == .connected ? .noSessionsHere : .unreachableEmpty(computer: hostTitle(host)))
                }
            }
        }
        .listStyle(.insetGrouped)
        .listSectionSpacing(0)
        .contentMargins(.top, 0, for: .scrollContent)
        .navigationBarTitleDisplayMode(.inline)
        .refreshable {
            if let host = model.host, host.status.kind != .connected {
                model.retry(host.id)
            }
        }
        .toolbar {
            ToolbarItem(placement: .topBarLeading) {
                Button(.settings, systemImage: "gearshape") { model.showSettings = true }
                    .tint(.primary)
                    .accessibilityIdentifier("settings")
            }
            ToolbarItem(placement: .topBarTrailing) {
                Button(.newSession, systemImage: "plus") { model.newSession() }
                    .tint(.primary)
                    .disabled(model.host?.status.kind != .connected)
            }
        }
        .navigationDestination(isPresented: $model.showSettings) {
            SettingsView(model: model)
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
                            .background(Palette.chip, in: Circle())
                    }
                    .frame(height: 44, alignment: .leading)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("switch-computer")
                .accessibilityHint(Text(.switchComputer))
                SubtitleView(subtitle: subtitle(of: host, among: model.hosts)) {
                    model.retry(host.id)
                }
                .font(.system(size: 15))
                .frame(height: 20)
            }
        }
    }

    /// A folder of the list (S12): the repository's name, or the rows in
    /// none; a new shell opens in the repository from its header.
    @ViewBuilder
    private func section(_ group: SessionGroup) -> some View {
        if let host = model.host {
            let connected = host.status.kind == .connected
            Section {
                ForEach(group.rows, id: \.id) { row in
                    let ref = SessionRef(host: host.id, session: row.id)
                    NavigationLink(value: ref) {
                        SessionRowView(row: row)
                            .opacity(connected ? 1 : 0.4)
                    }
                    .contextMenu { SessionActions(model: model, ref: ref) }
                    .tint(.primary)
                }
            } header: {
                GroupHeader(group: group, connected: connected) { folder in
                    model.newSession(in: folder)
                }
            }
        }
    }
}

struct GroupHeader: View {
    let group: SessionGroup
    let connected: Bool
    let spawn: (String) -> Void

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: group.project == nil ? "tray" : "folder")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(group.project == nil ? Palette.secondary : projectColor(group.project ?? ""))
            if let project = group.project {
                Text(verbatim: project)
            } else {
                Text(.otherSessions)
            }
            Text(group.rows.count, format: .number)
                .foregroundStyle(Palette.secondary)
                .font(.system(size: 15))
            Spacer(minLength: 8)
            if let root = group.root, connected {
                Button { spawn(root) } label: {
                    Image(systemName: "plus")
                        .font(.system(size: 15, weight: .semibold))
                }
                .buttonStyle(.borderless)
                .tint(.primary)
                .accessibilityLabel(Text(.newSessionHere))
            }
        }
        .font(.system(size: 20, weight: .bold))
        .foregroundStyle(Color.primary)
        .textCase(nil)
    }
}

/// One of ten colours by the name's hash, as the window gives a repository
/// it files sessions under (S12): the same repository looks the same.
func projectColor(_ name: String) -> Color {
    let palette: [UInt32] = [0x7AA2F7, 0x9ECE6A, 0xE0AF68, 0xBB9AF7, 0x7DCFFF, 0xF7768E, 0x73DACA, 0xFF9E64, 0x2AC3DE, 0xC0CAF5]
    var hash: UInt64 = 0xcbf2_9ce4_8422_2325
    for byte in name.utf8 {
        hash = (hash ^ UInt64(byte)) &* 0x100_0000_01b3
    }
    return Color(rgb: palette[Int(hash % UInt64(palette.count))])
}

struct SessionRowView: View {
    let row: SessionRow

    var body: some View {
        HStack(spacing: 12) {
            AgentBadge(signal: signal(row.agent), size: 16)
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 6) {
                    if row.pinned {
                        Image(systemName: "pin.fill")
                            .font(.system(size: 11))
                            .foregroundStyle(Palette.secondary)
                    }
                    Text(verbatim: row.name)
                        .font(.system(size: 17))
                        .tracking(-0.4)
                }
                // A worktree's row says its branch; the folder beside it
                // would only repeat what the group and the branch say.
                let status = status(of: row)
                let branch = row.worktree.flatMap { row.branch ?? $0 }
                HStack(spacing: 6) {
                    if let branch {
                        HStack(spacing: 3) {
                            Image(systemName: "arrow.triangle.branch")
                            Text(verbatim: branch)
                        }
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(Palette.secondary)
                        .layoutPriority(1)
                    }
                    if case .folder = status, branch != nil {
                        EmptyView()
                    } else {
                        StatusText(status: status)
                            .font(.system(size: 15))
                            .foregroundStyle(Palette.secondary)
                            .tracking(-0.2)
                    }
                }
            }
            .lineLimit(1)
            .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] }
            Spacer(minLength: 0)
            if row.agent?.name == "claude" {
                Image(systemName: "bubble.left.and.text.bubble.right")
                    .font(.system(size: 13))
                    .foregroundStyle(Palette.secondary)
                    .accessibilityHidden(true)
            }
        }
        .frame(minHeight: 44)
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
