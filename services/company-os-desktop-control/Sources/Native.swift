import AppKit
import ApplicationServices
import CryptoKit
import ScreenCaptureKit

func digest(_ data: Data) -> String { "sha256:" + SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined() }
func encoded(_ value: Any) throws -> Data { try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]) }
func attribute(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
    var result: CFTypeRef?
    return AXUIElementCopyAttributeValue(element, name as CFString, &result) == .success ? result : nil
}
func element(_ owner: AXUIElement, _ name: String) -> AXUIElement? {
    guard let result = attribute(owner, name), CFGetTypeID(result) == AXUIElementGetTypeID() else { return nil }
    return (result as! AXUIElement)
}
func children(_ owner: AXUIElement) -> [AXUIElement] { attribute(owner, kAXChildrenAttribute) as? [AXUIElement] ?? [] }

struct NativeTarget {
    let app: NSRunningApplication
    let window: SCWindow
    let root: AXUIElement
    var bounds: [String:Any] { ["x":window.frame.minX,"y":window.frame.minY,"width":window.frame.width,"height":window.frame.height] }
}

@available(macOS 14.0, *)
@MainActor
struct NativeController {
    let allowed: Set<String>
    let stopFile: String?

    func checkStopped() throws {
        if let path = stopFile, FileManager.default.fileExists(atPath:path) { throw ControlError("stopped: desktop control is stopped by the local operator") }
    }

    func health() -> [String:Any] {
        let accessibility = AXIsProcessTrusted()
        let recording = CGPreflightScreenCaptureAccess()
        let apps = NSWorkspace.shared.runningApplications.filter { allowed.contains($0.bundleIdentifier ?? "") }.map { app -> [String:Any] in
            ["bundle_id": app.bundleIdentifier!, "pid":app.processIdentifier,"name":app.localizedName ?? app.bundleIdentifier!,"active":app.isActive]
        }
        let stopped = stopFile.map { FileManager.default.fileExists(atPath:$0) } ?? false
        return ["status": stopped ? "stopped" : accessibility && recording ? "healthy":"permissions_required", "platform":"macos", "capabilities":["observe","computer"], "permissions":["accessibility":accessibility,"screen_recording":recording], "apps":apps]
    }

