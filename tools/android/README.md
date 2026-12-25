# Blood Terminal for Android

The sessions of your computer on a phone: a WebView of the page `keep serve`
answers with (`bterm ctl share --listen ADDRESS:PORT`), with three things a
browser tab lacks.

- Pairing: scan the code with the camera and share the link to the app, or paste
  it. The address holds the key; it stays in the app's private settings.
- Notifications when a session starts to need you, stops or is done. They come
  only while Android keeps the app running: there is no push service.
- The share sheet: text shared to the app is typed at the prompt, without Enter;
  the page's Share button sends what is on the screen to another app.

`bash build.sh` (Linux) tests the logic and builds an APK signed with a key made
for that run. It has been built and its logic tested; it has not been run on a
device or an emulator.
