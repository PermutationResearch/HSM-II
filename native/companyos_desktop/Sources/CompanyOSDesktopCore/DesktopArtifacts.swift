import CryptoKit
import Foundation

/// A tab the desktop host is willing to render inside its authenticated WebKit
/// session. It deliberately carries a single Console origin, rather than an
/// arbitrary URL supplied by a model, provider, or task payload.
public struct EmbeddedBrowserTab: Identifiable, Equatable, Sendable {
  public let id: UUID
  public let title: String
  public let url: URL

  public init(title: String, url: URL) {
    self.id = UUID()
    self.title = title
    self.url = url
  }
}

public enum DesktopPreviewPolicy {
  /// Returns the configured Company Console address when it is a safe HTTP(S)
  /// origin. The default is the local Console development/desktop bridge.
  public static func consoleURL(environment: [String: String] = ProcessInfo.processInfo.environment) -> URL? {
    let raw = environment["COMPANYOS_CONSOLE_URL"]
      ?? environment["HSM_COMPANY_CONSOLE_URL"]
      ?? "http://127.0.0.1:3050"
    guard let url = URL(string: raw), validOrigin(url) else { return nil }
    return url
  }

  public static func consoleTab(environment: [String: String] = ProcessInfo.processInfo.environment) -> EmbeddedBrowserTab? {
    guard let url = consoleURL(environment: environment) else { return nil }
    return EmbeddedBrowserTab(title: "Company Console", url: url)
  }

  /// Same-origin navigation is the complete embedded browsing ceiling. OAuth
  /// consent and other provider origins remain an explicit external-browser
  /// action; the native shell never copies Console cookies or credentials.
  public static func allows(_ candidate: URL, in tab: EmbeddedBrowserTab) -> Bool {
    guard validOrigin(candidate), let candidateHost = candidate.host?.lowercased(),
      let tabHost = tab.url.host?.lowercased()
    else { return false }
    return candidate.scheme?.lowercased() == tab.url.scheme?.lowercased()
      && candidateHost == tabHost
      && effectivePort(candidate) == effectivePort(tab.url)
  }

  private static func validOrigin(_ url: URL) -> Bool {
    guard ["http", "https"].contains(url.scheme?.lowercased() ?? ""),
      let host = url.host, !host.isEmpty, url.user == nil, url.password == nil
    else { return false }
    // Cleartext is acceptable solely for loopback development/desktop bridges.
    if url.scheme?.lowercased() == "http" {
      return ["localhost", "127.0.0.1", "::1"].contains(host.lowercased())
    }
    return true
  }

  private static func effectivePort(_ url: URL) -> Int {
    url.port ?? (url.scheme?.lowercased() == "https" ? 443 : 80)
  }
}

public enum ProviderImageArtifactError: LocalizedError, Equatable {
  case invalidProvider
  case invalidArtifactID
  case unsupportedMediaType(String)
  case invalidBase64
  case invalidImageData
  case empty
  case tooLarge(Int)
  case digestMismatch

  public var errorDescription: String? {
    switch self {
    case .invalidProvider: "Provider image artifact has an invalid provider name."
    case .invalidArtifactID: "Provider image artifact has an invalid artifact ID."
    case .unsupportedMediaType(let mime): "Provider image artifact media type is not supported: \(mime)."
    case .invalidBase64: "Provider image artifact is not strict base64 data."
    case .invalidImageData: "Provider image artifact bytes do not match the declared image type."
    case .empty: "Provider image artifact is empty."
    case .tooLarge(let bytes): "Provider image artifact is too large (\(bytes) bytes)."
    case .digestMismatch: "Provider image artifact checksum did not match its declared digest."
    }
  }
}

/// The only image payload accepted from a provider session event. Remote URLs,
/// HTML/SVG, and opaque attachments are intentionally excluded: accepting them
/// would let an untrusted provider turn the desktop into a fetcher or renderer.
public struct ProviderImageArtifactPayload: Codable, Sendable {
  public let provider: String
  public let artifactID: String
  public let mimeType: String
  public let imageBase64: String
  public let sha256: String?

  enum CodingKeys: String, CodingKey {
    case provider
    case artifactID = "artifact_id"
    case mimeType = "mime_type"
    case imageBase64 = "image_base64"
    case sha256
  }