    func target(_ bundle: String) async throws -> NativeTarget {
        try checkStopped()
        guard allowed.contains(bundle) else { throw ControlError("app_not_allowed: choose an explicitly configured app") }
        guard AXIsProcessTrusted() else { throw ControlError("accessibility_permission_required: enable this helper in System Settings > Privacy & Security > Accessibility") }
        guard CGPreflightScreenCaptureAccess() else { throw ControlError("screen_recording_permission_required: enable this helper in System Settings > Privacy & Security > Screen Recording") }
        let matches = NSRunningApplication.runningApplications(withBundleIdentifier: bundle)
        guard matches.count == 1, let app = matches.first else { throw ControlError("app_unavailable: target must be running with one process") }
        let available = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
        // Match the first ordinary on-screen window in WindowServer order for the target.
        let ordered = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID) as? [[String:Any]] ?? []
        let ids = ordered.filter { number($0[kCGWindowOwnerPID as String]) == Double(app.processIdentifier) && number($0[kCGWindowLayer as String]) == 0 }.compactMap { number($0[kCGWindowNumber as String]).map(UInt32.init) }
        guard let window = ids.compactMap({ id in available.windows.first { $0.windowID == id } }).first, window.frame.width > 0, window.frame.height > 0 else { throw ControlError("window_unavailable: target has no on-screen window") }
        let root = AXUIElementCreateApplication(app.processIdentifier)
        AXUIElementSetMessagingTimeout(root, 1)
        return NativeTarget(app:app, window:window, root:root)
    }

    func tree(_ target: NativeTarget) -> [[String:Any]] {
        var nodes = [[String:Any]]()
        func visit(_ item: AXUIElement, path: String, depth: Int) {
            guard nodes.count < 200, depth <= 10 else { return }
            let role = attribute(item, kAXRoleAttribute) as? String ?? "unknown"
            let subrole = attribute(item, kAXSubroleAttribute) as? String ?? ""
            var node: [String:Any] = ["node_ref":path,"role":role,"title":String((attribute(item,kAXTitleAttribute) as? String ?? "").prefix(256)),"enabled":attribute(item,kAXEnabledAttribute) as? Bool ?? false,"focused":attribute(item,kAXFocusedAttribute) as? Bool ?? false]
            if !subrole.lowercased().contains("secure"), let value = attribute(item,kAXValueAttribute) as? String { node["value"] = String(value.prefix(512)) }
            if let description = attribute(item,kAXDescriptionAttribute) as? String { node["description"] = String(description.prefix(256)) }
            nodes.append(node)
            for (index, child) in children(item).prefix(200).enumerated() { visit(child, path:path == "root" ? "\(index)":"\(path).\(index)", depth:depth+1) }
        }
        visit(target.root,path:"root",depth:0)
        return nodes
    }

    func observe(_ bundle: String) async throws -> [String:Any] {
        let target = try await target(bundle)
        return try await observeTarget(target)
    }

    func observeTarget(_ target: NativeTarget) async throws -> [String:Any] {
        let filter = SCContentFilter(desktopIndependentWindow: target.window)
        let config = SCStreamConfiguration()
        let ratio = min(1, 1000 / max(target.window.frame.width,target.window.frame.height))
        config.width = max(1,Int(target.window.frame.width*ratio))
        config.height = max(1,Int(target.window.frame.height*ratio))
        config.showsCursor = false
        config.ignoreShadowsSingleWindow = true
        let screenshot = try await SCScreenshotManager.captureImage(contentFilter:filter,configuration:config)
        let bitmap = NSBitmapImageRep(cgImage:screenshot)
        guard let jpeg = bitmap.representation(using:.jpeg,properties:[.compressionFactor:0.55]), jpeg.count <= 400_000 else { throw ControlError("observation_too_large: screenshot exceeds limit") }
        let nodes = tree(target)
        let timestamp = ISO8601DateFormatter().string(from:Date())
        let content: [String:Any] = ["target_bundle_id":target.app.bundleIdentifier!,"pid":target.app.processIdentifier,"window_id":target.window.windowID,"window_bounds":target.bounds,"captured_at":timestamp,"tree":nodes,"screenshot":["mime_type":"image/jpeg","base64":jpeg.base64EncodedString()]]
        guard try encoded(content).count <= 700_000 else { throw ControlError("observation_too_large: content exceeds limit") }
        return ["captured_at":timestamp,"frame":["width":config.width,"height":config.height,"scale_factor":ratio,"display_origin_x":Int(target.window.frame.minX),"display_origin_y":Int(target.window.frame.minY),"screenshot_digest":digest(jpeg)],"snapshot":["tree_digest":digest(try encoded(nodes)),"node_count":nodes.count],"content":content]
    }

    func resolve(_ path: String, _ target: NativeTarget) throws -> AXUIElement {
        if path == "root" { return target.root }
        var current = target.root
        for segment in path.split(separator:".") {
            guard let index = Int(segment), children(current).indices.contains(index) else { throw ControlError("stale_node: observe again") }
            current = children(current)[index]
        }
        return current
    }

    func execute(_ request: [String:Any], observation: [String:Any]) async throws -> [String:Any] {
        // Validate every argument before activating an app or posting input.
        try validateAction(request)
        guard let content = observation["content"] as? [String:Any], let bundle = content["target_bundle_id"] as? String else { throw ControlError("observation_required") }
        let target = try await target(bundle)
        try validateBinding(content,bundle:bundle,pid:target.app.processIdentifier,windowID:target.window.windowID)
        guard let oldBounds = content["window_bounds"] as? [String:Any], try encoded(oldBounds) == encoded(target.bounds) else { throw ControlError("stale_observation: window moved or resized") }
        let operation = request["operation"] as! String
        let node = request["node_ref"] as? String
        let focusApp = operation == "focus_node" && node == "root"
        if !focusApp {
            guard NSWorkspace.shared.frontmostApplication?.processIdentifier == target.app.processIdentifier else { throw ControlError("target_not_focused: focus_node root first, then observe again") }
        }
        if ["focus_node","set_value","key","type_text"].contains(operation) {
            guard let snapshot = observation["snapshot"] as? [String:Any], snapshot["tree_digest"] as? String == digest(try encoded(tree(target))) else { throw ControlError("stale_node: accessibility tree changed; observe again") }
        }
        var point = CGPoint.zero
        if ["click","double_click","move","scroll"].contains(operation) {
            guard let frame = observation["frame"] as? [String:Any], let scale = number(frame["scale_factor"]), scale > 0, let x = number(request["x"]), let y = number(request["y"]), let width = number(frame["width"]), let height = number(frame["height"]), x >= 0, y >= 0, x < width, y < height else { throw ControlError("invalid_coordinates: use screenshot-relative pixels") }
            point = CGPoint(x:target.window.frame.minX+x/scale,y:target.window.frame.minY+y/scale)
            let windows = CGWindowListCopyWindowInfo(.optionOnScreenOnly,kCGNullWindowID) as? [[String:Any]] ?? []
            let hit = windows.first { window in
                guard let bounds = window[kCGWindowBounds as String] as? [String:Any], let rect = CGRect(dictionaryRepresentation:bounds as CFDictionary), number(window[kCGWindowAlpha as String]) != 0 else { return false }
                return rect.contains(point)
            }
            guard number(hit?[kCGWindowNumber as String]) == Double(target.window.windowID) else { throw ControlError("target_occluded: requested point belongs to another window") }
        }
        try checkStopped()
        // From here, errors may follow an effect; callers must not retry automatically.
        if focusApp {
            guard target.app.activate(options:[]) else { throw ControlError("focus_failed") }
        } else if operation == "focus_node" || operation == "set_value" {
            let item = try resolve(node!,target)
            let value: CFTypeRef = operation == "set_value" ? (request["text"] as! String) as CFString : kCFBooleanTrue
            let result = AXUIElementSetAttributeValue(item,(operation == "set_value" ? kAXValueAttribute:kAXFocusedAttribute) as CFString,value)
            guard result == .success else { throw ControlError("accessibility_action_failed: \(result.rawValue)") }
        } else if operation == "key" {
            let shortcut = try Shortcut.parse(request["key"] as! String)
            var flags: CGEventFlags = []
            for modifier in shortcut.modifiers {
                switch modifier { case "command": flags.insert(.maskCommand); case "control":flags.insert(.maskControl);case "option":flags.insert(.maskAlternate);default:flags.insert(.maskShift) }
            }
            guard let down = CGEvent(keyboardEventSource:nil,virtualKey:shortcut.code,keyDown:true), let up = CGEvent(keyboardEventSource:nil,virtualKey:shortcut.code,keyDown:false) else { throw ControlError("event_creation_failed") }
            down.flags = flags; up.flags = flags
            down.postToPid(target.app.processIdentifier); up.postToPid(target.app.processIdentifier)
        } else if operation == "type_text" {
            let chars = Array((request["text"] as! String).utf16)
            guard let down = CGEvent(keyboardEventSource:nil,virtualKey:0,keyDown:true), let up = CGEvent(keyboardEventSource:nil,virtualKey:0,keyDown:false) else { throw ControlError("event_creation_failed") }
            down.keyboardSetUnicodeString(stringLength:chars.count,unicodeString:chars)
            up.keyboardSetUnicodeString(stringLength:chars.count,unicodeString:chars)
            down.postToPid(target.app.processIdentifier); up.postToPid(target.app.processIdentifier)
        } else if operation == "scroll" {
            guard let event = CGEvent(scrollWheelEvent2Source:nil,units:.pixel,wheelCount:2,wheel1:Int32(number(request["delta_y"])!),wheel2:Int32(number(request["delta_x"])!),wheel3:0) else { throw ControlError("event_creation_failed") }
            event.location = point; event.postToPid(target.app.processIdentifier)
        } else {
            let kinds: [CGEventType] = operation == "move" ? [.mouseMoved] : operation == "double_click" ? [.leftMouseDown,.leftMouseUp,.leftMouseDown,.leftMouseUp] : [.leftMouseDown,.leftMouseUp]
            let events = try kinds.enumerated().map { index, kind -> CGEvent in
                guard let event = CGEvent(mouseEventSource:nil,mouseType:kind,mouseCursorPosition:point,mouseButton:.left) else { throw ControlError("event_creation_failed") }
                if operation == "double_click" { event.setIntegerValueField(.mouseEventClickState,value:index < 2 ? 1:2) }
                return event
            }
            events.forEach { $0.postToPid(target.app.processIdentifier) }
        }
        // Input delivery is not proof of an app-level outcome. Require fresh evidence;
        // a failure here is indeterminate and the backend records reconciliation_required.
        try? await Task.sleep(nanoseconds:150_000_000)
        guard let post = try? await observe(bundle) else { throw ControlError("reconciliation_required: input submitted but post-observation unavailable; do not retry automatically") }
        return ["outcome":"success","result_digest":digest(try encoded(["operation":operation,"target_bundle_id":bundle,"delivery":"submitted"])),"post_observation":post]
    }
}
