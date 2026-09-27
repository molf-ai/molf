import SwiftUI

@main
struct MolfApp: App {
    @StateObject private var model = MolfModel()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            ContentView()
                .environmentObject(model)
                .onOpenURL { url in model.pair(from: url) }
                .onAppear {
                    model.core.start()
                    // The simulator's Safari asks before handing a custom
                    // scheme over and `simctl` cannot tap; the launch
                    // arguments carry the same link straight in for the
                    // automated runs (`molf-spawn`, `molf-type:<text>`).
                    for argument in ProcessInfo.processInfo.arguments {
                        if argument.hasPrefix("molf://"), let url = URL(string: argument) {
                            model.pair(from: url)
                        }
                        if argument.hasPrefix("molf-open:") {
                            model.autoOpen = UInt64(argument.dropFirst("molf-open:".count))
                        }
                    }
                    if ProcessInfo.processInfo.arguments.contains("molf-spawn") {
                        Task { @MainActor in
                            for _ in 0..<20 {
                                if let host = model.hosts.first(where: { $0.state == .connected }) {
                                    model.spawn(on: host.id, cols: 50, rows: 30)
                                    break
                                }
                                try? await Task.sleep(nanoseconds: 300_000_000)
                            }
                        }
                    }
                    if let typed = ProcessInfo.processInfo.arguments.first(where: { $0.hasPrefix("molf-type:") }) {
                        Task { @MainActor in
                            for _ in 0..<20 {
                                if model.hosts.first(where: { $0.state == .connected }) != nil {
                                    break
                                }
                                try? await Task.sleep(nanoseconds: 300_000_000)
                            }
                            try? await Task.sleep(nanoseconds: 2_000_000_000)
                            let text = typed.dropFirst("molf-type:".count).replacing("+", with: " ")
                            if let host = model.hosts.first, let session = model.autoOpen {
                                model.core.text(host: host.id, session: session, text: text + "\n")
                            }
                        }
                    }
                }
        }
        .onChange(of: phase) { newPhase in
            switch newPhase {
            case .active:
                model.core.foreground()
            case .background:
                model.core.background()
            default:
                break
            }
        }
    }
}