  public init(provider: String, artifactID: String, mimeType: String, imageBase64: String, sha256: String? = nil) {
    self.provider = provider
    self.artifactID = artifactID
    self.mimeType = mimeType
    self.imageBase64 = imageBase64
    self.sha256 = sha256
  }

  public func decodedImage() throws -> (data: Data, digest: String, fileExtension: String) {
    guard Self.safeIdentifier(provider) else { throw ProviderImageArtifactError.invalidProvider }
    guard Self.safeIdentifier(artifactID) else { throw ProviderImageArtifactError.invalidArtifactID }
    let normalizedMime = mimeType.lowercased()
    let ext: String
    switch normalizedMime {
    case "image/png": ext = "png"
    case "image/jpeg": ext = "jpg"
    case "image/gif": ext = "gif"
    case "image/webp": ext = "webp"
    default: throw ProviderImageArtifactError.unsupportedMediaType(mimeType)
    }
    guard let data = Data(base64Encoded: imageBase64) else {
      throw ProviderImageArtifactError.invalidBase64
    }
    guard !data.isEmpty else { throw ProviderImageArtifactError.empty }
    guard data.count <= ProviderImageArtifactStore.maximumBytes else {
      throw ProviderImageArtifactError.tooLarge(data.count)
    }
    guard Self.matchesMagicBytes(data, mimeType: normalizedMime) else {
      throw ProviderImageArtifactError.invalidImageData
    }
    let digest = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    if let declared = sha256?.lowercased(), declared != digest {
      throw ProviderImageArtifactError.digestMismatch
    }
    return (data, digest, ext)
  }

  public static func fromDeclaredSessionEvent(_ event: HarnessEventSnapshot) -> ProviderImageArtifactPayload? {
    guard event.kind == "provider_image_artifact" else { return nil }
    return try? JSONDecoder().decode(Self.self, from: Data(event.message.utf8))
  }

  private static func safeIdentifier(_ value: String) -> Bool {
    !value.isEmpty && value.count <= 128 && value.allSatisfy { $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" || $0 == "." }
  }

  private static func matchesMagicBytes(_ data: Data, mimeType: String) -> Bool {
    switch mimeType {
    case "image/png":
      data.starts(with: Data([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))
    case "image/jpeg":
      data.starts(with: Data([0xff, 0xd8, 0xff]))
    case "image/gif":
      data.starts(with: Data("GIF87a".utf8)) || data.starts(with: Data("GIF89a".utf8))
    case "image/webp":
      data.count >= 12 && data.prefix(4) == Data("RIFF".utf8) && data.dropFirst(8).prefix(4) == Data("WEBP".utf8)
    default:
      false
    }
  }
}

public struct StoredProviderImageArtifact: Identifiable, Equatable, Sendable {
  public let id: String
  public let provider: String
  public let mimeType: String
  public let byteCount: Int
  public let digest: String
  public let fileURL: URL
}

/// A local, private cache for provider-generated image artifacts. This is not
/// an upload path and carries no authority; a separate governed artifact route
/// must be used when an image becomes Company OS evidence.
public struct ProviderImageArtifactStore: Sendable {
  public static let maximumBytes = 20 * 1024 * 1024
  private let directory: URL

  public init(directory: URL) throws {
    self.directory = directory
    try FileManager.default.createDirectory(
      at: directory, withIntermediateDirectories: true,
      attributes: [.posixPermissions: 0o700])
  }

  public static func defaultStore() throws -> ProviderImageArtifactStore {
    let root = try FileManager.default.url(
      for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil,
      create: true)
    return try ProviderImageArtifactStore(directory: root.appendingPathComponent("CompanyOS/artifacts", isDirectory: true))
  }

  public func ingest(_ payload: ProviderImageArtifactPayload) throws -> StoredProviderImageArtifact {
    let image = try payload.decodedImage()
    let filename = "\(payload.provider)-\(payload.artifactID)-\(image.digest.prefix(16)).\(image.fileExtension)"
    let destination = directory.appendingPathComponent(filename, isDirectory: false)
    if !FileManager.default.fileExists(atPath: destination.path) {
      try image.data.write(to: destination, options: .atomic)
      try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: destination.path)
    }
    return StoredProviderImageArtifact(
      id: "\(payload.provider):\(payload.artifactID):\(image.digest)", provider: payload.provider,
      mimeType: payload.mimeType, byteCount: image.data.count, digest: image.digest, fileURL: destination)
  }
}
