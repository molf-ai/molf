import SwiftUI

@main
struct MolfApp: App {
    @State private var model = Model.live()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            RootView(model: model)
                .onOpenURL { model.pair(link: $0.absoluteString) }
                .task { await launchArguments(ProcessInfo.processInfo.arguments) }
        }
        .onChange(of: phase) { _, phase in model.phase(phase) }
    }

    private func launchArguments(_ arguments: [String]) async {
        if let link = arguments.first(where: { $0.hasPrefix("molf://") }) {
            await model.pair(link: link).value
        }
        guard let open = arguments.first(where: { $0.hasPrefix("molf-open:") }),
              let session = UInt64(open.dropFirst("molf-open:".count)),
              let host = model.host?.id
        else { return }
        model.open(SessionRef(host: host, session: session))
        guard let typed = arguments.first(where: { $0.hasPrefix("molf-type:") }) else { return }
        try? await Task.sleep(for: .seconds(3))
        model.submit(String(typed.dropFirst("molf-type:".count)).replacing("+", with: " "))
    }
}
