import Foundation

/// The same printable cells and ANSI colors as the Keep share page. No
/// terminal output is interpreted as HTML, a URL or an executable command.
struct Screen {
  struct Style: Equatable {
    var ink: Int?
    var paper: Int?
    var bold = false
    var reversed = false
  }

  struct Run {
    var text: String
    var style: Style
  }

  private var rows: [[Run]] = [[]]
  private var row = 0
  private var column = 0
  private var style = Style()

  var runs: [Run] {
    var result: [Run] = []
    for (y, cells) in rows.enumerated() {
      if y > 0 { result.append(Run(text: "\n", style: Style())) }
      for cell in cells {
        if result.last?.style == cell.style {
          result[result.count - 1].text += cell.text
        } else {
          result.append(cell)
        }
      }
    }
    return result
  }

  private static let token = try! NSRegularExpression(
    pattern:
      #"\x1b\[([0-9;:?<=>]*)[ -/]*([@-~])|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[ -/]*.|[\x00-\x1f]|[^\x00-\x1f]+"#
  )

  mutating func write(_ text: String) {
    let string = text as NSString
    for match in Self.token.matches(in: text, range: NSRange(location: 0, length: string.length)) {
      if match.range(at: 2).location != NSNotFound {
        let args = string.substring(with: match.range(at: 1))
          .split(omittingEmptySubsequences: false) { $0 == ";" || $0 == ":" }
          .map { min(65535, max(0, Int($0) ?? 0)) }
        control(string.substring(with: match.range(at: 2)), args)
        continue
      }
      let part = string.substring(with: match.range)
      switch part {
      case "\n":
        row += 1
        column = 0
      case "\r": column = 0
      case "\u{08}": column = max(0, column - 1)
      case "\t": column += 8 - column % 8
      default:
        guard let first = part.utf8.first, first >= 32, row < 8192 else { continue }
        while rows.count <= row { rows.append([]) }
        for character in part {
          guard column < 4096 else { break }
          while rows[row].count <= column { rows[row].append(Run(text: " ", style: Style())) }
          rows[row][column] = Run(text: String(character), style: style)
          column += 1
        }
      }
    }
  }

  private mutating func control(_ verb: String, _ args: [Int]) {
    let n = args.first ?? 0
    let step = max(n, 1)
    switch verb {
    case "H", "f":
      row = step - 1
      column = max(1, args.dropFirst().first ?? 1) - 1
    case "A": row = max(0, row - step)
    case "B": row += step
    case "C": column += step
    case "D": column = max(0, column - step)
    case "G": column = step - 1
    case "J" where n == 2: rows = [[]]
    case "K" where row < rows.count:
      rows[row].removeLast(max(0, rows[row].count - (n == 2 ? 0 : column)))
    case "m": colors(args)
    default: break
    }
  }

  private mutating func colors(_ args: [Int]) {
    var rest = args[...]
    while let code = rest.popFirst() {
      switch code {
      case 0: style = Style()
      case 1, 22: style.bold = code == 1
      case 7, 27: style.reversed = code == 7
      case 30...37: style.ink = code - 30
      case 90...97: style.ink = code - 82
      case 40...47: style.paper = code - 40
      case 100...107: style.paper = code - 92
      case 39: style.ink = nil
      case 49: style.paper = nil
      case 38, 48:
        let mode = rest.popFirst()
        let color: Int
        if mode == 5, let index = rest.popFirst() {
          color = min(index, 255)
        } else if mode == 2, let r = rest.popFirst(), let g = rest.popFirst(),
          let b = rest.popFirst()
        {
          color = 0x1000000 | (min(r, 255) << 16) | (min(g, 255) << 8) | min(b, 255)
        } else {
          return
        }
        if code == 38 { style.ink = color } else { style.paper = color }
      default: break
      }
    }
  }
}

/// Keep writes asciicast v2. Only output events are displayed.
struct Recording {
  struct Event: Decodable {
    let at: Double
    let kind: String
    let text: String

    init(from decoder: Decoder) throws {
      var list = try decoder.unkeyedContainer()
      at = try list.decode(Double.self)
      kind = try list.decode(String.self)
      text = try list.decode(String.self)
    }
  }

  private let events: [Event]
  private var index = 0
  private var screen = Screen()

  init(_ cast: String) throws {
    events = try cast.split(separator: "\n").dropFirst().map {
      try JSONDecoder().decode(Event.self, from: Data($0.utf8))
    }.filter { $0.kind == "o" }
  }

  mutating func frame(at elapsed: Double) -> Screen {
    while index < events.count && events[index].at <= elapsed {
      screen.write(events[index].text)
      index += 1
    }
    return screen
  }
}
