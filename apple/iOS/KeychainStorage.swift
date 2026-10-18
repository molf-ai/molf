import Foundation
import Security

/// The core's blob — the phone's key, its hosts — in the Keychain, this
/// device only: a copy restored onto another phone would be a second phone
/// nobody paired.
final class KeychainStorage: Storage {
    private var item: [CFString: Any] {
        [kSecClass: kSecClassGenericPassword, kSecAttrService: "dev.flof.ios", kSecAttrAccount: "core"]
    }

    func load() throws -> Data? {
        var query = item
        query[kSecReturnData] = true
        query[kSecMatchLimit] = kSecMatchLimitOne
        var found: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &found)
        switch status {
        case errSecSuccess: return found as? Data
        case errSecItemNotFound: return nil
        default: throw StorageError.Unreadable(reason: "keychain status \(status)")
        }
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
