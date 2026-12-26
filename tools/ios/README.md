# Blood Terminal for iPhone and iPad

This SwiftUI app drives the sessions and plays the recordings offered by
`keep serve`. It uses the same sealed requests as the web share page. The
computer runs the programs. Closing the app leaves them running.

## Pair a computer

1. On a trusted network, run `bterm ctl share --listen 0.0.0.0:8477` or
   `keep serve --listen 0.0.0.0:8477`. Binding a specific LAN address also
   works. The default loopback listener is reachable only from the computer.
2. In the app, scan the QR code on supported devices or paste the entire link.
   Check the displayed computer and tap **Connect**. Allow local network access.
   If pairing fails, check that both clocks agree within two minutes.
3. Select a session. **Type** sends one line without a Return. Press **enter**
   explicitly to submit it. The key strip also includes arrows, Escape, Tab,
   Backspace, page keys and Ctrl-C. The share button exports the visible text.
4. Select a recording to play it. A link ending in `#KEY:NAME.cast` opens that
   recording. Choose a session to resume typing.
5. The bell enables local alerts for blocked, stopped and completed sessions.
   Status updates run while the app is active. There is no push service,
   background polling or Live Activity.
6. **Disconnect and forget** removes the device's saved link and closes its
   connection. The computer's share and any other copies of the link stay
   active. Stop the server to stop sharing.

## Transport and storage

Treat the link like a password. The app authenticates a session-list response
before saving the link in the device's unlocked-only, device-local Keychain.
It sends only sealed POST bodies to the paired computer's `/call` endpoint,
uses an ephemeral URL session and refuses redirects. It never loads scripts
or pages from the computer. The fragment containing the 64 lowercase hex
digits stays out of the request URL.

Use HTTPS for public hosts. For direct Keep links the app accepts HTTP on
private IPv4, link-local IPv4, loopback and `.local` hosts. The [local network
setting](https://developer.apple.com/documentation/bundleresources/information-property-list/nsapptransportsecurity/nsallowslocalnetworking)
and [IPv4 range exceptions](https://developer.apple.com/documentation/BundleResources/Information-Property-List/NSAppTransportSecurity/NSExceptionDomains)
in Info.plist cover those LAN connections. Global arbitrary loads are disabled.

## Verify on macOS

Run these from `tools/ios` with Xcode, Swift 6 and the iPhoneOS SDK selected.

```sh
bash test.sh
KEEP_BIN="$PWD/../keep/keep" bash test.sh
bash build.sh
```

The first command checks link parsing, host restrictions, input, notifications,
screen colors and recording playback on the Mac. Set `KEEP_BIN` to an absolute
path to a built macOS Keep executable for the second command. This also
starts a disposable shell and a loopback share, tests all six operations
against Keep, and cleans up the temporary directory. It leaves your existing
sessions and Keychain alone.

The build produces an unsigned arm64 app at `build/BloodTerminal.app` for
iOS and iPadOS 17 or newer. The script performs no signing or installation.
A device installation needs an Apple signing identity and provisioning.
Camera scanning, Keychain access, notifications and the SwiftUI layout still
need a signed device check.
