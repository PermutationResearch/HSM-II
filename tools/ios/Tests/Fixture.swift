import Foundation

struct Fixture {
  static func main() async throws {
    let key = String(repeating: "ab", count: 32)
    let local = "http://10.0.0.5:8477"
    let pairing = Pairing("\(local)/#\(key):example.cast")
    precondition(pairing?.machine == "10.0.0.5:8477")
    precondition(pairing?.endpoint.absoluteString == "\(local)/call")
    precondition(pairing?.key == Data(repeating: 0xab, count: 32))
    precondition(pairing?.clip == "example.cast")
    precondition(Pairing("http://studio.local/#\(key)") != nil)
    precondition(Pairing("https://terminal.example/#\(key)") != nil)
    for bad in [
      "\(local)/#\(key)a", "\(local)/#\(key.dropLast())", "\(local)/#\(key):../x.cast",
      "http://10.0.0.5.evil.example/#\(key)", "http://10.0.0.5@10.0.0.7/#\(key)",
      "http://203.0.113.1/#\(key)", "\(local)/?key=#\(key)", "\(local)/other#\(key)",
      "file:///tmp/#\(key)", "http://10.0.0.5:84770/#\(key)",
    ] {
      precondition(Pairing(bad) == nil)
    }
    precondition(Keep.singleLine("first\r\nsecond\u{1b}[A") == "first second [A")
    let review = PromptReview(URL(string: "bloodterminal://prompt/task/123/deny")!)
    precondition(review?.matches([Session(name: "task", state: "blocked", prompt: "123")]) == true)
    precondition(review?.matches([Session(name: "task", state: "blocked", prompt: "124")]) == false)
    precondition(PromptReview(URL(string: "bloodterminal://prompt/task/123/type")!) == nil)
    var changes = Changes()
    let blocked = Session(name: "build", state: "blocked")
    let done = Session(name: "build", state: "done")
    precondition(changes.notices(for: [done]).isEmpty)
    precondition(changes.notices(for: [blocked]) == ["build needs you"])
    precondition(changes.notices(for: [blocked]).isEmpty)
    precondition(changes.notices(for: [done]) == ["build finished"])
    var frame = Screen()
    frame.write("\u{1b}[2J\u{1b}[H$ \u{1b}[31mred\u{1b}[m\u{1b}[2;3Hgo")
    precondition(frame.runs.map(\.text).joined() == "$ red\n  go")
    precondition(frame.runs.first(where: { $0.text == "red" })?.style.ink == 1)
    var recording = try Recording("{\"version\":2}\n[0,\"o\",\"ok\"]\n[0.5,\"o\",\"!\"]")
    precondition(recording.frame(at: 0).runs.first?.text == "ok")
    precondition(recording.frame(at: 1).runs.first?.text == "ok!")
    print("Passed pairing, endpoint, input, notification, screen and clip fixtures")

    if CommandLine.arguments.contains("--live") {
      guard let raw = readLine(), let link = Pairing(raw), link.endpoint.host == "127.0.0.1"
      else { throw KeepError.invalidReply }
      let client = Keep(link)
      defer { client.close() }
      let sessions = try await client.sessions()
      guard let prompt = sessions.first(where: { $0.name == "ios" })?.prompt,
        !prompt.isEmpty
      else { throw KeepError.invalidReply }
      try await client.call("mobile-register", "fixture", "ios:abcd")
      try await client.call("mobile-register", "fixture", "ios:-")
      try await client.call("decide", "ios", "allow:" + prompt)
      let clips = try await client.clips()
      precondition(clips.contains("demo.cast"))
      let clip = try await client.call("clip", "demo.cast")
      precondition(clip.contains("Clip fixture"))
      try await client.call("type", "ios", "pairing works")
      let pending = try await client.call("screen", "ios")
      precondition(!pending.contains("confirmed"))
      try await client.call("press", "ios", "enter")
      for _ in 0..<30 {
        let screen = try await client.call("screen", "ios")
        if screen.contains("decided-y") && screen.contains("confirmed pairing works") {
          print(
            "Passed real Keep sessions, registration, approvals, clips, type, press and screen on loopback"
          )
          return
        }
        try await Task.sleep(for: .milliseconds(100))
      }
      throw KeepError.unavailable
    }
  }
}

try await Fixture.main()
