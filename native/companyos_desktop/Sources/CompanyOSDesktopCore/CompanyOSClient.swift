import Foundation
import Security

public struct DaemonSnapshot: Codable, Sendable {
  public let healthy: Bool
  public let pid: Int?
  public let startedAt: String?
  public let version: String?
  public let policySchema: String?

  enum CodingKeys: String, CodingKey {
    case healthy, pid, version
    case startedAt = "started_at"
    case policySchema = "policy_schema"
  }
}

public struct StatusSnapshot: Sendable {
  public let version: String
  public let daemon: DaemonSnapshot
  public let telemetryLevel: String
  public let syncMode: String
  public let updateChannel: String

  private struct Wire: Codable {
    struct Policy: Codable {
      let telemetryLevel: String
      let sync: String
      let updateChannel: String
      enum CodingKeys: String, CodingKey {
        case sync
        case telemetryLevel = "telemetry_level"
        case updateChannel = "update_channel"
      }
    }
    let version: String
    let daemon: DaemonSnapshot
    let policy: Policy
  }

  public static func decode(_ data: Data) throws -> StatusSnapshot {
    let wire = try JSONDecoder().decode(Wire.self, from: data)
    return StatusSnapshot(
      version: wire.version, daemon: wire.daemon, telemetryLevel: wire.policy.telemetryLevel,
      syncMode: wire.policy.sync, updateChannel: wire.policy.updateChannel)
  }
}

public struct HarnessEventSnapshot: Codable, Identifiable, Sendable {
  public let seq: UInt64
  public let occurredAtMs: UInt64
  public let kind: String
  public let stream: String?
  public let message: String
  public var id: UInt64 { seq }
  enum CodingKeys: String, CodingKey {
    case seq, kind, stream, message
    case occurredAtMs = "occurred_at_ms"
  }
}

public struct HarnessLaunchSnapshot: Codable, Sendable {
  public let sessionID: String
  public let adapterID: String
  public let status: String
  enum CodingKeys: String, CodingKey {
    case status
    case sessionID = "session_id"
    case adapterID = "adapter_id"
  }
}

public enum CompanyOSClientError: LocalizedError {
  case command(String)
  public var errorDescription: String? {
    switch self {
    case .command(let message): message
    }
  }
}

public final class CompanyOSClient: @unchecked Sendable {
  private let executable: URL

  public init(executable: URL? = nil) {
    if let executable {
      self.executable = executable
      return
    }
    if let configured = ProcessInfo.processInfo.environment["COMPANYOS_CLI"] {
      self.executable = URL(fileURLWithPath: configured)
    } else if FileManager.default.isExecutableFile(
      atPath: Bundle.main.bundleURL.appendingPathComponent("Contents/Resources/bin/companyos").path)
    {
      self.executable = Bundle.main.bundleURL.appendingPathComponent(
        "Contents/Resources/bin/companyos")
    } else {
      self.executable = URL(fileURLWithPath: "/usr/local/bin/companyos")
    }
  }

  public static func harnessLaunchArguments(adapterID: String, workspace: String) -> [String] {
    ["harness", "launch", adapterID, "--workspace", workspace, "--json"]
  }

  public func status() async throws -> StatusSnapshot {
    try StatusSnapshot.decode(await run(["status", "--json"], acceptsFailureOutput: true))
  }

  public func repair() async throws -> String {
    String(decoding: try await run(["doctor", "--fix"]), as: UTF8.self)
  }

  public func adapters() async throws -> Set<String> {
    struct Adapter: Codable {
      let id: String
      let allowed: Bool
      let installed: Bool
    }
    let adapters = try JSONDecoder().decode(
      [Adapter].self, from: await run(["adapters", "list", "--json"]))
    return Set(adapters.filter { $0.allowed && $0.installed }.map(\.id))
  }

  public func launch(adapterID: String, workspace: URL) async throws -> HarnessLaunchSnapshot {
    let data = try await run(
      Self.harnessLaunchArguments(adapterID: adapterID, workspace: workspace.path))
    return try JSONDecoder().decode(HarnessLaunchSnapshot.self, from: data)
  }

  public func control(_ action: String, sessionID: String) async throws -> Data {
    try await run(["harness", action, sessionID, "--json"])
  }

  public func events(sessionID: String) async throws -> [HarnessEventSnapshot] {
    struct Wire: Codable { let events: [HarnessEventSnapshot] }
    return try JSONDecoder().decode(
      Wire.self, from: await run(["harness", "events", sessionID, "--json"])
    ).events
  }

  private func run(_ arguments: [String], acceptsFailureOutput: Bool = false) async throws -> Data {
    try await Task.detached { [executable] in
      let process = Process()
      let stdout = Pipe()
      let stderr = Pipe()
      process.executableURL = executable
      process.arguments = arguments
      process.standardOutput = stdout
      process.standardError = stderr
      do { try process.run() } catch {
        throw CompanyOSClientError.command("Could not run companyos: \(error.localizedDescription)")
      }
      process.waitUntilExit()
      let output = stdout.fileHandleForReading.readDataToEndOfFile()
      let error = stderr.fileHandleForReading.readDataToEndOfFile()
      if process.terminationStatus != 0 && !(acceptsFailureOutput && !output.isEmpty) {
        throw CompanyOSClientError.command(
          String(decoding: error, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines))
      }
      return output
    }.value
  }
}

public enum CompanyOSKeychain {
  private static let service = "com.companyos.desktop"

  public static func store(account: String, secret: Data) throws {
    let query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service,
      kSecAttrAccount as String: account,
    ]
    SecItemDelete(query as CFDictionary)
    var value = query
    value[kSecValueData as String] = secret
    let status = SecItemAdd(value as CFDictionary, nil)
    guard status == errSecSuccess else {
      throw CompanyOSClientError.command("Keychain refused secret storage (\(status))")
    }
  }

  public static func load(account: String) throws -> Data? {
    let query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service,
      kSecAttrAccount as String: account, kSecReturnData as String: true,
      kSecMatchLimit as String: kSecMatchLimitOne,
    ]
    var item: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &item)
    if status == errSecItemNotFound { return nil }
    guard status == errSecSuccess else {
      throw CompanyOSClientError.command("Keychain read failed (\(status))")
    }
    return item as? Data
  }

  public static func delete(account: String) throws {
    let query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service,
      kSecAttrAccount as String: account,
    ]
    let status = SecItemDelete(query as CFDictionary)
    guard status == errSecSuccess || status == errSecItemNotFound else {
      throw CompanyOSClientError.command("Keychain delete failed (\(status))")
    }
  }
}
