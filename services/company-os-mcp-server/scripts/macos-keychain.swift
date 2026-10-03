import Foundation
import Security

// Keep the refresh credential on stdin/stdout. `security -w` truncates long
// passwords, while passing one on its command line exposes it to process lists.
guard CommandLine.arguments.count == 4,
      ["get", "set", "delete"].contains(CommandLine.arguments[1]) else {
    fputs("usage: macos-keychain.swift <get|set|delete> <service> <account>\n", stderr)
    exit(2)
}

let operation = CommandLine.arguments[1]
let query: [String: Any] = [
    kSecClass as String: kSecClassGenericPassword,
    kSecAttrService as String: CommandLine.arguments[2],
    kSecAttrAccount as String: CommandLine.arguments[3],
]

if operation == "get" {
    var lookup = query
    lookup[kSecReturnData as String] = true
    lookup[kSecMatchLimit as String] = kSecMatchLimitOne
    var result: CFTypeRef?
    let status = SecItemCopyMatching(lookup as CFDictionary, &result)
    if status == errSecItemNotFound { exit(3) }
    guard status == errSecSuccess, let data = result as? Data else {
        fputs("keychain read failed with OSStatus \(status)\n", stderr)
        exit(1)
    }
    FileHandle.standardOutput.write(data)
    exit(0)
}

if operation == "delete" {
    let status = SecItemDelete(query as CFDictionary)
    if status == errSecItemNotFound { exit(3) }
    guard status == errSecSuccess else {
        fputs("keychain deletion failed with OSStatus \(status)\n", stderr)
        exit(1)
    }
    exit(0)
}

let value = FileHandle.standardInput.readDataToEndOfFile()
guard !value.isEmpty else {
    fputs("refusing to store an empty keychain value\n", stderr)
    exit(2)
}
var status = SecItemUpdate(query as CFDictionary, [kSecValueData as String: value] as CFDictionary)
if status == errSecItemNotFound {
    var item = query
    item[kSecValueData as String] = value
    status = SecItemAdd(item as CFDictionary, nil)
}
guard status == errSecSuccess else {
    fputs("keychain write failed with OSStatus \(status)\n", stderr)
    exit(1)
}
