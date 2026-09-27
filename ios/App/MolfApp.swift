import SwiftUI

@main
struct MolfApp: App {
    @State private var model = Model.live()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            RootView(model: model)
                .onOpenURL { url in
                    if let (host, session) = opened(url) {
                        model.open(SessionRef(host: host, session: session))
                    } else {
                        model.pair(link: url.absoluteString)
                    }
                }
                .task {
                    for link in ProcessInfo.processInfo.arguments where link.hasPrefix("molf://") {
                        await model.pair(link: link).value
                    }
                }
        }
        .onChange(of: phase) { _, phase in model.phase(phase) }
    }
}
