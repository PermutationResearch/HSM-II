// Floating panel host for company-os-attune's native-host overlay mode.
//
// Native hosts (the ChatGPT/Codex desktop app is Swift + Sparkle, no Chromium) expose no
// DevTools endpoint, so the CDP injection path cannot exist for them. This tiny AppKit app
// is the adaptation: an always-on-top, non-activating panel with a WKWebView pointed at the
// sidecar's loopback overlay page. It renders the same attunement the CDP path injects.
//
// Lifecycle: the sidecar owns this process. It is spawned with a pipe as stdin and quits on
// stdin EOF, so it can never outlive the sidecar. The status-bar item ("◧") toggles the
// panel; closing the panel hides it rather than quitting.
//
// Built on demand by `ensureOverlayHostBinary` (src/overlay.ts) via `xcrun swiftc`.

import AppKit
import WebKit

final class OverlayDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate {
    let url: URL
    let title: String
    var panel: NSPanel!
    var statusItem: NSStatusItem!

    init(url: URL, title: String) {
        self.url = url
        self.title = title
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        let panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 380, height: 640),
            styleMask: [.titled, .closable, .resizable, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        panel.title = title
        panel.level = .floating
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        panel.isReleasedWhenClosed = false
        panel.hidesOnDeactivate = false
        panel.becomesKeyOnlyIfNeeded = true
        panel.isMovableByWindowBackground = false
        panel.setFrameAutosaveName("company-os-attune-overlay")
        panel.delegate = self

        let webView = WKWebView(frame: panel.contentView!.bounds)
        webView.autoresizingMask = [.width, .height]
        panel.contentView!.addSubview(webView)
        webView.load(URLRequest(url: url))

        self.panel = panel
        panel.orderFrontRegardless()

        let statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        statusItem.button?.title = "◧"
        statusItem.button?.toolTip = title
        statusItem.button?.target = self
        statusItem.button?.action = #selector(togglePanel)
        self.statusItem = statusItem

        watchStdinForEOF()
    }

    // The close button hides the panel; the sidecar (or stdin EOF) is what quits us.
    func windowShouldClose(_ sender: NSWindow) -> Bool {
        sender.orderOut(nil)
        return false
    }

    @objc func togglePanel() {
        if panel.isVisible {
            panel.orderOut(nil)
        } else {
            panel.orderFrontRegardless()
        }
    }

    private func watchStdinForEOF() {
        DispatchQueue.global(qos: .utility).async {
            let stdin = FileHandle.standardInput
            while true {
                let chunk = stdin.availableData
                if chunk.isEmpty { break } // EOF: the sidecar is gone
            }
            DispatchQueue.main.async { NSApp.terminate(nil) }
        }
    }
}

func argumentValue(_ name: String) -> String? {
    let arguments = CommandLine.arguments
    guard let index = arguments.firstIndex(of: name), index + 1 < arguments.count else { return nil }
    return arguments[index + 1]
}

guard
    let rawUrl = argumentValue("--url"),
    let url = URL(string: rawUrl),
    let host = url.host, host == "127.0.0.1" || host == "localhost"
else {
    FileHandle.standardError.write(Data("usage: OverlayHost --url http://127.0.0.1:PORT/t/TOKEN/ [--title TITLE]\n".utf8))
    exit(2)
}

let app = NSApplication.shared
let delegate = OverlayDelegate(url: url, title: argumentValue("--title") ?? "Company OS")
app.delegate = delegate
app.setActivationPolicy(.accessory)
app.run()
