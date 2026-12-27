# Blood Terminal for Android

The sessions of your computer on a phone: a WebView of the page `keep serve`
answers with (`bterm ctl share --listen ADDRESS:PORT`), with three things a
browser tab lacks.

- Run `keep serve --pair --listen ADDRESS:PORT`. Scan the code with the camera
  and share the link to the app, or paste it. Confirm the host. The code expires
  in ten minutes and works once. The issued credential stays in private settings.
  Find the device ID under **Alerts** for `keep mobile revoke ID`. Old shared
  links remain compatible. For computers on multiple networks, use
  [alternate addresses](../keep/README.md#pair-one-phone). Confirm all listed
  addresses. The app keeps the first one that authenticates the invitation.
- Notifications for blocked, stopped and completed sessions. Grant notification
  permission and tap **Monitor while away** to keep a native foreground service
  polling the paired machine every four seconds, including when the WebView
  is paused. The ongoing notification shows session and waiting counts.
  A waiting prompt can receive Allow or Deny from its notification or the
  session page. These send `y` or `n` and Return. Read the terminal first.
  Stop monitoring from the notification or the app. Back unpairs.
  Tap **Alerts** to choose needs-attention and turn-finished notifications,
  live session counts, and the three timing intervals. The default delays
  are 30 seconds when viewing, 60 seconds after computer terminal input,
  and 180 seconds of live counts after work stops. When counts are hidden
  Android still requires an indicator while the monitor runs.
  On Android 16 and newer, active counts request
  [Live Update promotion](https://developer.android.com/develop/ui/views/notifications/live-update).
  The user and the OS control promotion. A waiting prompt adds authenticated
  Allow and Deny actions on Android 12 and newer. Older devices show ordinary
  notification actions.
  After a system process reclaim Android can restart the foreground service
  using the saved pairing. Force-stop, explicit Stop, device restart and
  system limits can interrupt monitoring. Start it again in the app if needed.
  Monitoring needs a route to Keep and uses no FCM credentials.
- The share sheet: text shared to the app is typed at the prompt, without Enter;
  the page's Share button sends what is on the screen to another app.

`bash build.sh` (Linux) tests the logic and builds an APK signed with a key made
for that run. It has been built and its logic tested; it has not been run on a
device or an emulator.

Use a trusted network or HTTPS. A party who can modify the HTTP page can
also change its JavaScript. The native monitor uses sealed calls and refuses
redirects. The pairing link grants full session control.

For a disposable build, run `bash build.sh --prepare` to install the public
dependencies, then `bash build.sh` in the same environment with networking
disabled. Keep the trial APK private. Its one-use signing identity cannot
upgrade a previous installation.
