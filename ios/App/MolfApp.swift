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
                    for link in ProcessInfo.processInfo.arguments where link.hasPrefix("molf://") {
                        await model.pair(link: link).value
                    }
                }
        }
        .onChange(of: phase) { _, phase in model.phase(phase) }
    }
}
