import Foundation
import UserNotifications

protocol Notifying: AnyObject {
    func ask()
    func show(_ ref: SessionRef, name: String, waiting: Bool, computer: String)
    func retract(_ ref: SessionRef)
}

final class Notifier: NSObject, Notifying, UNUserNotificationCenterDelegate, @unchecked Sendable {
    weak var model: Model?
    private let center = UNUserNotificationCenter.current()

    init(model: Model) {
        self.model = model
        super.init()
        center.delegate = self
    }

    func ask() {
        center.requestAuthorization(options: [.alert, .sound, .badge]) { _, _ in }
    }

    func show(_ ref: SessionRef, name: String, waiting: Bool, computer: String) {
        let content = UNMutableNotificationContent()
        content.title = name
        content.body = String(localized: waiting ? .notifyWaiting(computer: computer) : .notifyFinished(computer: computer))
        content.userInfo = ["host": ref.host, "session": ref.session]
        content.threadIdentifier = ref.host
        content.sound = .default
        center.add(UNNotificationRequest(identifier: identifier(ref), content: content, trigger: nil))
    }

    func retract(_ ref: SessionRef) {
        center.removeDeliveredNotifications(withIdentifiers: [identifier(ref)])
        center.removePendingNotificationRequests(withIdentifiers: [identifier(ref)])
    }

    private func identifier(_ ref: SessionRef) -> String {
        "\(ref.host) \(ref.session)"
    }

    private func ref(_ notification: UNNotification) -> SessionRef? {
        let info = notification.request.content.userInfo
        guard let host = info["host"] as? String, let session = (info["session"] as? NSNumber)?.uint64Value else { return nil }
        return SessionRef(host: host, session: session)
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        let ref = ref(notification)
        let front = await MainActor.run { model?.front }
        return ref == front ? [] : [.banner, .list, .sound]
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        guard let ref = ref(response.notification) else { return }
        await MainActor.run { model?.open(ref) }
    }
}
