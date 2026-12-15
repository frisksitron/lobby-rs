# Lobby Mobile (Android)

Kotlin Multiplatform + Compose Multiplatform app over `crates/lobby-ffi` (UniFFI).

## Prerequisites

- JDK 21.
- Android SDK (`platforms;android-37.2`, `build-tools;37.0.0`, `ndk;28.2.13676358`, `platform-tools`).
- Set `sdk.dir` in `mobile/local.properties` or `ANDROID_HOME`.
- Rust targets:
  - Physical Android phones (`arm64-v8a`, default): `rustup target add aarch64-linux-android`
  - Android x86_64 emulator: `rustup target add x86_64-linux-android`
- UniFFI Kotlin generator (pinned to match `uniffi = 0.29.4`): `cargo install --locked gobley-uniffi-bindgen --version 0.3.7`.

## Building

Physical phone (`arm64-v8a`, default):

```sh
cd mobile
./gradlew :androidApp:assembleDebug
```

Fast x86_64 emulator build:

```sh
cd mobile
./gradlew :androidApp:assembleDebug -PlobbyAbis=x86_64
```

Universal debug APK (`arm64-v8a` + `x86_64`):

```sh
cd mobile
./gradlew :androidApp:assembleDebug -PlobbyAbis=arm64-v8a,x86_64
```

## Running and testing on an Android emulator

1. Install the emulator and an API 36 x86_64 system image (one time):

   ```sh
   sdkmanager "emulator" "system-images;android-36;google_apis;x86_64"
   avdmanager create avd --force -n lobby-dev -k "system-images;android-36;google_apis;x86_64" -d "pixel_10"
   ```

2. Boot the emulator (headless for automated testing, or omit `-no-window` to view it):

   ```sh
   emulator -avd lobby-dev -no-window -gpu swiftshader_indirect -no-boot-anim -no-audio -no-snapshot-save
   ```

3. Start a local `lobby-server` (with `log_codes = true` under `[smtp]` in `lobby.toml`, or Mailpit; e.g. HTTP on `18080`, SFU TCP on `51001`), then forward both ports into the emulator so chat and Voice (ICE-TCP) connect:

   ```sh
   adb reverse tcp:18080 tcp:18080
   adb reverse tcp:51001 tcp:51001
   ```

   Debug builds enable `allowHttp = true` automatically so `http://127.0.0.1:18080` works over `adb reverse`. Release builds always require HTTPS.

4. Install and launch:

   ```sh
   adb install -r mobile/androidApp/build/outputs/apk/debug/androidApp-debug.apk
   adb shell am start -n io.github.frisksitron.lobby/io.github.frisksitron.lobby.android.MainActivity
   ```

5. Capture screenshots and UI hierarchy for inspection:

   ```sh
   adb shell screencap -p /sdcard/screen.png
   adb pull /sdcard/screen.png ./screen.png
   adb shell uiautomator dump /sdcard/ui.xml
   ```
