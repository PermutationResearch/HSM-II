import Foundation
import ApplicationServices

@main struct DesktopControlMain {
    @MainActor
    static func main() async {
        do {
            // A single bounded JSON request on stdin; never accepts scripts or shell commands.
            var input = Data()
            while let chunk = try FileHandle.standardInput.read(upToCount:65536), !chunk.isEmpty {
                input.append(chunk)
                guard input.count <= 1_048_576 else { throw ControlError("request_too_large") }
            }
            guard let request = try JSONSerialization.jsonObject(with:input) as? [String:Any], request["schema"] as? String == "hsm.company_os.desktop_native.v1", let operation = request["operation"] as? String, let ids = request["allowed_bundle_ids"] as? [String], ids.count <= 64, ids.allSatisfy({ !$0.isEmpty && $0.utf8.count <= 256 }) else { throw ControlError("invalid_request: schema, operation and allowed_bundle_ids required") }
            guard #available(macOS 14.0, *) else { throw ControlError("unsupported_platform: macOS 14 or later required") }
            if let path = request["stop_file"] as? String, !path.hasPrefix("/") || path.utf8.count > 4096 { throw ControlError("invalid_stop_file") }
            let controller = NativeController(allowed:Set(ids),stopFile:request["stop_file"] as? String)
            let output: [String:Any]
            switch operation {
            case "health", "apps": output = controller.health()
            case "request_permissions":
                let options = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String:true] as CFDictionary
                _ = AXIsProcessTrustedWithOptions(options)
                _ = CGRequestScreenCaptureAccess()
                output = controller.health()
            case "observe":
                guard let bundle = request["target_bundle_id"] as? String else { throw ControlError("target_bundle_id_required") }
                output = try await controller.observe(bundle)
            case "execute":
                guard let action = request["request"] as? [String:Any], let observation = request["observation"] as? [String:Any] else { throw ControlError("request_and_observation_required") }
                output = try await controller.execute(action,observation:observation)
            default: throw ControlError("invalid_operation")
            }
            try FileHandle.standardOutput.write(contentsOf:encoded(output)+Data([10]))
        } catch {
            let response = ["error":String(describing:error)]
            if let data = try? encoded(response) { try? FileHandle.standardOutput.write(contentsOf:data+Data([10])) }
            exit(1)
        }
    }
}
