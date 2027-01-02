// What the widgets show, as the app's window makes it (src/widget.ts), and where it's
// kept: a Keychain item in a group that only the app and its widgets have. The vault's
// keys aren't in that group, so the widgets can't read them.

import Foundation
import Security

struct WidgetTasks: Codable {
    struct Todo: Codable {
        var title: String
        var project: String?
        var deadline: String?
    }

    /// The ids of a list's first to-dos, and how many it has in all.
    struct Listing: Codable {
        var count: Int
        var first: [String]
    }

    struct Day: Codable {
        /// "2027-01-02", so they sort as text.
        var day: String
        var today: Listing
        var inbox: Listing
        var anytime: Listing
    }

    var days: [Day]
    var todos: [String: Todo]
}

enum WidgetStore {
    /// The item, in the group both programs' Info.plist name.
    private static var item: [CFString: Any] {
        var item: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: "org.idealos.todo.widgets",
            kSecAttrAccount: "tasks",
        ]
        item[kSecAttrAccessGroup] = Bundle.main.object(forInfoDictionaryKey: "WidgetKeychainGroup")
        return item
    }

    static func load() -> Data? {
        var query = item
        query[kSecReturnData] = true
        var found: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &found) == errSecSuccess else { return nil }
        return found as? Data
    }

    /// Keep `data`, or nothing if it's empty. False if the Keychain refused.
    static func save(_ data: Data) -> Bool {
        if data.isEmpty {
            let status = SecItemDelete(item as CFDictionary)
            return status == errSecSuccess || status == errSecItemNotFound
        }
        let values: [CFString: Any] = [
            kSecValueData: data,
            // Readable while the phone is locked, as a widget may be drawn then, but not before it's
            // first unlocked, and never in a backup for another phone.
            kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        let status = SecItemUpdate(item as CFDictionary, values as CFDictionary)
        guard status == errSecItemNotFound else { return status == errSecSuccess }
        return SecItemAdd(item.merging(values) { $1 } as CFDictionary, nil) == errSecSuccess
    }
}
