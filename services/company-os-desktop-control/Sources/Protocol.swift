import Foundation
import CoreFoundation

struct ControlError: Error, CustomStringConvertible {
    let description: String
    init(_ message: String) { description = message }
}

struct Shortcut: Equatable {
    let code: UInt16
    let modifiers: Set<String>
    static func parse(_ text: String) throws -> Shortcut {
        let parts = text.lowercased().split(separator: "+", omittingEmptySubsequences: false).map(String.init)
        guard !parts.isEmpty, parts.count <= 5, !parts.contains("") else { throw ControlError("invalid_key: malformed shortcut") }
        let aliases = ["meta":"command", "cmd":"command", "command":"command", "ctrl":"control", "control":"control", "alt":"option", "option":"option", "shift":"shift"]
        var modifiers = Set<String>()
        for token in parts.dropLast() {
            guard let modifier = aliases[token], modifiers.insert(modifier).inserted else { throw ControlError("invalid_key: unknown or duplicate modifier") }
        }
        let keys: [String:UInt16] = ["a":0,"s":1,"d":2,"f":3,"h":4,"g":5,"z":6,"x":7,"c":8,"v":9,"b":11,"q":12,"w":13,"e":14,"r":15,"y":16,"t":17,"1":18,"2":19,"3":20,"4":21,"6":22,"5":23,"=":24,"9":25,"7":26,"-":27,"8":28,"0":29,"]":30,"o":31,"u":32,"[":33,"i":34,"p":35,"enter":36,"return":36,"l":37,"j":38,"'":39,"k":40,";":41,"\\":42,",":43,"/":44,"n":45,"m":46,".":47,"tab":48,"space":49,"`":50,"backspace":51,"escape":53,"esc":53,"delete":117,"home":115,"end":119,"pageup":116,"pagedown":121,"left":123,"right":124,"down":125,"up":126]
        guard let code = keys[parts.last!] else { throw ControlError("invalid_key: unsupported key") }
        return Shortcut(code: code, modifiers: modifiers)
    }
}

func number(_ value: Any?) -> Double? {
    guard let value = value as? NSNumber, CFGetTypeID(value) != CFBooleanGetTypeID() else { return nil }
    let number = value.doubleValue
    return number.isFinite ? number : nil
}

func validateAction(_ request: [String:Any]) throws {
    if let postcondition = request["postcondition"], !(postcondition is NSNull) {
        throw ControlError("unsupported_postcondition: inspect the returned screenshot and tree to verify the action")
    }
    guard let operation = request["operation"] as? String else { throw ControlError("invalid_action: operation required") }
    switch operation {
    case "key": _ = try Shortcut.parse(request["key"] as? String ?? "")
    case "type_text", "set_value":
        guard let text = request["text"] as? String, text.utf16.count <= 4096 else { throw ControlError("invalid_action: text must be at most 4096 UTF-16 units") }
    case "focus_node": break
    case "click", "double_click", "move", "scroll":
        guard number(request["x"]) != nil, number(request["y"]) != nil else { throw ControlError("invalid_action: coordinates required") }
        if operation == "scroll" {
            for key in ["delta_x", "delta_y"] {
                guard let value = number(request[key]), abs(value) <= 1000 else { throw ControlError("invalid_action: scroll deltas must be within -1000...1000") }
            }
        }
    default: throw ControlError("invalid_action: unsupported operation")
    }
    if ["focus_node", "set_value"].contains(operation) {
        guard let node = request["node_ref"] as? String, node == "root" || node.split(separator: ".", omittingEmptySubsequences: false).allSatisfy({ Int($0).map { $0 >= 0 && $0 < 200 } ?? false }), !node.isEmpty, node.count <= 120 else { throw ControlError("invalid_action: invalid node_ref") }
    }
}

func validateBinding(_ content: [String:Any], bundle: String, pid: Int32, windowID: UInt32, now: Date = Date()) throws {
    guard content["target_bundle_id"] as? String == bundle, number(content["pid"]) == Double(pid), number(content["window_id"]) == Double(windowID) else { throw ControlError("stale_observation: target app or window changed") }
    guard let timestamp = content["captured_at"] as? String, let date = ISO8601DateFormatter().date(from: timestamp), now.timeIntervalSince(date) >= -1, now.timeIntervalSince(date) <= 30 else { throw ControlError("stale_observation: observe again within 30 seconds") }
}
