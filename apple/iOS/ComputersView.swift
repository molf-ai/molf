import SwiftUI

enum Subtitle: Equatable {
    case unreachable
    case notPaired
    case connecting
    case needsYou(String)
    case manyNeedYou(Int)
    case address(String)
}

/// The line under the host's name, from how the core says it stands
/// (D254): the phone only words it.
func subtitle(of current: HostInfo, among hosts: [HostInfo]) -> Subtitle {
    switch current.status.reason {
    case .away: return .unreachable
    case .notPaired: return .notPaired
    case .connecting: return .connecting
    case .connected: break
    }
    let calling = hosts.filter { $0.id != current.id && $0.waiting > 0 }
    switch calling.count {
    case 0: return .address(address(of: current.addrs) ?? "")
    case 1: return .needsYou(hostTitle(calling[0]))
    default: return .manyNeedYou(calling.count)
    }
}

enum HostLine: Equatable {
    case unreachable
    case needsYou(Int, sessions: Int)
    case address(String, sessions: Int)
}

func hostLine(_ host: HostInfo) -> HostLine {
    if host.status.kind != .connected {
        return .unreachable
    }
    if host.waiting > 0 {
        return .needsYou(Int(host.waiting), sessions: Int(host.sessions))
    }
    return .address(address(of: host.addrs) ?? "", sessions: Int(host.sessions))
}

struct SubtitleView: View {
    let subtitle: Subtitle
    var retry: () -> Void = {}

    var body: some View {
        switch subtitle {
        case .unreachable:
            Button(action: retry) {
                Text(.unreachableRetrying).foregroundStyle(Theme.secondary)
            }
            .buttonStyle(.plain)
        case .notPaired: Text(.notPairedAnymore).foregroundStyle(Theme.error)
        case .connecting:
            HStack(spacing: 6) {
                ProgressView().controlSize(.mini)
                Text(.connecting)
            }
            .foregroundStyle(Theme.secondary)
        case .needsYou(let computer): calling(Text(.hostNeedsYou(computer: computer)))
        case .manyNeedYou(let count): calling(Text(.computersNeedYou(count: count)))
        case .address(let address): Text(verbatim: address).foregroundStyle(Theme.secondary)
        }
    }

    private func calling(_ text: Text) -> some View {
        HStack(spacing: 6) {
            Circle().fill(Theme.needsYou).frame(width: 8, height: 8)
            text
        }
    }
}

struct ComputersSheet: View {
    @Bindable var model: Model
    @State private var path: [String] = []

    var body: some View {
        NavigationStack(path: $path) {
            List {
                Section {
                    ForEach(model.hosts, id: \.id) { host in
                        row(host)
                            .themedRow()
                    }
                }
                Section {
                    Button { model.showPair = true } label: {
                        Label(.pairAComputer, systemImage: "plus")
                            .foregroundStyle(Theme.accent)
                    }
                    .themedRow()
                }
            }
            .themedList()
            .navigationTitle(.computers)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button(role: .close) { model.showComputers = false }
                        .tint(Theme.text)
                }
            }
            .navigationDestination(for: String.self) { id in
                ComputerDetail(model: model, id: id)
            }
        }
        .presentationDetents([.medium, .large])
        .presentationBackground(Theme.background)
        .foregroundStyle(Theme.text, Theme.secondary, Theme.muted)
        .tint(Theme.accent)
        .fullScreenCover(isPresented: $model.showPair) {
            PairView(model: model)
        }
    }

    private func row(_ host: HostInfo) -> some View {
        let line = hostLine(host)
        return HStack(spacing: 8) {
            Button {
                model.select(host.id)
                model.showComputers = false
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "checkmark")
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(Theme.accent)
                        .opacity(host.id == model.host?.id ? 1 : 0)
                        .frame(width: 24)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(verbatim: hostTitle(host))
                            .font(.system(size: 17))
                            .foregroundStyle(line == .unreachable ? Theme.muted : Theme.text)
                        lineText(line)
                            .font(.system(size: 15))
                    }
                    Spacer(minLength: 0)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            Button { path.append(host.id) } label: {
                Image(systemName: "info.circle")
                    .font(.system(size: 22))
                    .foregroundStyle(Theme.accent)
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(Text(.details))
        }
        .frame(minHeight: 50)
    }

    @ViewBuilder
    private func lineText(_ line: HostLine) -> some View {
        switch line {
        case .unreachable: Text(.statusUnreachable).foregroundStyle(Theme.secondary)
        case .needsYou(let count, let sessions):
            HStack(spacing: 6) {
                Circle().fill(Theme.needsYou).frame(width: 8, height: 8)
                Text(.hostNeedsYouLine(count: count, sessions: sessions)).foregroundStyle(Theme.secondary)
            }
        case .address(let address, let sessions): Text(.hostLine(address: address, count: sessions)).foregroundStyle(Theme.secondary)
        }
    }
}

struct ComputerDetail: View {
    let model: Model
    let id: String
    @State private var asking = false

    var body: some View {
        if let host = model.hosts.first(where: { $0.id == id }) {
            List {
                Section {
                    LabeledContent {
                        Text(verbatim: address(of: host.addrs) ?? "")
                    } label: {
                        Text(.address)
                    }
                    LabeledContent {
                        status(host.status)
                    } label: {
                        Text(.status)
                    }
                    LabeledContent {
                        Text(host.sessions, format: .number)
                    } label: {
                        Text(.sessions)
                    }
                }
                .themedRow()
                Section {
                    Button(role: .destructive) { asking = true } label: {
                        Text(.forgetThisComputer).foregroundStyle(Theme.error)
                    }
                    .themedRow()
                } footer: {
                    Text(.forgetFooter)
                        .foregroundStyle(Theme.muted)
                }
            }
            .themedList()
            .navigationTitle(Text(verbatim: hostTitle(host)))
            .navigationBarTitleDisplayMode(.inline)
            .alert(Text(.forgetTitle(computer: hostTitle(host))), isPresented: $asking) {
                Button(role: .cancel) {}
                Button(.forget, role: .destructive) { model.forget(id) }
            } message: {
                Text(.forgetMessage)
            }
        }
    }

    @ViewBuilder
    private func status(_ status: HostStatus) -> some View {
        switch status.reason {
        case .connected: Text(.statusConnected)
        case .connecting: Text(.connecting)
        case .away: Text(.statusUnreachable)
        case .notPaired: Text(.notPairedAnymore)
        }
    }
}
