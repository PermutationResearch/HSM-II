# Blood Chat for iPhone and iPad

This SwiftUI app drives the sessions and plays the recordings offered by
`keep serve`. It uses the same sealed requests as the web share page. The
computer runs the programs. Closing the app leaves them running.

## Pair a computer

1. On a trusted network, use **Pair phone** in the Blood Chat session
   manager with the Mac's LAN address and port. This selects the same keeper
   profile as the desktop. Standalone Keep users can run
   `keep serve --pair --listen LAN_ADDRESS:8477` with their own LAN address.
   The code works once for ten minutes. The bell shows the issued device ID
   for `keep mobile revoke ID`. Ordinary `keep serve` and `bterm ctl share`
   links still work as shared credentials. Binding a specific LAN address also
   works. The default loopback listener is reachable only from the computer.
2. In the app, scan the QR code on supported devices or paste the entire link.
   Check the displayed computer and tap **Connect**. Allow local network access.
   For computers on multiple networks, [add alternate addresses](../keep/README.md#pair-one-phone)
   to the invitation and check each destination before connecting. The first
   authenticated address wins. If pairing fails, check that both clocks agree
   within two minutes.
3. Select a session. **Type** sends one line without a Return. Press **enter**
   explicitly to submit it. The key strip also includes arrows, Escape, Tab,
   Backspace, page keys and Ctrl-C. The share button exports the visible text.
4. Select a recording to play it. A link ending in `#KEY:NAME.cast` opens that
   recording. Choose a session to resume typing.
5. Tap the bell to enable alerts. Choose **Needs attention**, **Turn finished**
   or **Live Activity** and adjust the delays. The phone defaults to a
   30-second wait while viewing, 60 seconds of quiet after input on the
   computer and three minutes of Live Activity after work stops.
   The app requests an activity when leaving it during active work and
   dismisses it on return. Remote updates and timed dismissal while away
   require the APNs sender. Without it, the last status expires after two
   minutes. On iOS 17.2 or later the app also registers an
   [ActivityKit push-to-start token](https://developer.apple.com/documentation/activitykit/activity/pushtostarttokenupdates)
   in the background so the computer can start an activity when work begins
   later. If iOS wakes the app with the Keychain locked, the update token
   may have to wait for unlock and a connection to Keep.
   Allow or Deny answers a waiting terminal with `y` or `n` and Return. A Live Activity link opens
   a confirmation and checks that the same prompt is still waiting. Read
   the terminal before answering. A blocked report can also mean a question.
   The app updates while open. For background alerts and Live Activity
   updates, sign with the Push Notifications capability and configure the
   [Keep APNs sender](../keep/README.md#phone-alerts). The phone still
   needs a route to the paired computer to reply.
6. **Disconnect and forget** removes the device's saved link and closes its
   connection. The computer's share and any other copies of the link stay
   active. Stop the server to stop sharing.

## Chat and terminal behavior

The bundled desktop keeper responds to a `screen` request with the
`blood-chat/1` data field when the selected session has a committed OMP dock.
It returns submitted user messages, replies, tool names with status, and
errors. It omits private editor state, tool bodies and thinking. Older keepers
and ordinary sessions still return terminal text. Recording playback uses the
terminal view.

Drafts are isolated by session while connected. They are discarded when
the paired view closes. Type sends one sanitized line, leaving Return separate.
The app asks for confirmation before sending Enter in chat. This can submit
text already present in the desktop editor. Review that editor before sending.

## Apple builds

Open `BloodChat.xcodeproj` in Xcode and select the shared **BloodChat** scheme.
It builds the iOS 17+ app and embeds the KeepWidget Live Activity extension.
Both targets retain the existing identifiers and version 1.0 (1). The
`build.sh` output is a local compiler smoke test. Its unsigned app cannot be
installed via TestFlight.

Before distributing, install the iOS platform and matching simulator runtime
for Xcode. Confirm that the Apple Developer Program team owns
`ca.hsm.bterm.ios` and `ca.hsm.bterm.ios.activity`. Set that team for both
targets, confirm an App Store Connect app record, and choose an unused build
number in both Info.plist files. Test on a signed device, including pairing,
reconnect, foreground input, error recovery, VoiceOver and Dynamic Type.
Verify privacy and encryption disclosures with the account owner. Remote
notifications additionally require the push capability and a configured APNs
sender. The project does not provision capabilities or credentials.

For an internal beta, use Product → Archive for a generic iOS device.
Validate the signed archive and choose TestFlight Internal Only in Organizer.
Confirm processing status and the intended tester group in App Store Connect.
No repository build script enrolls, signs in or uploads.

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
starts a disposable shell and a loopback share, tests sessions, clips, terminal input, registration and approvals
against Keep, and cleans up the temporary directory. It leaves your existing
sessions and Keychain alone.

The build produces an unsigned arm64 app and embedded WidgetKit extension under
`build/BloodTerminal.app` for
iOS and iPadOS 17 or newer. The script performs no signing or installation.
A device installation needs an Apple signing identity and provisioning.
Camera scanning, Keychain access, notifications and the SwiftUI layout still
need a signed device check.

## Portable client tests on Debian 12 x86_64

Use a fresh build machine with several GiB of free disk. Install Debian's
`binutils git gnupg curl ca-certificates libc6-dev libcurl4-openssl-dev
libedit2 libgcc-12-dev libncurses-dev libpython3-dev libsqlite3-dev
libstdc++-12-dev libxml2-dev libz3-dev pkg-config tzdata zlib1g-dev`.
Only the preparation step downloads files. Keep the same `SWIFT_TOOLS`
directory (defaults to `$HOME/keep-swift`) for both steps.

```sh
bash test-linux.sh --prepare
KEEP_BIN=/absolute/path/to/keep bash test-linux.sh
```

The first step verifies the signed Swift 6.0.3 toolchain and pinned
swift-crypto 3.3.0 archive. The second compiles the same client, screen
and fixtures with Swift Crypto and FoundationNetworking. It can run
offline with loopback enabled. UIKit, WidgetKit, camera and Keychain
still require Apple platforms.
