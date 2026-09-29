import Foundation
import Security

final class KeychainStorage: Storage {
    private var item: [CFString: Any] {
        [kSecClass: kSecClassGenericPassword, kSecAttrService: "su.molf.ios", kSecAttrAccount: "core"]
    }

    func load() -> Data? {
        var query = item
        query[kSecReturnData] = true
        query[kSecMatchLimit] = kSecMatchLimitOne
        var found: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &found) == errSecSuccess else { return nil }
        return found as? Data
    }

    func save(bytes: Data) {
        let update: [CFString: Any] = [kSecValueData: bytes]
        if SecItemUpdate(item as CFDictionary, update as CFDictionary) == errSecItemNotFound {
            var add = item
            add[kSecValueData] = bytes
            add[kSecAttrAccessible] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            SecItemAdd(add as CFDictionary, nil)
        }
    }
}
