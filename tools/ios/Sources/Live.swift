import ActivityKit

struct KeepActivity: ActivityAttributes {
  struct ContentState: Codable, Hashable {
    let total: Int
    let blocked: Int
    let name: String?
    let prompt: String?
  }
}
