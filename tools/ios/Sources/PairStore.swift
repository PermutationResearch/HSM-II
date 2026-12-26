import Foundation
import Security

enum PairStore {
  private static var query: [String: Any] {
    [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: "ca.hsm.bterm.keep",
      kSecAttrAccount as String: "computer",
    ]
  }

  static func read() throws -> Pairing? {
    var request = query
    request[kSecReturnData as String] = true
    var value: CFTypeRef?
    let status = SecItemCopyMatching(request as CFDictionary, &value)
    if status == errSecItemNotFound { return nil }
    guard status == errSecSuccess, let bytes = value as? Data,
      let pairing = Pairing(String(decoding: bytes, as: UTF8.self))
    else { throw Failure.keychain }
    return pairing
  }

  static func save(_ link: String) throws {
    let values =
      [
        kSecValueData as String: Data(link.utf8),
        kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
      ] as [String: Any]
    let status = SecItemUpdate(query as CFDictionary, values as CFDictionary)
    if status == errSecItemNotFound {
      let item = query.merging(values) { _, value in value }
      guard SecItemAdd(item as CFDictionary, nil) == errSecSuccess else { throw Failure.keychain }
    } else if status != errSecSuccess {
      throw Failure.keychain
    }
  }

  static func forget() throws {
    let status = SecItemDelete(query as CFDictionary)
    guard status == errSecSuccess || status == errSecItemNotFound else { throw Failure.keychain }
  }

  enum Failure: Error { case keychain }
}
