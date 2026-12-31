import Foundation

#if canImport(CryptoKit)
  import CryptoKit
#else
  import Crypto
  import FoundationNetworking
#endif

/// A Keep share link contains a secret. Only the endpoint can become a request URL.
struct Pairing: Equatable, Sendable {
  let endpoint: URL
  let routes: [URL]
  let key: Data
  let invitation: Bool
  let deviceID: String?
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
    let addresses = fragment.hasPrefix("pair-")
      ? fragment.split(separator: ",", omittingEmptySubsequences: false) : [fragment[...]]
    guard addresses.count <= 3 else { return nil }
    let fields = addresses[0].split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
    let credential = fields[0].split(separator: "~", omittingEmptySubsequences: false)
    guard credential.count <= 2 else { return nil }
    invitation = credential[0].hasPrefix("pair-")
    if invitation && (fields.count != 1 || credential.count != 1) { return nil }
    if credential.count == 2 {
      let id = credential[1]
      guard id.utf8.count == 16,
        id.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) })
      else { return nil }
      deviceID = String(id)
    } else {
      deviceID = nil
    }
    let hex = invitation ? credential[0].dropFirst(5) : credential[0]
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
    target.path = invitation ? "/pair" : "/call" + (deviceID.map { "/" + $0 } ?? "")
    guard let url = target.url else { return nil }
    endpoint = url
    var choices = [url]
    for field in addresses.dropFirst() {
      let other = String(field)
      guard other.utf8.allSatisfy({ (48...57).contains($0) || $0 == 46 }),
        Self.isLocal(other)
      else { return nil }
      target.host = other
      guard let alternate = target.url else { return nil }
      if !choices.contains(alternate) { choices.append(alternate) }
    }
    routes = choices
    key = bytes
  }

  /// Only the issued address may be stored. Invitations expire after the first use.
  func redeem() async throws -> String {
    guard invitation else { throw KeepError.invalidReply }
    let client = Keep(self)
    defer { client.close() }
    return try await withThrowingTaskGroup(of: String?.self) { group in
      for route in routes {
        group.addTask { try? await self.redeem(client, route) }
      }
      for try await result in group {
        if let result {
          group.cancelAll()
          return result
        }
      }
      throw KeepError.unavailable
    }
  }

  private func redeem(_ client: Keep, _ route: URL) async throws -> String {
    let issued = try await client.exchange("pair", "", "", at: route)
    guard var components = URLComponents(url: route, resolvingAgainstBaseURL: false) else {
      throw KeepError.invalidReply
    }
    components.path = "/"
    components.fragment = issued
    guard let link = components.string, let pair = Pairing(link),
      pair.deviceID != nil, pair.clip == nil
    else { throw KeepError.invalidReply }
    return link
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
  var attached: Bool?
  var desktop_idle_ms: Int?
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

struct AlertSettings: Codable, Equatable {
  var attention = true
  var finished = false
  var live = true
  var delay = 30
  var away = 60
  var linger = 180

  static var saved: Self {
    get {
      guard let data = UserDefaults.standard.data(forKey: "alertSettings"),
        let value = try? JSONDecoder().decode(Self.self, from: data)
      else { return Self() }
      return value
    }
    set { UserDefaults.standard.set(try? JSONEncoder().encode(newValue), forKey: "alertSettings") }
  }

  func near(_ sessions: [Session]) -> Bool {
    sessions.contains { session in
      guard session.attached == true, let age = session.desktop_idle_ms else { return false }
      return age >= 0 && age < away * 1000
    }
  }

  func registration(platform: String, token: String) throws -> String {
    struct Registration: Encodable {
      let platform: String
      let token: String
      let settings: AlertSettings
    }
    let device = Registration(platform: platform, token: token, settings: self)
    return String(decoding: try JSONEncoder().encode(device), as: UTF8.self)
  }
}

struct Changes {
  private struct Status {
    let revision: String
    let since: Date
    var notified: Bool = false
  }

  private var previous: [String: Status] = [:]

  mutating func notices(for sessions: [Session], settings: AlertSettings, now: Date = Date())
    -> [String]
  {
    var result: [String] = []
    var next: [String: Status] = [:]
    let near = settings.near(sessions)
    for session in sessions {
      let revision = session.state + ":" + (session.prompt ?? "")
      var status = Status(revision: revision, since: now)
      if let old = previous[session.name], old.revision == revision { status = old }
      if !status.notified && session.state == "blocked" {
        if settings.attention && !near
          && now.timeIntervalSince(status.since) >= Double(settings.delay)
        {
          result.append("\(session.name) needs you")
          status.notified = true
        }
      } else if !status.notified {
        if settings.finished && !near && previous[session.name] != nil {
          if session.state == "done" { result.append("\(session.name) finished") }
          if session.state == "error" { result.append("\(session.name) stopped") }
        }
        status.notified = true
      }
      next[session.name] = status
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
    try await exchange(op, name, data, at: pairing.endpoint)
  }

  fileprivate func exchange(_ op: String, _ name: String, _ data: String, at route: URL) async throws -> String {
    let question = Question(
      op: op, name: name, data: data,
      at: Int64(Date().timeIntervalSince1970 * 1000))
    let plaintext = try JSONEncoder().encode(question)
    let key = SymmetricKey(data: pairing.key)
    let sealed = try AES.GCM.seal(plaintext, using: key, authenticating: Data("keep-ask".utf8))
    guard let body = sealed.combined?.base64EncodedData(), body.count < 63_000 else {
      throw KeepError.tooLong
    }
    var request = URLRequest(url: route)
    request.httpMethod = "POST"
    request.setValue("text/plain", forHTTPHeaderField: "Content-Type")
    request.httpBody = body
    let (reply, response) = try await transport.data(for: request)
    guard let http = response as? HTTPURLResponse, response.url == route else {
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

/// A negotiated screen response. Only submitted messages are visible here.
/// Never infer authors or actions from terminal output or parsed message text.
struct ChatTranscript: Equatable {
  static let format = "blood-chat/1"
  enum Role: String { case user, reply, tool, error }
  struct Message: Identifiable, Equatable {
    let id: Int
    let role: Role
    let text: String

    var author: String {
      switch role {
      case .user: "You"
      case .reply: "omp"
      case .tool: "Tool"
      case .error: "Error"
      }
    }
  }
  let messages: [Message]

  init?(_ response: String) {
    let prefix = Self.format + "\n"
    guard response.hasPrefix(prefix),
      let rows = try? JSONDecoder().decode([[String]].self, from: Data(response.dropFirst(prefix.count).utf8))
    else { return nil }
    var result: [Message] = []
    for (index, row) in rows.enumerated() {
      guard row.count == 2, let role = Role(rawValue: row[0]) else { return nil }
      result.append(Message(id: index, role: role, text: row[1]))
    }
    messages = result
  }

  var plainText: String {
    messages.map { "\($0.author)  \($0.text)" }.joined(separator: "\n")
  }
}

/// These unsent drafts belong to one paired view, never UserDefaults or Keep.
struct SessionDrafts {
  private var byName: [String: String] = [:]

  subscript(name: String) -> String {
    get { byName[name, default: ""] }
    set { byName[name] = newValue.isEmpty ? nil : newValue }
  }

  mutating func acknowledge(_ text: String, for name: String) {
    if Keep.singleLine(self[name]) == text { self[name] = "" }
  }
}
