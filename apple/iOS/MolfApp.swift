import SwiftUI
import UIKit

@main
struct MolfApp: App {
    @State private var model = Model.live()
    @State private var grace = BackgroundGrace()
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
            #if DEBUG
                .task {
                    for link in ProcessInfo.processInfo.arguments where link.hasPrefix("molf://") {
                        await model.pair(link: link).value
                    }
                }
            #endif
        }
        .onChange(of: phase) { _, phase in
            grace.follow(phase)
            model.phase(phase)
        }
    }
}

@MainActor
final class BackgroundGrace {
    private var task = UIBackgroundTaskIdentifier.invalid

    func follow(_ phase: ScenePhase) {
        if phase == .background {
            guard task == .invalid else { return }
            task = UIApplication.shared.beginBackgroundTask(withName: "background grace") { [weak self] in
                MainActor.assumeIsolated { self?.end() }
            }
        } else {
            end()
        }
    }

    private func end() {
        guard task != .invalid else { return }
        UIApplication.shared.endBackgroundTask(task)
        task = .invalid
    }
}
