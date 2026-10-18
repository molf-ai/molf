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
                        .foregroundStyle(Theme.text)
                } description: {
                    Text(host.status.kind == .connected ? .noSessionsHere : .unreachableEmpty(computer: hostTitle(host)))
                        .foregroundStyle(Theme.secondary)
                }
            }
        }
        .listStyle(.insetGrouped)
        .listSectionSpacing(12)
        .contentMargins(.top, 0, for: .scrollContent)
        .themedList()
        .navigationBarTitleDisplayMode(.inline)
        .refreshable {
            if let host = model.host, host.status.kind != .connected {
                model.retry(host.id)
            }
        }
        .toolbar {
            ToolbarItem(placement: .topBarLeading) {
                Button(.settings, systemImage: "gearshape") { model.showSettings = true }
                    .tint(Theme.text)
                    .accessibilityIdentifier("settings")
            }
            ToolbarItem(placement: .topBarTrailing) {
                Button(.newSession, systemImage: "plus") { model.newSession() }
                    .tint(Theme.text)
                    .disabled(model.host?.status.kind != .connected)
            }
        }
        .navigationDestination(isPresented: $model.showSettings) {
            SettingsView(model: model)
        }
        .sheet(isPresented: $model.showComputers) {
            ComputersSheet(model: model)
        }
        .sheet(isPresented: $model.showAccounts) {
            AccountsSheet(model: model)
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
            VStack(alignment: .leading, spacing: 2) {
                Button { model.showComputers = true } label: {
                    HStack(spacing: 8) {
                        Text(verbatim: hostTitle(host))
                            .font(.system(size: 34, weight: .bold))
                            .tracking(0.37)
                            .foregroundStyle(Theme.text)
                            .lineLimit(1)
                        Image(systemName: "chevron.down")
                            .font(.system(size: 13, weight: .bold))
                            .foregroundStyle(Theme.secondary)
                            .frame(width: 26, height: 26)
                            .background(Theme.raised, in: Circle())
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
                if let accounts = model.shownAccounts {
                    AccountHeader(model: model, accounts: accounts, host: host)
                        .padding(.top, 12)
                }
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
                            // Away: the rows stay, faded, as the window
                            // keeps them (D211).
                            .opacity(connected ? 1 : 0.45)
                    }
                    .contextMenu { SessionActions(model: model, ref: ref) }
                    .themedRow()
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
            // The window marks a repository with Lucide's folder-git in the
            // repository's colour, and "Other" with a plain folder, muted.
            Image(systemName: "folder")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(group.project.map(projectColor) ?? Theme.muted)
            if let project = group.project {
                Text(verbatim: project)
            } else {
                Text(.otherSessions)
            }
            Text(group.rows.count, format: .number)
                .font(.system(size: 13, weight: .regular))
                .foregroundStyle(Theme.muted)
            Spacer(minLength: 8)
            if let root = group.root, connected {
                Button { spawn(root) } label: {
                    Image(systemName: "plus")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(Theme.secondary)
                        .frame(width: 32, height: 28)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(Text(.newSessionHere))
            }
        }
        .font(.system(size: 15, weight: .semibold))
        .foregroundStyle(Theme.text)
        .textCase(nil)
    }
}

struct SessionRowView: View {
    let row: SessionRow

    var body: some View {
        let look = AgentLook(row)
        // A worktree's row says its branch; the folder beside it would
        // only repeat what the group and the branch say.
        let branch = row.worktree.flatMap { row.branch ?? $0 }
        HStack(spacing: 12) {
            AgentGlyph(look: look, size: 16)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    if row.pinned {
                        Image(systemName: "pin.fill")
                            .font(.system(size: 11))
                            .foregroundStyle(Theme.muted)
                    }
                    Text(verbatim: row.name)
                        .font(.system(size: 17))
                        .foregroundStyle(Theme.text)
                        .tracking(-0.4)
                }
                // The window's second line (D289): "Needs you" in its
                // colour while an agent waits, else where the session is.
                HStack(spacing: 6) {
                    if look == .needsYou {
                        Text(.agentNeedsYou)
                            .foregroundStyle(Theme.needsYou)
                    }
                    if let branch {
                        HStack(spacing: 3) {
                            Image(systemName: "arrow.triangle.branch")
                            Text(verbatim: branch)
                        }
                        .foregroundStyle(Theme.muted)
                        .layoutPriority(1)
                    } else if look != .needsYou {
                        Text(verbatim: folderTail(row.cwd))
                            .foregroundStyle(Theme.muted)
                    }
                }
                .font(.system(size: 14))
            }
            .lineLimit(1)
            .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] }
            Spacer(minLength: 0)
        }
        .frame(minHeight: 46)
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
