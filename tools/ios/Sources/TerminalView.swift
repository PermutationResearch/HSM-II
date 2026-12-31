import SwiftUI
import UserNotifications

private enum Target: Equatable {
  case session(String)
  case clip(String)

  var name: String {
    switch self {
    case .session(let name), .clip(let name): name
    }
  }
}

struct TerminalView: View {
  let client: Keep
  let disconnect: () -> Void
  @Binding var review: PromptReview?

  @Environment(\.scenePhase) private var phase
  @AppStorage("sessionAlerts") private var alerts = false
  @State private var sessions: [Session] = []
  @State private var clips: [String] = []
  @State private var changes = Changes()
  @State private var alertSettings = AlertSettings.saved
  @State private var preferences = false
  @State private var target: Target?
  @State private var display = AttributedString()
  @State private var drafts = SessionDrafts()
  @State private var transcript: ChatTranscript?
  @State private var sending = false
  @State private var confirming = false
  @State private var loading = true
  @State private var problem = ""
  @State private var notice = ""
  @State private var revision = 0
  @State private var linked = false

  var body: some View {
    VStack(spacing: 0) {
      if !sessions.isEmpty || !clips.isEmpty { switcher }
      if !problem.isEmpty {
        HStack {
          Label(problem, systemImage: "wifi.exclamationmark")
          Spacer()
          Button("Retry") { revision += 1 }
        }
        .font(.callout).padding().background(.orange.opacity(0.16))
      }
      if !notice.isEmpty {
        Button {
          notice = ""
        } label: {
          HStack {
            Label(notice, systemImage: "bell.fill")
            Spacer()
            Image(systemName: "xmark")
          }.padding(.horizontal).padding(.vertical, 8)
        }.accessibilityHint("Dismiss notification")
      }
      if loading {
        ProgressView("Connecting…").frame(maxWidth: .infinity, maxHeight: .infinity)
      } else if let target {
        if let transcript {
          ChatView(transcript: transcript).id(target.name)
        } else {
          ConsoleOutput(display: display)
        }
        if case .session(let name) = target {
          if let session = sessions.first(where: { $0.name == name && $0.state == "blocked" }),
            let prompt = session.prompt, !prompt.isEmpty
          {
            HStack {
              Text(session.said.flatMap { $0.isEmpty ? nil : $0 } ?? "Waiting for input")
                .lineLimit(2).font(.callout)
              Spacer()
              ForEach(["Allow", "Deny"], id: \.self) { choice in
                Button(choice) {
                  sending = true
                  Task { await send("decide", name, choice.lowercased() + ":" + prompt) }
                }.buttonStyle(.bordered)
              }
            }
            .disabled(sending || !problem.isEmpty)
            .padding(.horizontal)
          }
          KeyboardBar(input: $drafts[name], chat: transcript != nil, session: name) { op, text in
            guard !sending else { return }
            sending = true
            Task { await send(op, name, text) }
          }
          .id(name)
          .disabled(sending || !problem.isEmpty)
        } else {
          Button("Replay", systemImage: "arrow.counterclockwise") { revision += 1 }
            .buttonStyle(.bordered).padding(8)
        }
      } else {
        ContentUnavailableView(
          "No sessions", systemImage: "terminal",
          description: Text("Start a session on your computer. It will appear here."))
      }
    }
    .navigationTitle(client.pairing.machine)
    .navigationBarTitleDisplayMode(.inline)
    .toolbar {
      ToolbarItem(placement: .topBarLeading) {
        Button("Disconnect", systemImage: "xmark.circle") { confirming = true }
      }
      ToolbarItemGroup(placement: .topBarTrailing) {
        Button("Session alerts", systemImage: alerts ? "bell.fill" : "bell") { preferences = true }
        ShareLink(item: String(display.characters)).disabled(display.characters.isEmpty)
      }
    }
    .confirmationDialog(
      "Remove the saved link?", isPresented: $confirming, titleVisibility: .visible
    ) {
      Button("Disconnect and forget", role: .destructive) {
        Task {
          if alerts { await toggleAlerts() }
          disconnect()
        }
      }
    } message: {
      Text("Sessions will keep running on your computer.")
    }
    .alert(item: $review) { item in
      Alert(
        title: Text("\(item.choice.capitalized) input for \(item.name)?"),
        message: Text("The computer will reject an expired prompt."),
        primaryButton: .default(Text(item.choice.capitalized)) {
          Task { await confirm(item) }
        },
        secondaryButton: .cancel())
    }
    .sheet(
      isPresented: $preferences,
      onDismiss: {
        AlertSettings.saved = alertSettings
        changes = Changes()
        if alerts { UIApplication.shared.registerForRemoteNotifications() }
      }
    ) {
      NavigationStack {
        Form {
          if let id = client.pairing.deviceID {
            LabeledContent("Device ID", value: id).textSelection(.enabled)
          }
          Button(alerts ? "Mute session alerts" : "Enable session alerts") {
            Task { await toggleAlerts() }
          }
          Section {
            Toggle("Needs attention", isOn: $alertSettings.attention)
            Toggle("Turn finished", isOn: $alertSettings.finished)
            Toggle("Live Activity", isOn: $alertSettings.live)
          }.disabled(!alerts)
          Section("Timing") {
            seconds("Wait while viewing", $alertSettings.delay)
            seconds("Quiet after computer input", $alertSettings.away)
            seconds("Keep activity after work", $alertSettings.linger)
          }.disabled(!alerts)
        }
        .navigationTitle("Session alerts")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { Button("Done") { preferences = false } }
      }
    }
    .onReceive(
      NotificationCenter.default.publisher(for: UIApplication.willResignActiveNotification)
    ) { _ in
      if alerts { Alerts.startLive(sessions) }
    }
    .task(id: revision) { await poll() }
    .onChange(of: phase) {
      revision += 1
      if phase == .active { Task { await Alerts.endLive(client) } }
      if alerts && phase == .background { Alerts.enableRemoteStart() }
    }
  }

