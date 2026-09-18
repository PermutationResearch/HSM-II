import Foundation
import Testing

@testable import CompanyOSDesktopCore

@Test func decodesTheLiveDaemonAndVisiblePolicyStatus() throws {
  let json =
    #"{"version":"0.1.0","daemon":{"healthy":true,"pid":42,"started_at":"1","version":"0.1.0","policy_schema":"companyos.device-policy.v1"},"policy":{"telemetry_level":"off","sync":"local","update_channel":"stable"}}"#
  let status = try StatusSnapshot.decode(Data(json.utf8))
  #expect(status.daemon.healthy)
  #expect(status.daemon.pid == 42)
  #expect(status.telemetryLevel == "off")
  #expect(status.updateChannel == "stable")
}

@Test func harnessLaunchUsesThePublicCompanyOSCLISeam() {
  #expect(
    CompanyOSClient.harnessLaunchArguments(adapterID: "claude-code", workspace: "/tmp/work") == [
      "harness", "launch", "claude-code", "--workspace", "/tmp/work", "--json",
    ])
}

@Test func embeddedConsolePreviewStaysOnItsConfiguredOrigin() throws {
  let tab = try #require(DesktopPreviewPolicy.consoleTab(environment: [
    "COMPANYOS_CONSOLE_URL": "https://console.company.test/workspace",
  ]))
  #expect(DesktopPreviewPolicy.allows(URL(string: "https://console.company.test/workspace/review")!, in: tab))
  #expect(!DesktopPreviewPolicy.allows(URL(string: "https://provider.example/oauth")!, in: tab))
  #expect(!DesktopPreviewPolicy.allows(URL(string: "http://console.company.test/workspace")!, in: tab))
  #expect(DesktopPreviewPolicy.consoleTab(environment: [
    "COMPANYOS_CONSOLE_URL": "http://console.company.test",
  ]) == nil)
}

@Test func providerImageArtifactRequiresDeclaredEventChecksumAndImageBytes() throws {
  // One transparent PNG pixel. The store handles only data delivered in an
  // explicit provider-image event; it never fetches a provider URL.
  let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScL7WQAAAABJRU5ErkJggg=="
  let payload = ProviderImageArtifactPayload(
    provider: "openai", artifactID: "image-1", mimeType: "image/png", imageBase64: png)
  let temporary = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  defer { try? FileManager.default.removeItem(at: temporary) }
  let store = try ProviderImageArtifactStore(directory: temporary)
  let stored = try store.ingest(payload)
  #expect(stored.mimeType == "image/png")
  #expect(FileManager.default.fileExists(atPath: stored.fileURL.path))
  #expect(ProviderImageArtifactPayload.fromDeclaredSessionEvent(HarnessEventSnapshot(
    seq: 1, occurredAtMs: 1, kind: "provider_image_artifact", stream: nil,
    message: String(data: try JSONEncoder().encode(payload), encoding: .utf8)!)) != nil)
  #expect(ProviderImageArtifactPayload.fromDeclaredSessionEvent(HarnessEventSnapshot(
    seq: 2, occurredAtMs: 2, kind: "assistant_message", stream: nil,
    message: String(data: try JSONEncoder().encode(payload), encoding: .utf8)!)) == nil)

  let masquerade = ProviderImageArtifactPayload(
    provider: "openai", artifactID: "image-2", mimeType: "image/png",
    imageBase64: Data("not a png".utf8).base64EncodedString())
  #expect(throws: ProviderImageArtifactError.invalidImageData) { try store.ingest(masquerade) }
}
