import AppKit
import UserNotifications

final class Notifier: NSObject, UNUserNotificationCenterDelegate, @unchecked Sendable {
    weak var model: Model?
    private let center = UNUserNotificationCenter.current()

    init(model: Model) {
        self.model = model
        super.init()
        center.delegate = self
        let yes = UNNotificationAction(identifier: "yes", title: String(localized: .yes))
        let show = UNNotificationAction(identifier: "show", title: String(localized: .show), options: .foreground)
        center.setNotificationCategories([
            UNNotificationCategory(identifier: "waiting", actions: [yes, show], intentIdentifiers: []),
            UNNotificationCategory(identifier: "done", actions: [show], intentIdentifiers: []),
        ])
        center.requestAuthorization(options: [.alert, .sound, .badge]) { _, _ in }
    }

    func show(_ session: UInt64, name: String, body: String, waiting: Bool) {
        let content = UNMutableNotificationContent()
        content.title = name
        content.body = body
        content.userInfo = ["session": session]
        content.categoryIdentifier = waiting ? "waiting" : "done"
        content.sound = .default
        center.add(UNNotificationRequest(identifier: "\(session)", content: content, trigger: nil))
    }

    func retract(_ session: UInt64) {
        center.removeDeliveredNotifications(withIdentifiers: ["\(session)"])
        center.removePendingNotificationRequests(withIdentifiers: ["\(session)"])
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions {
        let session = (notification.request.content.userInfo["session"] as? NSNumber)?.uint64Value
        let looking = await MainActor.run { session.map { model?.looking(at: $0) ?? false } ?? false }
        return looking ? [] : [.banner, .list, .sound]
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        guard let session = (response.notification.request.content.userInfo["session"] as? NSNumber)?.uint64Value else { return }
        let action = response.actionIdentifier
        await MainActor.run {
            if action == "yes" {
                model?.core.key(host: local, session: session, key: "enter", mods: 0, text: nil)
            } else {
                NSApp.activate()
                model?.openRequest(session)
            }
        }
    }
}
