#!/usr/bin/env bash
# shellcheck shell=bash
# Creates the release keystore Revelry's Android build signs with, plus the
# keystore.properties that gen/android/app/build.gradle.kts reads it from.
# Both live under src-tauri/gen/android and are gitignored.
#
#   ./scripts/android-keystore.sh                              # prompts for a password
#   REVELRY_KEYSTORE_PASSWORD=... ./scripts/android-keystore.sh
#
# Back the keystore up somewhere safe: every Play Store update has to be
# signed with this key, and losing it means a new listing. To rotate it,
# delete src-tauri/gen/android/revelry-release.jks and run this again.
set -euo pipefail

cd "$(dirname "$0")/.."

: "${JAVA_HOME:=$(brew --prefix 2>/dev/null)/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home}"
keytool="$JAVA_HOME/bin/keytool"

project=src-tauri/gen/android
keystore="$PWD/$project/revelry-release.jks"
alias_name=revelry
password="${REVELRY_KEYSTORE_PASSWORD:-}"

if [ ! -x "$keytool" ]; then
  echo "keytool not found at $keytool — set JAVA_HOME to a JDK" >&2
  exit 1
fi
if [ -e "$keystore" ]; then
  echo "$keystore already exists; delete it first to create a new one" >&2
  exit 1
fi
if [ -z "$password" ]; then
  read -rsp "Keystore password: " password
  echo
fi

"$keytool" -genkeypair -v \
  -keystore "$keystore" \
  -storetype PKCS12 \
  -alias "$alias_name" \
  -keyalg RSA -keysize 4096 -validity 10000 \
  -storepass "$password" -keypass "$password" \
  -dname "CN=Revelry, O=Revelry"

cat >"$project/app/keystore.properties" <<EOF
storeFile=$keystore
storePassword=$password
keyAlias=$alias_name
keyPassword=$password
EOF

echo "Wrote $project/app/keystore.properties. Release builds are signed now: bun run android:apk"
