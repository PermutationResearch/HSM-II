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
