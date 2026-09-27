import SwiftUI

@main
struct MolfApp: App {
    @State private var model = Model.live()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            RootView(model: model)
                .onOpenURL { model.pair(link: $0.absoluteString) }
                .task {
                    if let link = ProcessInfo.processInfo.arguments.first(where: { $0.hasPrefix("molf://") }) {
                        model.pair(link: link)
                    }
                }
        }
        .onChange(of: phase) { _, phase in model.phase(phase) }
    }
}
