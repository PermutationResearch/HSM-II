import AppKit
import CompanyOSDesktopCore
import SwiftUI
import WebKit

@main
struct CompanyOSDesktopApp: App {
  @StateObject private var model = DesktopModel()

  var body: some Scene {
    WindowGroup("Company OS") {
      ContentView().environmentObject(model).onOpenURL { model.open(url: $0) }
    }
    .defaultSize(width: 920, height: 640)
    MenuBarExtra(
      "Company OS",
      systemImage: model.status?.daemon.healthy == true
        ? "checkmark.circle.fill" : "exclamationmark.triangle.fill"
    ) {
      Text(model.managedLabel).font(.headline)
      Text(model.status?.daemon.healthy == true ? "Engine healthy" : "Engine needs repair")
      Divider()
      Button("Open Company OS") { NSApp.activate(ignoringOtherApps: true) }
      Button("Repair") { model.repair() }
      Button("Quit") { NSApp.terminate(nil) }
    }
  }
}

@MainActor
final class DesktopModel: ObservableObject {
  @Published var status: StatusSnapshot?
  @Published var adapters: Set<String> = []
  @Published var workspace: URL?
  @Published var session: HarnessLaunchSnapshot?
  @Published var events: [HarnessEventSnapshot] = []
  @Published var notice = "Checking the local engine…"
  @Published var busy = false
  @Published var provider = "openai"
  @Published var providerSecret = ""
  @Published var previewTab: EmbeddedBrowserTab?
  @Published var imageArtifacts: [StoredProviderImageArtifact] = []
  let client = CompanyOSClient()
  private let artifactStore: ProviderImageArtifactStore?
  var managedLabel: String {
    ProcessInfo.processInfo.environment["COMPANYOS_ORG"].map { "Managed by \($0)" } ?? "Local mode"
  }

  init() {
    artifactStore = try? ProviderImageArtifactStore.defaultStore()
    refresh()
  }

  func refresh() {
    Task {
      do {
        status = try await client.status()
        adapters = try await client.adapters()
        notice = status?.daemon.healthy == true ? "Ready" : "Repair required"
      } catch { notice = error.localizedDescription }
    }
  }

  func repair() {
    busy = true
    Task {
      defer { busy = false }
      do {
        notice = try await client.repair()
        refresh()
      } catch { notice = error.localizedDescription }
    }
  }

  func chooseWorkspace() {
    let panel = NSOpenPanel()
    panel.canChooseDirectories = true
    panel.canChooseFiles = false
    panel.allowsMultipleSelection = false
    if panel.runModal() == .OK { workspace = panel.url }
  }

  func connect(_ adapterID: String) {
    guard let workspace else {
      notice = "Choose a workspace first."
      return
    }
    busy = true
    Task {
      defer { busy = false }
      do {
        session = try await client.launch(adapterID: adapterID, workspace: workspace)
        notice = "\(adapterID) connected"
        pollEvents()
      } catch { notice = error.localizedDescription }
    }
  }

  func control(_ action: String) {
    guard let session else { return }
    Task {
      do {
        _ = try await client.control(action, sessionID: session.sessionID)
        notice = "Session \(action)d"
      } catch { notice = error.localizedDescription }
    }
  }

  func pollEvents() {
    guard let session else { return }
    Task {
      do {
        events = try await client.events(sessionID: session.sessionID)
        ingestProviderImages(from: events)
      } catch {
        notice = error.localizedDescription
      }
      try? await Task.sleep(for: .milliseconds(500))
      if self.session?.sessionID == session.sessionID { pollEvents() }
    }
  }

  func openConsolePreview() {
    guard let tab = DesktopPreviewPolicy.consoleTab() else {
      notice = "Set COMPANYOS_CONSOLE_URL to a valid local HTTP or HTTPS Console origin."
      return
    }
    previewTab = tab
    notice = "Console preview opened. Its cookies stay inside this WebKit session."
  }

  func ingestProviderImages(from events: [HarnessEventSnapshot]) {
    guard let artifactStore else {
      notice = "Could not prepare private provider-image storage."
      return
    }
    var known = Set(imageArtifacts.map(\.id))
    for event in events {
      guard let payload = ProviderImageArtifactPayload.fromDeclaredSessionEvent(event) else { continue }
      do {
        let artifact = try artifactStore.ingest(payload)
        if known.insert(artifact.id).inserted { imageArtifacts.insert(artifact, at: 0) }
      } catch {
        notice = "Provider image artifact was refused: \(error.localizedDescription)"
      }
    }
  }

