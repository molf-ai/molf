import SwiftUI

enum Subtitle: Equatable {
    case unreachable
    case connecting
    case needsYou(String)
    case manyNeedYou(Int)
    case address(String)
}

func subtitle(of current: HostInfo, among hosts: [HostInfo]) -> Subtitle {
    switch current.state {
    case .offline: return .unreachable
    case .connecting: return .connecting
    case .connected: break
    }
    let calling = hosts.filter { $0.id != current.id && $0.needsYou > 0 }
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
    if host.state == .offline {
        return .unreachable
    }
    if host.needsYou > 0 {
        return .needsYou(Int(host.needsYou), sessions: Int(host.sessions))
    }
    return .address(address(of: host.addrs) ?? "", sessions: Int(host.sessions))
}

struct SubtitleView: View {
    let subtitle: Subtitle

    var body: some View {
        switch subtitle {
        case .unreachable: Text(.unreachableRetrying).foregroundStyle(Palette.secondary)
        case .connecting:
            HStack(spacing: 6) {
                ProgressView().controlSize(.mini)
                Text(.connecting)
            }
            .foregroundStyle(Palette.secondary)
        case .needsYou(let computer): calling(Text(.hostNeedsYou(computer: computer)))
        case .manyNeedYou(let count): calling(Text(.computersNeedYou(count: count)))
        case .address(let address): Text(verbatim: address).foregroundStyle(Palette.secondary)
        }
    }

    private func calling(_ text: Text) -> some View {
        HStack(spacing: 6) {
            Circle().fill(Palette.dot).frame(width: 8, height: 8)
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
                    }
                }
                Section {
                    Button { model.showPair = true } label: {
                        Label(.pairAComputer, systemImage: "plus")
                            .foregroundStyle(Palette.link)
                    }
                }
            }
            .navigationTitle(.computers)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button(role: .close) { model.showComputers = false }
                        .tint(.primary)
                }
            }
            .navigationDestination(for: String.self) { id in
                ComputerDetail(model: model, id: id)
            }
        }
        .presentationDetents([.medium, .large])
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
                        .foregroundStyle(Palette.link)
                        .opacity(host.id == model.host?.id ? 1 : 0)
                        .frame(width: 24)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(verbatim: hostTitle(host))
                            .font(.system(size: 17))
                            .foregroundStyle(line == .unreachable ? Palette.secondary : .primary)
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
                    .foregroundStyle(Palette.link)
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(Text(.details))
        }
        .frame(minHeight: 50)
    }

    @ViewBuilder
    private func lineText(_ line: HostLine) -> some View {
        switch line {
        case .unreachable: Text(.statusUnreachable).foregroundStyle(Palette.secondary)
        case .needsYou(let count, let sessions):
            HStack(spacing: 6) {
                Circle().fill(Palette.dot).frame(width: 8, height: 8)
                Text(.hostNeedsYouLine(count: count, sessions: sessions)).foregroundStyle(Palette.secondary)
            }
        case .address(let address, let sessions): Text(.hostLine(address: address, count: sessions)).foregroundStyle(Palette.secondary)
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
                        status(host.state)
                    } label: {
                        Text(.status)
                    }
                    LabeledContent {
                        Text(host.sessions, format: .number)
                    } label: {
                        Text(.sessions)
                    }
                }
                Section {
                    Button(role: .destructive) { asking = true } label: {
                        Text(.forgetThisComputer).foregroundStyle(Palette.danger)
                    }
                } footer: {
                    Text(.forgetFooter)
                }
            }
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
    private func status(_ state: HostState) -> some View {
        switch state {
        case .connected: Text(.statusConnected)
        case .connecting: Text(.connecting)
        case .offline: Text(.statusUnreachable)
        }
    }
}
