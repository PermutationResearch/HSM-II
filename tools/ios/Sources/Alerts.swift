import ActivityKit
import UIKit
import UserNotifications

extension Data {
  fileprivate var hex: String { map { String(format: "%02x", $0) }.joined() }
}

@MainActor
final class Alerts: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate {
  private static let settings = UserDefaults.standard
  private static var tokenWatcher: Task<Void, Never>?
  private static var startWatcher: Task<Void, Never>?
  private static var activityWatcher: Task<Void, Never>?
  private static var installation: String {
    if let id = settings.string(forKey: "installation") { return id }
    let id = UUID().uuidString
    settings.set(id, forKey: "installation")
    return id
  }

  func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil
  ) -> Bool {
    let center = UNUserNotificationCenter.current()
    center.delegate = self
    let actions = ["Allow", "Deny"].map {
      UNNotificationAction(
        identifier: $0.lowercased(), title: $0, options: [.authenticationRequired])
    }
    center.setNotificationCategories([
      UNNotificationCategory(identifier: "KEEP_PROMPT", actions: actions, intentIdentifiers: [])
    ])
    if Self.settings.bool(forKey: "sessionAlerts") {
      application.registerForRemoteNotifications()
      Self.observeActivities()
    }
    return true
  }

  func application(
    _ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data
  ) {
    guard Self.settings.bool(forKey: "sessionAlerts"), let pairing = try? PairStore.read() else {
      return
    }
    let client = Keep(pairing)
    let id = Self.installation
    Task {
      defer { client.close() }
      let data = try AlertSettings.saved.registration(platform: "ios", token: token.hex)
      try await client.call("mobile-register", id, data)
    }
  }

  nonisolated func userNotificationCenter(
    _ center: UNUserNotificationCenter, willPresent notification: UNNotification
  ) async -> UNNotificationPresentationOptions {
    // Foreground waits are timed locally. Suppress the immediate APNs copy.
    notification.request.trigger is UNPushNotificationTrigger ? [] : [.banner, .sound]
  }

  nonisolated func userNotificationCenter(
    _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
  ) async {
    let info = response.notification.request.content.userInfo
    let choice = response.actionIdentifier
    guard ["allow", "deny"].contains(choice), let name = info["name"] as? String,
      let prompt = info["prompt"] as? String, !prompt.isEmpty,
      let id = info["installation"] as? String
    else { return }
    await Self.answer(id, name, prompt, choice)
  }

  private static func answer(_ id: String, _ name: String, _ prompt: String, _ choice: String) async
  {
    guard settings.bool(forKey: "sessionAlerts"), id == installation,
      let pairing = try? PairStore.read()
    else { return }
    let client = Keep(pairing)
    defer { client.close() }
    do {
      try await client.call("decide", name, choice + ":" + prompt)
    } catch {
      let content = UNMutableNotificationContent()
      content.body = "Reply unconfirmed. Open Blood Terminal to check the prompt."
      try? await UNUserNotificationCenter.current().add(
        UNNotificationRequest(identifier: "unconfirmed", content: content, trigger: nil))
    }
  }

  // APNs may launch the app in the background while the device is locked.
  // Keep the pairing protected and resume token registration when it can be read.
  func applicationProtectedDataDidBecomeAvailable(_ application: UIApplication) {
    if Self.settings.bool(forKey: "sessionAlerts") {
      application.registerForRemoteNotifications()
      if let activity = Activity<KeepActivity>.activities.first { Self.observe(activity) }
    }
  }

  static func observeActivities() {
    guard #available(iOS 17.2, *), activityWatcher == nil else { return }
    activityWatcher = Task {
      for await activity in Activity<KeepActivity>.activityUpdates {
        guard !Task.isCancelled else { return }
        observe(activity)
      }
    }
    if let current = Activity<KeepActivity>.activities.first { observe(current) }
    startWatcher = Task {
      for await token in Activity<KeepActivity>.pushToStartTokenUpdates {
        guard !Task.isCancelled else { return }
        if UIApplication.shared.applicationState == .background {
          await registerActivity(token, start: true)
        }
      }
    }
  }

  private static func observe(_ activity: Activity<KeepActivity>) {
    tokenWatcher?.cancel()
    tokenWatcher = Task {
      if let token = activity.pushToken { await registerActivity(token, start: false) }
      for await token in activity.pushTokenUpdates {
        guard !Task.isCancelled else { return }
        await registerActivity(token, start: false)
      }
    }
  }

  private static func registerActivity(_ token: Data, start: Bool) async {
    let prefs = AlertSettings.saved
    guard settings.bool(forKey: "sessionAlerts"), prefs.live, prefs.attention || prefs.finished,
      UIApplication.shared.applicationState != .active, !Task.isCancelled,
      let pairing = try? PairStore.read() else { return }
    let client = Keep(pairing)
    defer { client.close() }
    let platform = start ? "ios-start" : "ios-live"
    let id = installation + (start ? "-start" : "-live")
    guard let data = try? prefs.registration(platform: platform, token: token.hex) else { return }
    _ = try? await client.call("mobile-register", id, data)
  }

  static func endLive(_ client: Keep) async {
    tokenWatcher?.cancel()
    tokenWatcher = nil
    for activity in Activity<KeepActivity>.activities {
      await activity.end(nil, dismissalPolicy: .immediate)
    }
    guard let id = settings.string(forKey: "installation") else { return }
    _ = try? await client.call("mobile-register", id + "-start", "ios-start:-")
    _ = try? await client.call("mobile-register", id + "-live", "ios-live:-")
  }

  static func enableRemoteStart() {
    guard #available(iOS 17.2, *), ActivityAuthorizationInfo().areActivitiesEnabled,
      let token = Activity<KeepActivity>.pushToStartToken else { return }
    let app = UIApplication.shared
    let background = app.beginBackgroundTask(withName: "Register Live Activity")
    Task {
      defer { if background != .invalid { app.endBackgroundTask(background) } }
      await registerActivity(token, start: true)
    }
  }

  static func startLive(_ sessions: [Session]) {
    let settings = AlertSettings.saved
    guard settings.live, settings.attention || settings.finished, !settings.near(sessions),
      sessions.contains(where: { $0.state == "working" || $0.state == "blocked" })
    else { return }
    guard ActivityAuthorizationInfo().areActivitiesEnabled else { return }
    let waiting = sessions.first {
      settings.attention && $0.state == "blocked" && $0.prompt?.isEmpty == false
    }
    let value = KeepActivity.ContentState(
      total: sessions.count, blocked: sessions.filter { $0.state == "blocked" }.count,
      name: waiting?.name, prompt: waiting?.prompt)
    let content = ActivityContent(state: value, staleDate: Date().addingTimeInterval(120))
    let activity: Activity<KeepActivity>
    guard Activity<KeepActivity>.activities.isEmpty else { return }
    do {
      activity = try Activity.request(
        attributes: KeepActivity(), content: content, pushType: .token)
    } catch {
      _ = try? Activity.request(attributes: KeepActivity(), content: content, pushType: nil)
      return
    }
    observe(activity)
  }

  static func stop(_ client: Keep) async {
    settings.set(false, forKey: "sessionAlerts")
    startWatcher?.cancel()
    startWatcher = nil
    activityWatcher?.cancel()
    activityWatcher = nil
    UIApplication.shared.unregisterForRemoteNotifications()
    await endLive(client)
    UNUserNotificationCenter.current().removeAllDeliveredNotifications()
    let id = installation
    settings.removeObject(forKey: "installation")
    _ = try? await client.call("mobile-register", id, "ios:-")
  }
}
