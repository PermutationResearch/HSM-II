import Foundation

@main struct ProtocolTests {
    static func main() throws {
        func rejects(_ label: String, _ action: () throws -> Void) {
            do { try action(); fatalError("Expected rejection: \(label)") } catch {}
        }
        let command = try Shortcut.parse("Command+Q")
        let meta = try Shortcut.parse("Meta+Q")
        precondition(command == meta && command.code == 12 && command.modifiers == ["command"], "Meta+Q must produce the macOS quit shortcut")
        let modifiedArrow = try Shortcut.parse("Ctrl+Shift+Left")
        precondition(modifiedArrow.modifiers == ["control","shift"])
        for key in ["Meta++Q","Hyper+Q","Command+Meta+Q","Q+Q","Meta+Unknown",""] {
            rejects("invalid shortcut \(key)") { _ = try Shortcut.parse(key) }
        }
        rejects("unsupported action") { try validateAction(["operation":"shell","text":"touch /tmp/wrong"]) }
        rejects("unimplemented postcondition") { try validateAction(["operation":"key","key":"Meta+Q","postcondition":["kind":"window_title_contains","value":"Done"]]) }
        rejects("oversized text") { try validateAction(["operation":"type_text","text":String(repeating:"x",count:4097)]) }
        rejects("boolean coordinate") { try validateAction(["operation":"click","x":true,"y":0]) }
        rejects("excessive scroll") { try validateAction(["operation":"scroll","x":0,"y":0,"delta_x":0,"delta_y":1001]) }
        try validateAction(["operation":"focus_node","node_ref":"root"])
        rejects("empty node path segment") { try validateAction(["operation":"focus_node","node_ref":"0..1"]) }
        let now = Date(timeIntervalSince1970:1_000_000)
        let timestamp = ISO8601DateFormatter().string(from:now)
        let binding: [String:Any] = ["target_bundle_id":"com.apple.TextEdit","pid":123,"window_id":456,"captured_at":timestamp]
        try validateBinding(binding,bundle:"com.apple.TextEdit",pid:123,windowID:456,now:now)
        rejects("wrong app") { try validateBinding(binding,bundle:"com.apple.Terminal",pid:123,windowID:456,now:now) }
        rejects("restarted app") { try validateBinding(binding,bundle:"com.apple.TextEdit",pid:124,windowID:456,now:now) }
        rejects("changed window") { try validateBinding(binding,bundle:"com.apple.TextEdit",pid:123,windowID:457,now:now) }
        rejects("expired view") { try validateBinding(binding,bundle:"com.apple.TextEdit",pid:123,windowID:456,now:now.addingTimeInterval(31)) }
        rejects("future view") { try validateBinding(binding,bundle:"com.apple.TextEdit",pid:123,windowID:456,now:now.addingTimeInterval(-2)) }
        print("PASS: shortcut parsing, action bounds, app/window/freshness bindings")
    }
}
