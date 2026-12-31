#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
app="$PWD/build/BloodTerminal.app"
mkdir -p "$app"
plutil -lint Info.plist PrivacyInfo.xcprivacy
cp PrivacyInfo.xcprivacy "$app/"
plutil -convert binary1 -o "$app/Info.plist" Info.plist
xcrun --sdk iphoneos swiftc -swift-version 6 -parse-as-library \
    -target arm64-apple-ios17.0 -sdk "$(xcrun --sdk iphoneos --show-sdk-path)" \
    -module-cache-path "$PWD/build/modules" -Osize -whole-module-optimization \
    -Xlinker -no_adhoc_codesign Sources/*.swift -o "$app/BloodTerminal"
file "$app/BloodTerminal"
widget="$app/PlugIns/KeepActivity.appex"
mkdir -p "$widget"
plutil -lint Widget/Info.plist
plutil -convert binary1 -o "$widget/Info.plist" Widget/Info.plist
xcrun --sdk iphoneos swiftc -swift-version 6 -parse-as-library -application-extension \
    -target arm64-apple-ios17.0 -sdk "$(xcrun --sdk iphoneos --show-sdk-path)" \
    -module-cache-path "$PWD/build/modules" -Osize -whole-module-optimization \
    -Xlinker -no_adhoc_codesign Sources/Live.swift Widget/KeepWidget.swift -o "$widget/KeepWidget"
file "$widget/KeepWidget"
