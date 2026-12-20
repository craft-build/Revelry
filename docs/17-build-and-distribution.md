# Build and Distribution

## Prerequisites

### macOS

- Xcode Command Line Tools: `xcode-select --install`
- Rust: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`
- Bun: `curl -fsSL https://bun.sh/install | bash`

### Linux (Ubuntu/Debian)

- System dependencies:
  ```bash
  sudo apt install build-essential pkg-config libssl-dev \
    libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev \
    librsvg2-dev file
  ```
- Rust and Bun (same as macOS)

### Windows

- Visual Studio Build Tools 2022 (with C++ build tools workload)
- WebView2 (bundled by Tauri; pre-installed on Windows 11)
- Rust: `winget install Rustlang.Rustup`
- Bun: `powershell -c "irm bun.sh/install.ps1 | iex"`

### Android

- The [Tauri v2 Android prerequisites](https://v2.tauri.app/start/prerequisites/#android): Android Studio (or the SDK command-line tools), an NDK (side by side), and a JDK 17–21.
- SDK packages the generated project compiles against: `platforms;android-37` and `build-tools;37.0.0` (Gradle installs missing ones itself when the licenses are accepted).
- Environment variables the Tauri CLI reads: `ANDROID_HOME`, `NDK_HOME`, `JAVA_HOME`. On macOS with Homebrew:

  ```sh
  export ANDROID_HOME=$HOME/Library/Android/sdk
  export NDK_HOME=$(brew --prefix)/share/android-ndk
  export JAVA_HOME=$(brew --prefix)/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home
  ```

- Rust targets: `rustup target add aarch64-linux-android` (add `armv7-linux-androideabi`, `i686-linux-android`, `x86_64-linux-android` for a universal APK).

## Building Locally

```bash
# Install frontend dependencies
bun install

# Development mode
bun run tauri:dev

# Production build (platform-native output)
bun run tauri:build
```

Build outputs:

- **macOS:** `src-tauri/target/release/bundle/dmg/Revelry_0.1.0_x64.dmg`
- **Linux:** `src-tauri/target/release/bundle/appimage/Revelry_0.1.0_amd64.AppImage`
- **Windows:** `src-tauri/target/release/bundle/nsis/Revelry_0.1.0_x64-setup.exe`

### Android tablets

The Android Studio project in `src-tauri/gen/android` is checked in; `bun run android:init` only regenerates it when it is missing. Build and install on a connected tablet or emulator:

```bash
bun run android:dev   # dev build with hot reload (debug-signed)
bun run android:apk   # src-tauri/gen/android/app/build/outputs/apk/universal/release/
bun run android:aab   # Play Store bundle under .../outputs/bundle/universalRelease/
```

All three build the `aarch64` target, which covers every arm64 tablet. Android refuses to install an unsigned APK with nothing but "App not installed", so release builds are signed from `src-tauri/gen/android/app/keystore.properties` (gitignored) when it exists — create it once with `./scripts/android-keystore.sh`, which generates `gen/android/revelry-release.jks` and the properties file. Without it Gradle writes `app-universal-release-unsigned.apk` instead. Back the keystore up: every Play Store update must be signed with the same key. For a Rust-only check without Gradle, source `scripts/android-env.sh` first so cargo picks up the NDK compilers:

```bash
. ./scripts/android-env.sh
(cd src-tauri && cargo check --target aarch64-linux-android)
```

What is Android-specific in the code is summarised in `AGENTS.md` → “Android tablets”: paths and database start-up, the Keystore-backed key store, `content://` file IO, and the sub-`lg` drawer layout.

## CI/CD Pipeline

Builds for Linux (AppImage) and Windows (NSIS) run on GitLab CI when a `v*.*.*` tag is pushed. macOS DMG is built locally.

### Triggering a Release

```bash
git tag v0.1.0
git push origin v0.1.0
```

This triggers:

1. Linux AppImage build (Ubuntu Docker executor)
2. Windows NSIS build (Windows shared runner)
3. GitLab Release creation with download links

Upload the macOS DMG manually to the GitLab Release after building locally.

### Manual Build Trigger

Navigate to CI/CD → Pipelines in GitLab and click "Run pipeline" for manual builds.

## Distribution Notes

### Code Signing (Not Implemented in v1)

This release is unsigned. Users will see OS warnings on first launch:

- **macOS:** Right-click the app → Open → Open (bypasses Gatekeeper)
  Alternatively: System Preferences → Privacy & Security → Open Anyway
- **Windows:** Click "More info" → "Run anyway" to bypass SmartScreen
- **Linux:** `chmod +x Revelry_*.AppImage && ./Revelry_*.AppImage`

### Platform Notes

- **SQLite:** Statically compiled via rusqlite `bundled` feature — no external dependency
- **WebView:** Tauri uses the system WebView (WebKit on macOS/Linux, WebView2 on Windows, Android System WebView on Android — tablets need a current one; the app targets minSdk 24)
- **Icons:** All icon formats (PNG, ICO, ICNS) bundled in `src-tauri/icons/`; the Android mipmaps in `src-tauri/icons/android` are copied into `gen/android/app/src/main/res`
