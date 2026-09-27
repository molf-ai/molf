import SwiftUI

enum Subtitle: Equatable {
    case unreachable
    case connecting
    case waiting(String)
    case waitingMany(Int)
    case address(String)
}

func subtitle(of current: HostInfo, among hosts: [HostInfo]) -> Subtitle {
    switch current.state {
    case .offline: return .unreachable
    case .connecting: return .connecting
    case .connected: break
    }
    let waiting = hosts.filter { $0.id != current.id && $0.waiting > 0 }
    switch waiting.count {
    case 0: return .address(address(of: current.addrs) ?? "")
    case 1: return .waiting(hostTitle(waiting[0]))
    default: return .waitingMany(waiting.count)
    }
}

enum HostLine: Equatable {
    case unreachable
    case waiting(Int)
    case address(String, Int)
}

func hostLine(_ host: HostInfo) -> HostLine {
    if host.state == .offline {
        return .unreachable
    }
    if host.waiting > 0 {
        return .waiting(Int(host.sessions))
    }
    return .address(address(of: host.addrs) ?? "", Int(host.sessions))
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
        case .waiting(let computer): Text(.hostWaiting(computer: computer)).foregroundStyle(Palette.waiting)
        case .waitingMany(let count): Text(.computersWaiting(count: count)).foregroundStyle(Palette.waiting)
        case .address(let address): Text(verbatim: address).foregroundStyle(Palette.secondary)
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
                .listRowBackground(Palette.raised)
                Section {
                    Button { model.showPair = true } label: {
                        Label(.pairAComputer, systemImage: "plus")
                            .foregroundStyle(Palette.link)
                    }
                }
                .listRowBackground(Palette.raised)
            }
            .scrollContentBackground(.hidden)
            .navigationTitle(.computers)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button(role: .close) { model.showComputers = false }
                        .tint(.white)
                }
            }
            .navigationDestination(for: String.self) { id in
                ComputerDetail(model: model, id: id)
            }
        }
        .presentationDetents([.medium, .large])
        .presentationBackground(Palette.card)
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
                            .foregroundStyle(line == .unreachable ? Palette.secondary : .white)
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
        case .waiting(let count): Text(.hostWaitingLine(count: count)).foregroundStyle(Palette.waiting)
        case .address(let address, let count): Text(.hostLine(address: address, count: count)).foregroundStyle(Palette.secondary)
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
                .listRowBackground(Palette.raised)
                Section {
                    Button(role: .destructive) { asking = true } label: {
                        Text(.forgetThisComputer).foregroundStyle(Palette.danger)
                    }
                } footer: {
                    Text(.forgetFooter)
                }
                .listRowBackground(Palette.raised)
            }
            .scrollContentBackground(.hidden)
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
