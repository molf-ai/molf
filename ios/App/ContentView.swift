import SwiftUI

struct ContentView: View {
    @EnvironmentObject private var model: MolfModel

    var body: some View {
        NavigationStack {
            List(model.hosts, id: \.id) { host in
                NavigationLink {
                    SessionsView(host: host)
                } label: {
                    HStack {
                        Text(title(of: host))
                        Spacer()
                        Text("\(host.sessions)")
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    }
                }
            }
            .navigationTitle("molf")
            .navigationDestination(isPresented: Binding(
                get: { model.autoOpen != nil },
                set: { if !$0 { model.autoOpen = nil } }
            )) {
                if let session = model.autoOpen, let host = model.hosts.first {
                    SessionView(host: host.id, session: session)
                }
            }
            .overlay(alignment: .bottom) {
                if !model.status.isEmpty {
                    Text(model.status)
                        .font(.caption)
                        .padding(8)
                        .background(.thinMaterial, in: Capsule())
                        .padding(.bottom, 24)
                }
            }
        }
    }

    private func title(of host: HostInfo) -> String {
        if !host.name.isEmpty {
            return host.name
        }
        return String(host.id.prefix(8))
    }
}

struct SessionsView: View {
    let host: HostInfo

    @EnvironmentObject private var model: MolfModel

    var body: some View {
        List {
            ForEach(model.sessionsByHost[host.id] ?? [], id: \.id) { row in
                NavigationLink {
                    SessionView(host: host.id, session: row.id)
                } label: {
                    HStack {
                        Text(title(of: row))
                        Spacer()
                        if let agent = row.agent {
                            Text(agent.name)
                                .font(.caption)
                                .foregroundStyle(agent.state == .waiting ? Color.orange : Color.secondary)
                        }
                        if !row.running {
                            Text("stopped")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                    }
                }
            }
        }
        .navigationTitle(hostTitle)
        .toolbar {
            Button("New session") {
                model.spawn(on: host.id, cols: 50, rows: 30)
            }
        }
    }

    private var hostTitle: String {
        if !host.name.isEmpty {
            return host.name
        }
        return String(host.id.prefix(8))
    }

    private func title(of row: SessionRow) -> String {
        if !row.name.isEmpty {
            return row.name
        }
        return "session \(row.id)"
    }
}