  func open(url: URL) {
    guard url.scheme == "companyos", url.host == "connect",
      let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
      let harness = components.queryItems?.first(where: { $0.name == "harness" })?.value
    else { return }
    connect(harness)
  }

  func saveProviderSecret() {
    guard !providerSecret.isEmpty else {
      notice = "Enter a credential first."
      return
    }
    do {
      try CompanyOSKeychain.store(
        account: provider == "anthropic" ? "anthropic-api-key" : "openai-api-key",
        secret: Data(providerSecret.utf8))
      providerSecret = ""
      notice = "Credential stored in macOS Keychain."
    } catch { notice = error.localizedDescription }
  }
}

struct ContentView: View {
  @EnvironmentObject var model: DesktopModel

  var body: some View {
    NavigationSplitView {
      List {
        Label("Get Started", systemImage: "sparkles")
        Label("Sessions", systemImage: "terminal")
        Label("Telemetry", systemImage: "waveform.path.ecg")
      }
      .navigationTitle("Company OS")
    } detail: {
      if let tab = model.previewTab {
        embeddedPreview(tab)
      } else {
        ScrollView {
          VStack(alignment: .leading, spacing: 22) {
            header
            health
            workspace
            harnesses
            provider
            consolePreview
            if model.session != nil { session }
            if !model.imageArtifacts.isEmpty { providerImages }
            Text(model.notice).font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
          }.padding(28).frame(maxWidth: 760, alignment: .leading)
        }.background(.ultraThinMaterial)
      }
    }
  }

  private var header: some View {
    VStack(alignment: .leading, spacing: 6) {
      Text("Your coding harnesses, one calm control window").font(.largeTitle.weight(.semibold))
        .tracking(-0.5)
      Text(model.managedLabel + " · Work stays local unless the visible policy says otherwise.")
        .foregroundStyle(.secondary)
    }
  }

  private var health: some View {
    GroupBox("Device health") {
      HStack(spacing: 18) {
        chip(
          "Engine", model.status?.daemon.healthy == true ? "Healthy" : "Offline",
          model.status?.daemon.healthy == true)
        chip("Policy", model.status?.syncMode ?? "Local", true)
        chip(
          "Telemetry", model.status?.telemetryLevel ?? "Off", model.status?.telemetryLevel == "off")
        chip("Update", model.status?.updateChannel ?? "Stable", true)
        Spacer()
        Button("Repair") { model.repair() }.disabled(model.busy)
        Button("Refresh") { model.refresh() }
      }.padding(.vertical, 4)
    }
  }

  private func chip(_ title: String, _ value: String, _ healthy: Bool) -> some View {
    HStack(spacing: 6) {
      Circle().fill(healthy ? Color.green : Color.orange).frame(width: 8, height: 8)
      VStack(alignment: .leading) {
        Text(title).font(.caption).foregroundStyle(.secondary)
        Text(value.capitalized).font(.callout.weight(.medium))
      }
    }
  }

  private var workspace: some View {
    GroupBox("1. Open a space") {
      HStack {
        Image(systemName: "folder")
        Text(model.workspace?.path ?? "Choose a workspace to keep sessions grounded.").lineLimit(1)
        Spacer()
        Button("Choose…") { model.chooseWorkspace() }
      }.padding(.vertical, 6)
    }
  }

  private var harnesses: some View {
    GroupBox("2. Connect a harness") {
      HStack(spacing: 14) {
        harnessCard("Claude Code", "claude-code", "sparkle")
        harnessCard("Codex", "codex", "chevron.left.forwardslash.chevron.right")
      }.padding(.vertical, 6)
    }
  }

  private var provider: some View {
    GroupBox("3. Model provider") {
      HStack {
        Picker("Provider", selection: $model.provider) {
          Text("OpenAI").tag("openai")
          Text("Anthropic").tag("anthropic")
        }.frame(width: 180)
        SecureField("API key (stored only in Keychain)", text: $model.providerSecret)
        Button("Save to Keychain") { model.saveProviderSecret() }.disabled(
          model.providerSecret.isEmpty)
      }.padding(.vertical, 6)
    }
  }

  private var consolePreview: some View {
    GroupBox("4. Authenticated Console preview") {
      HStack(alignment: .center, spacing: 14) {
        Image(systemName: "rectangle.inset.filled")
        VStack(alignment: .leading, spacing: 3) {
          Text("Same-origin browser tab").font(.callout.weight(.medium))
          Text("Sign in normally. Console cookies remain in this app’s WebKit session; external provider pages are never embedded.")
            .font(.caption).foregroundStyle(.secondary)
        }
        Spacer()
        Button("Open Console") { model.openConsolePreview() }
      }.padding(.vertical, 6)
    }
  }

