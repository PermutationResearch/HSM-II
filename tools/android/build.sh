#!/usr/bin/env bash
# Tests the app's logic and builds its APK on a Linux machine that may be thrown
# away. It takes no licence to be accepted: the resource packer and signer are
# Debian's, the compiler to Dalvik is R8 (BSD) and the Android classes to compile
# against are Robolectric's build of the open sources (Apache 2), each checked by
# its digest. The APK is signed with a key made here and thrown away, so it is for
# trying and not for a store.
set -euo pipefail
[ "$(uname)" = Linux ] || { echo "for a Linux machine only"; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
out=${OUT:-$HOME/android-out}
tools=${ANDROID_TOOLS:-$HOME/android-tools}
mkdir -p "$out/classes" "$out/test" "$tools"
for p in aapt:aapt apksigner:apksigner zipalign:zipalign javac:default-jdk-headless zip:zip; do
  command -v "${p%:*}" >/dev/null || { sudo apt-get update >/dev/null && sudo apt-get install -y "${p#*:}" >/dev/null; }
done
[ -f /usr/share/android-framework-res/framework-res.apk ] || sudo apt-get install -y android-framework-res >/dev/null

fetch() { # FILE URL SHA256
  [ -f "$tools/$1" ] || curl -fsSL -o "$tools/$1" "$2"
  echo "$3  $tools/$1" | sha256sum -c --quiet
}
fetch r8.jar https://dl.google.com/android/maven2/com/android/tools/r8/8.5.35/r8-8.5.35.jar 4733945987ee0a840fafc34080b135259e01678412e07212b23f706334290294
fetch android.jar https://repo1.maven.org/maven2/org/robolectric/android-all/14-robolectric-10818077/android-all-14-robolectric-10818077.jar 6be2218c6a53fe3c57bc22ebdc723edcb7270a8a6f187545708aa5c0ed813977

if [[ ${1:-} == --prepare ]]; then exit 0; fi

javac -d "$out/test" "$here/src/ca/hsm/bterm/Logic.java" "$here/test/LogicTest.java"
java -ea -cp "$out/test" LogicTest

javac -nowarn --release 11 -cp "$tools/android.jar" -d "$out/classes" "$here"/src/ca/hsm/bterm/*.java
java -cp "$tools/r8.jar" com.android.tools.r8.D8 --release --min-api 26 --lib "$tools/android.jar" --output "$out" $(find "$out/classes" -name '*.class')
aapt package -f -M "$here/AndroidManifest.xml" -I /usr/share/android-framework-res/framework-res.apk -F "$out/unsigned.apk"
(cd "$out" && zip -q unsigned.apk classes.dex)
zipalign -f 4 "$out/unsigned.apk" "$out/aligned.apk"
rm -f "$out/trial.keystore"
keytool -genkeypair -keystore "$out/trial.keystore" -storepass trial-only -keypass trial-only -alias trial -keyalg RSA -keysize 2048 -validity 30 -dname CN=trial >/dev/null 2>&1
apksigner sign --ks "$out/trial.keystore" --ks-pass pass:trial-only --out "$out/blood-terminal.apk" "$out/aligned.apk"
apksigner verify "$out/blood-terminal.apk"
rm -f "$out/trial.keystore"
aapt dump badging "$out/blood-terminal.apk" | sed -n '1,3p'
ls -l "$out/blood-terminal.apk" | awk '{ print $5 " bytes" }'