  private func seconds(_ title: String, _ value: Binding<Int>) -> some View {
    Picker(title, selection: value) {
      ForEach([0, 15, 30, 60, 120, 180, 300], id: \.self) { seconds in
        Text(seconds == 0 ? "Immediately" : "\(seconds) seconds").tag(seconds)
      }
    }
  }

  private func confirm(_ item: PromptReview) async {
    guard !sending else { return }
    sending = true
    guard let list = try? await client.sessions(), item.matches(list) else {
      notice = "Could not verify this prompt. Check the current session."
      sending = false
      return
    }
    select(.session(item.name))
    await send("decide", item.name, item.choice + ":" + item.prompt)
  }

  private var switcher: some View {
    ScrollView(.horizontal) {
      HStack {
        ForEach(sessions) { session in
          let label = session.state.isEmpty ? session.name : "\(session.name) · \(session.state)"
          tab(.session(session.name), label: label, icon: "terminal")
        }
        ForEach(clips, id: \.self) { name in
          tab(.clip(name), label: name, icon: "play.fill")
        }
      }.padding(.horizontal).padding(.vertical, 8)
    }
    .scrollIndicators(.hidden).disabled(sending)
  }

  private func tab(_ destination: Target, label: String, icon: String) -> some View {
    Button {
      select(destination)
    } label: {
      Label(label, systemImage: icon)
        .font(.callout.weight(.medium)).padding(.horizontal, 12).frame(minHeight: 44)
        .foregroundStyle(destination == target ? Color.black : .primary)
        .background(
          destination == target ? Color.mint : Color.secondary.opacity(0.17), in: Capsule())
    }
    .accessibilityAddTraits(destination == target ? .isSelected : [])
  }

  private func select(_ selection: Target?) {
    guard target != selection else { return }
    transcript = nil
    display = AttributedString()
    target = selection
    revision += 1
  }

  private func toggleAlerts() async {
    if alerts {
      alerts = false
      await Alerts.stop(client)
      notice = ""
      return
    }
    alerts =
      (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]))
      == true
    if alerts {
      UIApplication.shared.registerForRemoteNotifications()
      Alerts.observeActivities()
    } else {
      notice = "Allow notifications in Settings."
    }
  }

  private func announce(_ messages: [String]) async {
    guard alerts, !messages.isEmpty else { return }
    notice = messages.joined(separator: " · ")
    let content = UNMutableNotificationContent()
    content.title = "Blood Chat"
    content.body = notice
    content.sound = .default
    try? await UNUserNotificationCenter.current().add(
      UNNotificationRequest(identifier: "sessions", content: content, trigger: nil))
  }

  private func poll() async {
    guard phase == .active else { return }
    var playing: Recording?
    var started = Date()
    var last = ""
    while !Task.isCancelled {
      do {
        let list = try await client.sessions()
        let recordings = try await client.clips()
        try Task.checkCancellation()
        sessions = list
        clips = recordings
        loading = false
        problem = ""
        let messages = changes.notices(for: list, settings: alertSettings)
        await announce(messages)
        try Task.checkCancellation()
        if !linked {
          linked = true
          if let name = client.pairing.clip, recordings.contains(name) {
            select(.clip(name))
            return
          }
        }
        switch target {
        case .session(let name) where list.contains(where: { $0.name == name }):
          let text = try await client.call("screen", name, ChatTranscript.format)
          try Task.checkCancellation()
          if text != last || display.characters.isEmpty {
            transcript = ChatTranscript(text)
            if let transcript {
              display = AttributedString(transcript.plainText)
            } else {
              var screen = Screen()
              screen.write(text)
              display = screen.attributed
            }
            last = text
          }
        case .clip(let name) where recordings.contains(name):
          if playing == nil {
            let cast = try await client.call("clip", name)
            try Task.checkCancellation()
            playing = try Recording(cast)
            started = Date()
          }
          if let screen = playing?.frame(at: Date().timeIntervalSince(started)) {
            display = screen.attributed
          }
        default:
          if target != nil || !list.isEmpty {
            select(list.first.map { .session($0.name) })
            return
          }
        }
        try await Task.sleep(for: .milliseconds(700))
      } catch {
        if Task.isCancelled { return }
        loading = false
        problem =
          error as? KeepError == .rejected ? "Check the link and both clocks." : "Connection lost."
        return
      }
    }
  }

  private func send(_ op: String, _ name: String, _ text: String) async {
    defer { sending = false }
    do {
      try await client.call(op, name, text)
      if op == "type" { drafts.acknowledge(text, for: name) }
      revision += 1
    } catch KeepError.tooLong {
      notice = "Send a shorter line."
    } catch {
      problem = "Input unconfirmed. Refresh the screen before sending again."
    }
  }
}

