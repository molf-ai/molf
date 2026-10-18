import SwiftUI
import UIKit

@main
struct FlofApp: App {
    @State private var model = Model.live()
    @State private var grace = BackgroundGrace()
    @Environment(\.scenePhase) private var phase

    init() {
        // A bar's title is UIKit's to draw, in the system's white unless
        // told: the theme's text instead (D336). The bar itself stays the
        // system's glass.
        let titles: [NSAttributedString.Key: Any] = [.foregroundColor: Theme.UI.text]
        UINavigationBar.appearance().titleTextAttributes = titles
        UINavigationBar.appearance().largeTitleTextAttributes = titles
    }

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
                    // Links given at launch, for driving the app from a
                    // script: `simctl openurl` asks the person first.
                    for link in ProcessInfo.processInfo.arguments where link.hasPrefix("molf://") {
                        await model.pair(link: link).value
                    }
                    for link in ProcessInfo.processInfo.arguments where link.hasPrefix("flof://open") {
                        guard let url = URL(string: link), let (host, session) = opened(url) else { continue }
                        let ref = SessionRef(host: host, session: session)
                        // The session's row comes with the host's list.
                        for _ in 0..<100 where model.row(ref) == nil {
                            try? await Task.sleep(for: .milliseconds(100))
                        }
                        if link.contains("mode=terminal") {
                            model.modes[ref] = .terminal
                        }
                        model.open(ref)
                    }
                    if ProcessInfo.processInfo.arguments.contains("flof-hosts") {
                        model.showComputers = true
                    }
                    if ProcessInfo.processInfo.arguments.contains("flof-accounts") {
                        // The accounts come with the host's state.
                        for _ in 0..<100 where model.shownAccounts == nil {
                            try? await Task.sleep(for: .milliseconds(100))
                        }
                        model.openAccounts()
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
