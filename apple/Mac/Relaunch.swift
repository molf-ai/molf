import AppKit

@MainActor
final class Relaunch {
    private let installed: String?
    private var timer: Timer?

    init(model: Model) {
        installed = Relaunch.identity()
        guard installed != nil else { return }
        timer = Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { [weak self, weak model] _ in
            MainActor.assumeIsolated {
                guard let self, let model, model.recording == nil, Relaunch.identity() != self.installed else { return }
                self.timer?.invalidate()
                self.relaunch()
            }
        }
    }

    static func identity() -> String? {
        guard let path = Bundle.main.executablePath, let attributes = try? FileManager.default.attributesOfItem(atPath: path) else { return nil }
        return "\(attributes[.systemFileNumber] ?? 0):\(attributes[.size] ?? 0):\(attributes[.modificationDate] ?? 0)"
    }

    private func relaunch() {
        let reopen = Process()
        reopen.executableURL = URL(fileURLWithPath: "/bin/sh")
        let rig = ProcessInfo.processInfo.environment["MOLF_RIG"].map { ["--env", "MOLF_RIG=\($0)"] } ?? []
        let open = [Bundle.main.bundlePath] + rig + ["--args"] + CommandLine.arguments.dropFirst()
        reopen.arguments = ["-c", "while kill -0 \(ProcessInfo.processInfo.processIdentifier) 2>/dev/null; do sleep 0.2; done; exec /usr/bin/open \"$@\"", "sh"] + open
        guard (try? reopen.run()) != nil else { return }
        AppDelegate.bypass = true
        NSApp.terminate(nil)
    }
}