private struct KeyboardBar: View {
  @Binding var input: String
  let chat: Bool
  let session: String
  @State private var confirmEnter = false
  let send: (String, String) -> Void
  private let keys = [
    "enter", "esc", "tab", "ctrl-c", "up", "down", "left", "right", "backspace", "page-up",
    "page-down",
  ]

  var body: some View {
    VStack(spacing: 6) {
      HStack {
        TextField(chat ? "Message omp" : "Type or paste text", text: $input)
          .accessibilityIdentifier("session-composer")
          .font(chat ? .body : .system(.body, design: .monospaced))
          .autocorrectionDisabled().textInputAutocapitalization(.never)
          .textFieldStyle(.roundedBorder)
          .submitLabel(.done).onSubmit(typeLine)
          .accessibilityHint("Type into the remote editor. Use Enter separately to submit.")
        Button("Type", action: typeLine).buttonStyle(.borderedProminent)
          .disabled(Keep.singleLine(input).isEmpty)
          .accessibilityHint("Types text without pressing Enter")
      }.padding(.horizontal)
      ScrollView(.horizontal) {
        HStack {
          ForEach(keys, id: \.self) { key in
            Button(key) {
              if chat && key == "enter" { confirmEnter = true }
              else { send("press", key) }
            }
              .buttonStyle(.bordered).controlSize(.large)
              .disabled(key == "enter" && !input.isEmpty)
          }
        }.padding(.horizontal)
      }.scrollIndicators(.hidden)
    }.padding(.vertical, 8)
    .confirmationDialog("Send Enter to \(session)?", isPresented: $confirmEnter, titleVisibility: .visible) {
      Button("Send Enter") { send("press", "enter") }
      Button("Cancel", role: .cancel) {}
    } message: {
      Text("This submits the entire editor on your Mac, including any text already there. Unsent desktop text is hidden on this phone.")
    }
  }

  private func typeLine() {
    let line = Keep.singleLine(input)
    if !line.isEmpty { send("type", line) }
  }
}

private struct ConsoleOutput: View {
  let display: AttributedString
  var body: some View {
    ScrollView([.vertical, .horizontal]) {
      Text(display).font(.system(.callout, design: .monospaced))
        .textSelection(.enabled).fixedSize().padding(12)
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    .background(Color(white: 0.07))
    .scrollDismissesKeyboard(.interactively)
  }
}

extension Screen {
  fileprivate var attributed: AttributedString {
    var result = AttributedString()
    for run in runs {
      var text = AttributedString(run.text)
      let fg = tone(run.style.ink) ?? Color(white: 0.9)
      let bg = tone(run.style.paper) ?? Color(white: 0.07)
      text.foregroundColor = run.style.reversed ? bg : fg
      text.backgroundColor = run.style.reversed ? fg : bg
      if run.style.bold { text.inlinePresentationIntent = .stronglyEmphasized }
      result += text
    }
    return result
  }

  fileprivate func tone(_ index: Int?) -> Color? {
    guard let index else { return nil }
    let palette = [
      0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5,
      0x666666, 0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff,
    ]
    if index >= 232 && index <= 255 { return Color(white: Double(8 + (index - 232) * 10) / 255) }
    if index >= 16 && index < 232 {
      let n = index - 16
      let levels = [0.0, 95, 135, 175, 215, 255].map { $0 / 255 }
      return Color(red: levels[n / 36], green: levels[(n / 6) % 6], blue: levels[n % 6])
    }
    let rgb = index < 16 ? palette[index] : index
    return Color(
      red: Double(rgb >> 16 & 255) / 255, green: Double(rgb >> 8 & 255) / 255,
      blue: Double(rgb & 255) / 255)
  }
}

#if DEBUG
  #Preview("Screen") {
    ConsoleOutput(display: AttributedString("$ swift --version\nSwift version 6"))
  }
#endif
