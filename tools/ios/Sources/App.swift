import AVFoundation
import SwiftUI
import UserNotifications
import VisionKit

@main
struct BloodTerminalApp: App {
  @UIApplicationDelegateAdaptor(Alerts.self) private var alerts
  var body: some Scene {
    WindowGroup { RootView() }
  }
}

struct RootView: View {
  @State private var review: PromptReview?
  @State private var client: Keep?
  @State private var issue = ""
  @State private var restored = false
  @Environment(\.scenePhase) private var phase

  var body: some View {
    NavigationStack {
      if let client {
        TerminalView(client: client, disconnect: disconnect, review: $review)
      } else if restored {
        PairView { client = $0 }
      } else {
        ProgressView()
      }
    }
    .onOpenURL { review = PromptReview($0) }
    .tint(.mint)
    .preferredColorScheme(.dark)
    .overlay {
      if phase != .active {
        Color.black.ignoresSafeArea()
          .overlay { Image(systemName: "terminal").font(.largeTitle).foregroundStyle(.mint) }
      }
    }
    .task {
      guard !restored else { return }
      defer { restored = true }
      do { client = try PairStore.read().map(Keep.init) } catch {
        issue = "Could not read the saved link. Unlock this device and pair again."
      }
    }
    .alert(
      "Saved computer", isPresented: Binding(get: { !issue.isEmpty }, set: { _ in issue = "" })
    ) {
      Button("OK") {}
    } message: {
      Text(issue)
    }
  }

  private func disconnect() {
    do {
      try PairStore.forget()
      client?.close()
      client = nil
      UNUserNotificationCenter.current().removeAllDeliveredNotifications()
    } catch {
      issue = "Could not remove the link from Keychain. Try disconnecting again."
    }
  }
}

private struct PairView: View {
  let paired: (Keep) -> Void
  @State private var link = ""
  @State private var scanning = false
  @State private var busy = false
  @State private var problem = ""
  @FocusState private var typing: Bool

  var body: some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 22) {
        Image(systemName: "terminal.fill").font(.system(size: 54)).foregroundStyle(.mint)
        Text("Pair a computer").font(.largeTitle.bold())
        Text("In the Blood Chat session manager on your Mac, choose Pair phone. Use a trusted network, then scan the code or paste the full link.")
        Text("6  Pair phone")
          .font(.system(.callout, design: .monospaced))
          .textSelection(.enabled).padding().frame(maxWidth: .infinity, alignment: .leading)
          .background(.quaternary, in: RoundedRectangle(cornerRadius: 12))
        if DataScannerViewController.isSupported {
          Button {
            Task { await camera() }
          } label: {
            Label("Scan pairing code", systemImage: "qrcode.viewfinder").frame(maxWidth: .infinity)
          }
          .buttonStyle(.bordered).controlSize(.large)
        }
        SecureField("Share link including the key", text: $link)
          .focused($typing).autocorrectionDisabled().textInputAutocapitalization(.never)
          .keyboardType(.URL).textFieldStyle(.roundedBorder)
          .accessibilityLabel("Keep share link")
          .onChange(of: link) { problem = "" }
        if let target = Pairing(link) {
          ForEach(target.routes, id: \.self) { route in
            Label(route.host() ?? "", systemImage: "desktopcomputer").font(.headline)
              .badge(route.port.map { String($0) } ?? "")
          }
        }
        if !problem.isEmpty { Text(problem).foregroundStyle(.orange) }
        Button {
          Task { await connect() }
        } label: {
          if busy {
            ProgressView().frame(maxWidth: .infinity)
          } else {
            Text("Connect").bold().frame(maxWidth: .infinity)
          }
        }
        .buttonStyle(.borderedProminent).controlSize(.large).disabled(link.isEmpty || busy)
        Text(
          "Use a trusted network. A pairing code works once for ten minutes. The device key stays in Keychain."
        )
        .font(.footnote).foregroundStyle(.secondary)
      }
      .disabled(busy)
      .padding(24).frame(maxWidth: 520)
      .frame(maxWidth: .infinity)
    }
    .scrollDismissesKeyboard(.interactively)
    .navigationTitle("Blood Chat").navigationBarTitleDisplayMode(.inline)
    .sheet(isPresented: $scanning) {
      NavigationStack {
        Scanner { code in
          scanning = false
          if let code {
            link = code
          } else {
            problem = "Camera unavailable. Paste the link instead."
          }
        }
        .navigationTitle("Scan the code").navigationBarTitleDisplayMode(.inline)
        .toolbar { Button("Cancel") { scanning = false } }
      }
    }
  }

  private func camera() async {
    typing = false
    if await AVCaptureDevice.requestAccess(for: .video), DataScannerViewController.isAvailable {
      scanning = true
    } else {
      problem = "Camera unavailable. Paste the link instead."
    }
  }

  private func connect() async {
    guard let target = Pairing(link) else {
      problem =
        "Use the full Keep link, including the code after #. Public hosts need HTTPS."
      return
    }
    busy = true
    typing = false
    defer { busy = false }
    let address: String
    do {
      address = target.invitation ? try await target.redeem() : link
    } catch {
      problem = "Could not redeem the code. Check the connection and request a new code."
      return
    }
    guard let connected = Pairing(address), !connected.invitation else {
      problem = "Invalid device link."
      return
    }
    let client = Keep(connected)
    do {
      _ = try await client.sessions()
      try PairStore.save(address)
      link = ""
      paired(client)
      return
    } catch PairStore.Failure.keychain {
      problem = "Could not save this link in Keychain. Unlock your device and retry."
    } catch KeepError.rejected {
      problem = "Check the link and make sure both clocks agree."
    } catch {
      problem = "Could not reach \(target.machine). Check the network and Local Network permission."
    }
    client.close()
  }
}

private struct Scanner: UIViewControllerRepresentable {
  let finish: (String?) -> Void

  func makeCoordinator() -> Coordinator { Coordinator(finish: finish) }

  func makeUIViewController(context: Context) -> DataScannerViewController {
    let scanner = DataScannerViewController(
      recognizedDataTypes: [.barcode(symbologies: [.qr])],
      isHighlightingEnabled: true)
    scanner.delegate = context.coordinator
    Task { @MainActor in
      do { try scanner.startScanning() } catch { finish(nil) }
    }
    return scanner
  }

  func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {}

  static func dismantleUIViewController(
    _ scanner: DataScannerViewController, coordinator: Coordinator
  ) {
    scanner.stopScanning()
  }

  final class Coordinator: NSObject, DataScannerViewControllerDelegate {
    let finish: (String?) -> Void
    init(finish: @escaping (String?) -> Void) { self.finish = finish }

    func dataScanner(
      _ scanner: DataScannerViewController, didAdd addedItems: [RecognizedItem],
      allItems: [RecognizedItem]
    ) {
      for item in addedItems {
        if case .barcode(let code) = item, let text = code.payloadStringValue, Pairing(text) != nil
        {
          scanner.stopScanning()
          finish(text)
          return
        }
      }
    }
  }
}

#if DEBUG
  #Preview("Pair a computer") { NavigationStack { PairView { _ in } }.preferredColorScheme(.dark) }
#endif
