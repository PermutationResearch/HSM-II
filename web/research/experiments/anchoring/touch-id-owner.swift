import Foundation
import Security
import LocalAuthentication
import CryptoKit

// Installed root-owned helper. No private key bytes leave the Secure Enclave.
let keyTag = Data("com.hsm.anchoring.owner.v1".utf8)
let executor = "/usr/local/libexec/hsm-anchoring/execute"
let executorUser = "_hsm_anchor"

enum ApprovalError: Error { case refused(String) }

func authenticationContext() throws -> LAContext {
    let context = LAContext()
    context.touchIDAuthenticationAllowableReuseDuration = 0
    context.localizedFallbackTitle = ""
    var error: NSError?
    guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error),
          context.biometryType == .touchID else {
        throw ApprovalError.refused("Touch ID is unavailable: \(String(describing: error))")
    }
    return context
}

func keyQuery(_ context: LAContext) -> [String: Any] {
    return [kSecClass as String: kSecClassKey,
            kSecAttrApplicationTag as String: keyTag,
            kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom,
            kSecAttrKeyClass as String: kSecAttrKeyClassPrivate,
            kSecAttrTokenID as String: kSecAttrTokenIDSecureEnclave,
            kSecUseAuthenticationContext as String: context,
            kSecReturnRef as String: true]
}

func loadKey(_ context: LAContext) throws -> SecKey {
    var result: CFTypeRef?
    let status = SecItemCopyMatching(keyQuery(context) as CFDictionary, &result)
    guard status == errSecSuccess, let result = result else {
        throw ApprovalError.refused("Owner key unavailable (\(status)); enroll it in the owner's GUI session")
    }
    return (result as! SecKey)
}

func publicPEM(_ key: SecKey) throws -> String {
    guard let publicKey = SecKeyCopyPublicKey(key) else { throw ApprovalError.refused("Missing public key") }
    var error: Unmanaged<CFError>?
    guard let bytes = SecKeyCopyExternalRepresentation(publicKey, &error) as Data? else {
        throw ApprovalError.refused("Cannot export public key")
    }
    let der = try P256.Signing.PublicKey(x963Representation: bytes).derRepresentation
    let encoded = der.base64EncodedString(options: [.lineLength64Characters, .endLineWithLineFeed])
    return "-----BEGIN PUBLIC KEY-----\n\(encoded)\n-----END PUBLIC KEY-----\n"
}

func enroll() throws {
    let context = try authenticationContext()
    defer { context.invalidate() }
    var result: CFTypeRef?
    let existing = SecItemCopyMatching(keyQuery(context) as CFDictionary, &result)
    let key: SecKey
    if existing == errSecSuccess {
        throw ApprovalError.refused("An owner key already exists. Refusing to trust an unknown access policy or replace it; owner recovery is required.")
    } else {
        guard existing == errSecItemNotFound else { throw ApprovalError.refused("Key lookup failed: \(existing)") }
        var error: Unmanaged<CFError>?
        guard let access = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
                    [.privateKeyUsage, .biometryCurrentSet], &error) else {
            throw ApprovalError.refused("Cannot create biometric access policy")
        }
        let attributes: [String: Any] = [kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom,
            kSecAttrKeySizeInBits as String: 256, kSecAttrTokenID as String: kSecAttrTokenIDSecureEnclave,
            kSecPrivateKeyAttrs as String: [kSecAttrIsPermanent as String: true,
                kSecAttrApplicationTag as String: keyTag, kSecAttrAccessControl as String: access]]
        guard let created = SecKeyCreateRandomKey(attributes as CFDictionary, &error) else {
            throw ApprovalError.refused("Secure Enclave enrollment failed: \(String(describing: error?.takeRetainedValue()))")
        }
        key = created
    }
    print(try publicPEM(key), terminator: "")
}

func callExecutor(_ arguments: [String]) throws -> Data {
    let task = Process(), output = Pipe()
    task.executableURL = URL(fileURLWithPath: "/usr/bin/sudo")
    task.arguments = ["-n", "-u", executorUser, executor] + arguments
    task.environment = ["PATH": "/usr/bin:/bin"]
    task.standardOutput = output
    task.standardError = FileHandle.standardError
    try task.run()
    let data = output.fileHandleForReading.readDataToEndOfFile()
    task.waitUntilExit()
    guard task.terminationStatus == 0 else { throw ApprovalError.refused("Protected executor refused the request") }
    return data
}

func approve(_ id: String) throws {
    let response = try JSONSerialization.jsonObject(with: callExecutor(["review", id])) as? [String: Any]
    guard let record = response?["record"] as? [String: Any],
          record["experiment_id"] as? String == id,
          let bundle = record["bundle"] as? [String: Any],
          let message = response?["signing_message"] as? String,
          message.hasPrefix("hsm-anchoring-owner-adoption/v1\n") else {
        throw ApprovalError.refused("Invalid protected review response")
    }
    let cases = (bundle["cases"] as? [[String: Any]] ?? []).map { item in
        item.filter { ["id", "question", "criteria", "criteria_author", "checks", "review", "leak_review"].contains($0.key) }
    }
    let review: [String: Any] = ["experiment_id": id, "signing_message": message,
        "bundle_sha256": record["bundle_sha256"] ?? NSNull(),
        "runtime_sha256": record["runtime_sha256"] ?? NSNull(),
        "sealed_at": record["sealed_at"] ?? NSNull(), "protocol": bundle["protocol"] ?? NSNull(),
        "declared_authors": bundle["authorship"] ?? NSNull(), "cases": cases]
    let rendered = try JSONSerialization.data(withJSONObject: review, options: [.prettyPrinted, .sortedKeys])
    print(String(decoding: rendered, as: UTF8.self))
    print("Review the rules above. Type SIGN \(id) to request Touch ID:")
    guard readLine() == "SIGN \(id)" else { throw ApprovalError.refused("Owner cancelled") }
    let context = try authenticationContext()
    defer { context.invalidate() }
    context.localizedReason = "Approve anchoring experiment \(id) with the displayed rules"
    let key = try loadKey(context)
    var error: Unmanaged<CFError>?
    guard let signature = SecKeyCreateSignature(key, .ecdsaSignatureMessageX962SHA256,
                    Data(message.utf8) as CFData, &error) as Data? else {
        throw ApprovalError.refused("Touch ID signing failed: \(String(describing: error?.takeRetainedValue()))")
    }
    let result = try callExecutor(["execute", id, signature.base64EncodedString()])
    FileHandle.standardOutput.write(result)
}

do {
    let arguments = Array(CommandLine.arguments.dropFirst())
    if arguments == ["enroll"] { try enroll() }
    else if arguments.count == 2 && arguments[0] == "approve" { try approve(arguments[1]) }
    else { throw ApprovalError.refused("Use enroll or approve <experiment-id>") }
} catch {
    FileHandle.standardError.write(Data("\(error)\n".utf8))
    exit(1)
}
