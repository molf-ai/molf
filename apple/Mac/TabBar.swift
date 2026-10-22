import AppKit

@MainActor
final class TabBar: NSObject, NSMenuItemValidation {
    private unowned let model: Model
    private var menus: NSObjectProtocol?
    private static let ours = NSUserInterfaceItemIdentifier("su.molf.tabMenu")

    init(model: Model) {
        self.model = model
        super.init()
        menus = NotificationCenter.default.addObserver(forName: Notification.Name("NSMenuWillOpenNotification"), object: nil, queue: .main) { [weak self] note in
            MainActor.assumeIsolated {
                if let menu = note.object as? NSMenu { self?.dress(menu) }
            }
        }
    }

    private func dress(_ menu: NSMenu) {
        let native = { (name: String) in menu.items.first { $0.action == NSSelectorFromString(name) } }
        guard let close = native("performClose:"), let others = native("performCloseOtherTabs:"),
              let window = close.target as? NSWindow, let tab = model.id(of: window)
        else { return }
        menu.items.filter { $0.identifier == Self.ours }.forEach(menu.removeItem)
        func item(_ title: LocalizedStringResource, _ action: Selector) -> NSMenuItem {
            let item = NSMenuItem(title: String(localized: title), action: action, keyEquivalent: "")
            item.identifier = Self.ours
            item.target = self
            item.representedObject = tab
            return item
        }
        func place(_ added: NSMenuItem, after anchor: NSMenuItem) -> NSMenuItem {
            menu.insertItem(added, at: menu.index(of: anchor) + 1)
            return added
        }
        others.isHidden = true
        _ = place(item(.closeTabsToTheRight, #selector(closeRight(_:))), after: place(item(.closeOtherTabs, #selector(closeOthers(_:))), after: others))
    }

    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        guard let tab = tab(of: item) else { return false }
        return switch item.action {
        case #selector(closeRight(_:)): !rightOf(tab, in: model.order(around: tab)).isEmpty
        case #selector(closeOthers(_:)): model.order(around: tab).count > 1
        default: true
        }
    }

    private func tab(of item: NSMenuItem) -> UUID? {
        item.representedObject as? UUID
    }

    @objc private func closeRight(_ item: NSMenuItem) {
        tab(of: item).map { model.closeRight(of: $0) }
    }

    @objc private func closeOthers(_ item: NSMenuItem) {
        tab(of: item).map { model.closeOthers(than: $0) }
    }
}