  private var providerImages: some View {
    GroupBox("Provider image artifacts") {
      VStack(alignment: .leading, spacing: 10) {
        Text("Only strict base64 image payloads from `provider_image_artifact` session events are cached locally. Remote URLs and SVG are refused.")
          .font(.caption).foregroundStyle(.secondary)
        ScrollView(.horizontal) {
          HStack(alignment: .top, spacing: 12) {
            ForEach(model.imageArtifacts) { artifact in
              VStack(alignment: .leading, spacing: 6) {
                if let image = NSImage(contentsOf: artifact.fileURL) {
                  Image(nsImage: image).resizable().scaledToFit().frame(width: 180, height: 120)
                    .background(Color(nsColor: .windowBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
                } else {
                  Image(systemName: "photo").frame(width: 180, height: 120)
                }
                Text(artifact.provider).font(.caption.weight(.medium))
                Text("\(artifact.byteCount.formatted()) bytes · \(artifact.digest.prefix(12))…")
                  .font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary)
              }.frame(width: 180, alignment: .leading)
            }
          }
        }.frame(maxHeight: 180)
      }.padding(.vertical, 6)
    }
  }

  private func embeddedPreview(_ tab: EmbeddedBrowserTab) -> some View {
    VStack(spacing: 0) {
      HStack(spacing: 12) {
        Button("Back to desktop") { model.previewTab = nil }
        Text(tab.title).font(.headline)
        Text(tab.url.absoluteString).font(.system(.caption, design: .monospaced)).lineLimit(1)
          .foregroundStyle(.secondary)
        Spacer()
        Button("Open externally") { NSWorkspace.shared.open(tab.url) }
      }.padding(14).background(.bar)
      EmbeddedConsoleWebView(tab: tab)
    }
  }

  private func harnessCard(_ name: String, _ id: String, _ icon: String) -> some View {
    VStack(alignment: .leading, spacing: 10) {
      Image(systemName: icon).font(.title2)
      Text(name).font(.headline)
      Text(model.adapters.contains(id) ? "Allowed by policy" : "Unavailable").font(.caption)
        .foregroundStyle(.secondary)
      Button("Connect") { model.connect(id) }.buttonStyle(.borderedProminent).disabled(
        model.workspace == nil || model.busy || !model.adapters.contains(id))
    }
    .padding().frame(maxWidth: .infinity, alignment: .leading).background(
      .regularMaterial, in: RoundedRectangle(cornerRadius: 12))
  }

  private var session: some View {
    GroupBox("Live session") {
      VStack(alignment: .leading, spacing: 10) {
        HStack {
          Text(model.session?.adapterID ?? "").font(.headline)
          Spacer()
          Button("Pause") { model.control("pause") }
          Button("Resume") { model.control("resume") }
          Button("Stop", role: .destructive) { model.control("stop") }
        }
        ScrollView {
          LazyVStack(alignment: .leading, spacing: 3) {
            ForEach(model.events) { event in
              Text(event.message).font(.system(.caption, design: .monospaced)).textSelection(
                .enabled
              ).frame(maxWidth: .infinity, alignment: .leading)
            }
          }
        }
        .frame(minHeight: 120, maxHeight: 240).padding(10).background(
          Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
      }.padding(.vertical, 5)
    }
  }
}

private struct EmbeddedConsoleWebView: NSViewRepresentable {
  let tab: EmbeddedBrowserTab

  func makeCoordinator() -> Coordinator { Coordinator(tab: tab) }

  func makeNSView(context: Context) -> WKWebView {
    let view = WKWebView(frame: .zero, configuration: WKWebViewConfiguration())
    view.navigationDelegate = context.coordinator
    view.load(URLRequest(url: tab.url))
    return view
  }

  func updateNSView(_ view: WKWebView, context: Context) {
    context.coordinator.tab = tab
    if view.url != tab.url { view.load(URLRequest(url: tab.url)) }
  }

  final class Coordinator: NSObject, WKNavigationDelegate {
    var tab: EmbeddedBrowserTab
    init(tab: EmbeddedBrowserTab) { self.tab = tab }

    func webView(
      _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
      decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void
    ) {
      guard let candidate = navigationAction.request.url,
        DesktopPreviewPolicy.allows(candidate, in: tab)
      else {
        decisionHandler(.cancel)
        return
      }
      decisionHandler(.allow)
    }
  }
}
