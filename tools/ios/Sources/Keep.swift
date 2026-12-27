#if canImport(CryptoKit)
  import CryptoKit
#else
  import Crypto
  import FoundationNetworking
#endif
import Foundation

/// A Keep share link contains a secret. Only the endpoint can become a request URL.
struct Pairing: Equatable, Sendable {
  let endpoint: URL
  let key: Data
  let clip: String?

  var machine: String {
    let port = endpoint.port.map { ":\($0)" } ?? ""
    return (endpoint.host ?? "") + port
  }

  init?(_ input: String) {
    let text = input.trimmingCharacters(in: .whitespacesAndNewlines)
    guard let parts = URLComponents(string: text, encodingInvalidCharacters: false),
      let scheme = parts.scheme?.lowercased(), ["http", "https"].contains(scheme),
      let host = parts.host, !host.isEmpty,
      parts.user == nil, parts.password == nil, parts.query == nil,
      parts.path.isEmpty || parts.path == "/",
      (1...65535).contains(parts.port ?? 80),
      scheme == "https" || Self.isLocal(host.lowercased()),
      let fragment = parts.percentEncodedFragment
    else { return nil }
    let fields = fragment.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
    let hex = fields[0]
    guard hex.utf8.count == 64,
      hex.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) })
    else { return nil }
    var bytes = Data()
    var digits = hex[...]
    while !digits.isEmpty {
      guard let byte = UInt8(digits.prefix(2), radix: 16) else { return nil }
      bytes.append(byte)
      digits = digits.dropFirst(2)
    }
    if fields.count > 1 {
      guard let name = fields[1].removingPercentEncoding, name.hasSuffix(".cast"),
        !name.contains("/"), !name.contains("\\"),
        name.rangeOfCharacter(from: .controlCharacters) == nil
      else { return nil }
      clip = name
    } else {
      clip = nil
    }
    var target = URLComponents()
    target.scheme = scheme
    target.host = host
    target.port = parts.port
    target.path = "/call"
    guard let url = target.url else { return nil }
    endpoint = url
    key = bytes
  }

  private static func isLocal(_ host: String) -> Bool {
    if host == "localhost" || host.hasSuffix(".local") || host == "[::1]" { return true }
    let fields = host.split(separator: ".", omittingEmptySubsequences: false)
    let bytes = fields.compactMap { UInt8($0) }
    guard fields.count == 4, bytes.count == 4, bytes.map(String.init).joined(separator: ".") == host
    else { return false }
    return bytes[0] == 10 || bytes[0] == 127 || (bytes[0] == 192 && bytes[1] == 168)
      || (bytes[0] == 172 && (16...31).contains(bytes[1])) || (bytes[0] == 169 && bytes[1] == 254)
  }
}

struct Session: Codable, Identifiable, Equatable {
  let name: String
  let state: String
  var prompt: String?
  var said: String?
  var id: String { name }
}

// Widget links can request a review. They never authorize input by themselves.
struct PromptReview: Identifiable {
  let name: String
  let prompt: String
  let choice: String
  var id: String { name + ":" + prompt + ":" + choice }

  init?(_ url: URL) {
    let fields = url.pathComponents
    guard url.scheme == "bloodterminal", url.host == "prompt", fields.count == 4,
      ["allow", "deny"].contains(fields[3]), !fields[2].isEmpty
    else { return nil }
    name = fields[1]
    prompt = fields[2]
    choice = fields[3]
  }

  func matches(_ sessions: [Session]) -> Bool {
    sessions.contains { $0.name == name && $0.state == "blocked" && $0.prompt == prompt }
  }
}

struct Changes {
  private var previous: [String: String] = [:]

  mutating func notices(for sessions: [Session]) -> [String] {
    var result: [String] = []
    var next: [String: String] = [:]
    for session in sessions {
      next[session.name] = session.state
      guard previous[session.name] != session.state else { continue }
      switch session.state {
      case "blocked": result.append("\(session.name) needs you")
      case "done" where !previous.isEmpty: result.append("\(session.name) finished")
      case "error" where !previous.isEmpty: result.append("\(session.name) stopped")
      default: break
      }
    }
    previous = next
    return result
  }
}

enum KeepError: Error {
  case rejected, unavailable, tooLong, invalidReply
}

private final class NoRedirects: NSObject, URLSessionTaskDelegate {
  func urlSession(
    _ session: URLSession, task: URLSessionTask,
    willPerformHTTPRedirection response: HTTPURLResponse,
    newRequest request: URLRequest
  ) async -> URLRequest? { nil }
}

/// Matches tools/keep/serve.blood. Each answer is authenticated against the
/// nonce of its own request. A failed write is never retried by the app.
final class Keep: Sendable {
  let pairing: Pairing
  private let transport: URLSession

  init(_ pairing: Pairing) {
    self.pairing = pairing
    let config = URLSessionConfiguration.ephemeral
    config.httpCookieStorage = nil
    config.urlCredentialStorage = nil
    config.urlCache = nil
    config.timeoutIntervalForRequest = 8
    transport = URLSession(configuration: config, delegate: NoRedirects(), delegateQueue: nil)
  }

  func close() { transport.invalidateAndCancel() }

  func sessions() async throws -> [Session] {
    let text = try await call("sessions")
    return try JSONDecoder().decode([Session].self, from: Data(text.utf8))
  }

  func clips() async throws -> [String] {
    let text = try await call("clips")
    return try JSONDecoder().decode([String].self, from: Data(text.utf8))
  }

  static func singleLine(_ text: String) -> String {
    text.components(separatedBy: .controlCharacters.union(.newlines))
      .filter { !$0.isEmpty }.joined(separator: " ")
  }

  private struct Question: Encodable {
    let op: String
    let name: String
    let data: String
    let at: Int64
  }
  private struct Answer: Decodable {
    let ok: Bool
    let text: String
  }

  @discardableResult
  func call(_ op: String, _ name: String = "", _ data: String = "") async throws -> String {
    let question = Question(
      op: op, name: name, data: data,
      at: Int64(Date().timeIntervalSince1970 * 1000))
    let plaintext = try JSONEncoder().encode(question)
    let key = SymmetricKey(data: pairing.key)
    let sealed = try AES.GCM.seal(plaintext, using: key, authenticating: Data("keep-ask".utf8))
    guard let body = sealed.combined?.base64EncodedData(), body.count < 63_000 else {
      throw KeepError.tooLong
    }
    var request = URLRequest(url: pairing.endpoint)
    request.httpMethod = "POST"
    request.setValue("text/plain", forHTTPHeaderField: "Content-Type")
    request.httpBody = body
    let (reply, response) = try await transport.data(for: request)
    guard let http = response as? HTTPURLResponse, response.url == pairing.endpoint else {
      throw KeepError.invalidReply
    }
    if http.statusCode == 401 { throw KeepError.rejected }
    guard http.statusCode == 200, let bytes = Data(base64Encoded: reply) else {
      throw KeepError.unavailable
    }
    let aad = Data("keep-answer \(Data(sealed.nonce).base64EncodedString())".utf8)
    let answer = try AES.GCM.open(
      AES.GCM.SealedBox(combined: bytes), using: key, authenticating: aad)
    let result = try JSONDecoder().decode(Answer.self, from: answer)
    guard result.ok else { throw KeepError.unavailable }
    return result.text
  }
}
