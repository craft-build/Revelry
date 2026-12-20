# shellcheck shell=bash
# Environment for building the Rust side of Revelry for Android directly
# with cargo (type checks, clippy, tests that cross-compile):
#
#   . ./scripts/android-env.sh
#   cd src-tauri && cargo check --target aarch64-linux-android
#
# `bun tauri android dev|build` does not need this: the Tauri CLI derives
# the same variables from NDK_HOME before invoking cargo.
#
# Variables (defaults match a Homebrew install on macOS):
#   JAVA_HOME      JDK that Gradle runs on — 17 through 21
#   ANDROID_HOME   Android SDK: platforms, build-tools, platform-tools, emulator
#   NDK_HOME       Android NDK — llvm toolchain under toolchains/llvm/prebuilt

: "${JAVA_HOME:=$(brew --prefix 2>/dev/null)/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home}"
: "${ANDROID_HOME:=$HOME/Library/Android/sdk}"
: "${NDK_HOME:=$(brew --prefix 2>/dev/null)/share/android-ndk}"
export JAVA_HOME ANDROID_HOME NDK_HOME

# Point cargo and the `cc` crate at the NDK compilers for every Android
# target the Gradle project packages. 24 is the template's minSdk.
ndk_host=$(ls "$NDK_HOME/toolchains/llvm/prebuilt" 2>/dev/null | head -n 1)
ndk_bin="$NDK_HOME/toolchains/llvm/prebuilt/$ndk_host/bin"

export AR_aarch64_linux_android="$ndk_bin/llvm-ar"
export AR_armv7_linux_androideabi="$ndk_bin/llvm-ar"
export AR_i686_linux_android="$ndk_bin/llvm-ar"
export AR_x86_64_linux_android="$ndk_bin/llvm-ar"

export CC_aarch64_linux_android="$ndk_bin/aarch64-linux-android24-clang"
export CXX_aarch64_linux_android="$ndk_bin/aarch64-linux-android24-clang++"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"

export CC_armv7_linux_androideabi="$ndk_bin/armv7a-linux-androideabi24-clang"
export CXX_armv7_linux_androideabi="$ndk_bin/armv7a-linux-androideabi24-clang++"
export CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER="$CC_armv7_linux_androideabi"

export CC_i686_linux_android="$ndk_bin/i686-linux-android24-clang"
export CXX_i686_linux_android="$ndk_bin/i686-linux-android24-clang++"
export CARGO_TARGET_I686_LINUX_ANDROID_LINKER="$CC_i686_linux_android"

export CC_x86_64_linux_android="$ndk_bin/x86_64-linux-android24-clang"
export CXX_x86_64_linux_android="$ndk_bin/x86_64-linux-android24-clang++"
export CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER="$CC_x86_64_linux_android"
