import AppKit

final class CloseGuard: NSObject, NSWindowDelegate {
    let inner: NSWindowDelegate?
    let mayClose: (NSWindow) -> Bool

    init(inner: NSWindowDelegate?, mayClose: @escaping (NSWindow) -> Bool) {
        self.inner = inner
        self.mayClose = mayClose
    }

    override func responds(to selector: Selector!) -> Bool {
        super.responds(to: selector) || inner?.responds(to: selector) == true
    }

    override func forwardingTarget(for selector: Selector!) -> Any? {
        inner?.responds(to: selector) == true ? inner : nil
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        mayClose(sender) && inner?.windowShouldClose?(sender) != false
    }
}

func refuseNewWindowForTab(_ object: NSObject) {
    let base: AnyClass = type(of: object)
    let name = "Refusing" + NSStringFromClass(base)
    guard !NSStringFromClass(base).hasPrefix("Refusing") else { return }
    let refusing: AnyClass = NSClassFromString(name) ?? {
        let made: AnyClass = objc_allocateClassPair(base, name, 0)!
        let responds = #selector(NSObject.responds(to:))
        typealias Responds = @convention(c) (AnyObject, Selector, Selector) -> Bool
        let inherited = unsafeBitCast(class_getMethodImplementation(base, responds), to: Responds.self)
        let refuse: @convention(block) (AnyObject, Selector) -> Bool = { this, selector in
            selector != #selector(NSResponder.newWindowForTab(_:)) && inherited(this, responds, selector)
        }
        class_addMethod(made, responds, imp_implementationWithBlock(refuse), "B@::")
        objc_registerClassPair(made)
        return made
    }()
    object_setClass(object, refusing)
}

enum QuitChoice {
    case quit
    case stopSessions
    case cancel
}

func shouldAskQuit(_ sessions: [SessionRow]) -> Bool {
    sessions.contains(where: \.running)
}

func countBusyAgents(_ sessions: [UInt64], rows: (UInt64) -> SessionRow?) -> Int {
    sessions.filter { [.working, .waiting].contains(signal(rows($0)?.agent)) }.count
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    weak var model: Model?
    static var bypass = false

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let model, !AppDelegate.bypass, shouldAskQuit(model.sessions) else { return .terminateNow }
        switch askQuit(running: model.sessions.filter(\.running).count) {
        case .quit:
            return .terminateNow
        case .cancel:
            return .terminateCancel
        case .stopSessions:
            let core = model.core
            Task {
                _ = await Task.detached { core.shutdownAndWait(host: local) }.value
                NSApp.reply(toApplicationShouldTerminate: true)
            }
            return .terminateLater
        }
    }

    private func askQuit(running: Int) -> QuitChoice {
        let alert = NSAlert()
        alert.messageText = String(localized: .quitTitle)
        alert.informativeText = String(localized: .quitMessage(count: running))
        alert.addButton(withTitle: String(localized: .quit))
        let stop = alert.addButton(withTitle: String(localized: .quitAndStopSessions))
        stop.hasDestructiveAction = true
        alert.addButton(withTitle: String(localized: .cancel))
        switch alert.runModal() {
        case .alertFirstButtonReturn: return .quit
        case .alertSecondButtonReturn: return .stopSessions
        default: return .cancel
        }
    }
}
