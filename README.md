# Typologue application

Typologue is an offline-first multilingual typing and reading application. Both the Web (TypeScript + Vite) and Flutter frontends run in Tauri v2 (and in portable browser mode via `typologue-daemon`) and share one Rust engine and local SQLite profile store.

This repository is completely self-contained:
- Build-essential assets (`i18n`, default configs, IPA font, KanjiVG component table, and core grammar/romaji rule schemas) live inside `shared/`.
- Default builds ship **without any bundled corpus or language pack** (`packless` startup). Users can import articles directly or optionally install `.typopack` language packs, offline models, and voice packs from the `resources` repository at runtime via **Resources -> Import**.
- Automated CI builds for all **2 frontends (`web`, `flutter`) × 5 platforms (`linux`, `macos`, `windows`, `android`, `ios`)** with pinned SDK versions live in `.github/workflows/build.yml`.

## Linux setup

These commands assume Debian 13 on x86_64, Node.js 22 or newer, and Python 3.11 or newer. Run them from the repository root.

### System packages

```sh
sudo apt-get update
sudo apt-get install -y build-essential pkg-config libwebkit2gtk-4.1-dev \
  libayatana-appindicator3-dev librsvg2-dev libssl-dev fonts-noto-cjk cmake ninja-build \
  open-jtalk open-jtalk-mecab-naist-jdic python3-venv zstd curl \
  xvfb xauth webkit2gtk-driver
```

### User toolchains

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs -o /tmp/typologue-rustup.sh
sh /tmp/typologue-rustup.sh -y --profile minimal --default-toolchain 1.100.1 --no-modify-path
. "$HOME/.cargo/env"
cargo install tauri-driver --version 2.2.0 --locked -j 2

typologue_tools="$HOME/.local/share/typologue"
mkdir -p "$typologue_tools"
git clone --depth 1 --branch 3.50.2 https://github.com/flutter/flutter.git "$typologue_tools/flutter"
export TYPOLOGUE_FLUTTER="$typologue_tools/flutter/bin/flutter"
"$TYPOLOGUE_FLUTTER" precache --web --no-linux --no-android
```

### Project-local inputs and packages

Install the frontend tooling from the lockfile. No external `resources` or `docs` checkout is required to build or run the app. For Flutter builds, `build.mjs` automatically downloads and checksum-verifies the pinned `NotoSansCJKsc-Regular.otf` font into `shared/fonts/` if it is not already cached locally (or run `node scripts/fetch_flutter_fonts.mjs` explicitly).

```sh
npm ci
```

## macOS setup

Install the Xcode Command Line Tools and make Git, Node.js 22 or newer, and `rustup` available on `PATH`. Run the following from the repository root. [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/#macos)

```sh
xcode-select --install
rustup toolchain install 1.100.1 --profile minimal --component rustfmt
npm ci
```

For the Flutter frontend, prepare the pinned SDK and set its executable in the build environment.

```sh
typologue_tools="$HOME/.local/share/typologue"
mkdir -p "$typologue_tools"
git clone --depth 1 --branch 3.50.2 https://github.com/flutter/flutter.git "$typologue_tools/flutter"
export TYPOLOGUE_FLUTTER="$typologue_tools/flutter/bin/flutter"
"$TYPOLOGUE_FLUTTER" precache --web
```

## Windows setup

Install the Visual Studio C++ Build Tools with the Desktop development with C++ workload and the Microsoft Edge WebView2 Runtime. Make Git, Node.js 22 or newer, and `rustup` available on `PATH`. Run the following in PowerShell from the repository root. [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/#windows)

```powershell
rustup toolchain install 1.100.1 --profile minimal --component rustfmt
npm.cmd ci
```

For the Flutter frontend, initialize the Flutter web cache with the pinned SDK. The build wrapper runs that prepared SDK through Dart so paths are passed as native arguments.

```powershell
$typologueTools = Join-Path $env:LOCALAPPDATA 'TypologueTools'
New-Item -ItemType Directory -Force $typologueTools | Out-Null
$typologueFlutter = Join-Path $typologueTools 'flutter'
git clone --depth 1 --branch 3.50.2 https://github.com/flutter/flutter.git $typologueFlutter
$env:TYPOLOGUE_FLUTTER = Join-Path $typologueFlutter 'bin\flutter.bat'
& $env:TYPOLOGUE_FLUTTER precache --web
```

### External language packs

Language packs are never bundled into the application. Builds stage only the UI assets (`generated/ui`) and start cleanly with zero bundled corpus; users import `.typopack` language packs optionally at runtime via **Resources -> Import** (or pass `--pack PATH` / `TYPOLOGUE_PACK_DIR` for local development).

## Build and run

Run the same commands from `app/` on each desktop host. In PowerShell, use `npm.cmd` in place of `npm` if your execution policy disables the npm script shim.

```sh
npm run build -- web
npm run build -- flutter
```

The build stages a single UI asset directory for Tauri. The two frontends share one application identifier and the same app-local study data location. Choose either package when installing. Output goes into `artifacts/web/release/` or `artifacts/flutter/release/`, with `--debug` using `debug/` instead. Pass `--no-bundle` to publish the standalone executable without an installer.

| Build host | Packaged output | Standalone executable |
| --- | --- | --- |
| Linux | Debian archive `.deb` | `typologue` |
| macOS | `Typologue.app` and a `.dmg` disk image | `typologue` |
| Windows | NSIS setup `.exe` | `typologue.exe` |

For a local macOS run, open the staged `Typologue.app`. For distribution, follow the applicable platform signing and notarization steps. [Tauri macOS distribution](https://v2.tauri.app/distribute/macos-application-bundle/) · [Tauri Windows installer](https://v2.tauri.app/distribute/windows-installer/)

```sh
artifacts/web/release/typologue
artifacts/flutter/release/typologue
```

### Android

Provide a JDK, Android SDK Platform 36, Android SDK Build Tools 35.0.0, and NDK r30 (`ndk;30.0.16248370`). Install the NDK under the SDK's `ndk/30.0.16248370` directory and point `NDK_HOME` there. Set `JAVA_HOME` and `ANDROID_HOME` to the JDK and SDK installations. Install the Rust target for the intended ABI with `rustup target add aarch64-linux-android` or `rustup target add x86_64-linux-android`. Prepare the same Flutter web inputs used by desktop builds. [Tauri Android prerequisites](https://v2.tauri.app/start/prerequisites/#android)

```sh
npm run build -- web --android --debug
npm run build -- flutter --android --debug
```

Android requires Android 11 or later. Builds default to ARM64 and accept `TYPOLOGUE_ANDROID_TARGET=x86_64` for an x86-64 emulator. Find the APK under `artifacts/android/<frontend>/<profile>/` and use `adb install <apk>` for a local debug install. Omit `--debug` to build a release APK for signing before distribution. Both frontends share the Android application ID. [Tauri Android signing](https://v2.tauri.app/distribute/sign/android/)

The Web build runs on the stock Android 11 WebView. The Flutter build requires an Android System WebView that can compile the bundled CanvasKit renderer under the app's content security policy. At startup, Flutter's Android launcher checks WebAssembly support and displays a localized update notice if the check fails. Install the latest WebView available for your device and reopen Typologue. Android verification (`typologue-docs: content/verification/android.md`)

The first launch starts cleanly without any bundled language pack; users can paste or import texts directly or install `.typopack` language packs via **Resources -> Import resource**. Pack audio is available offline once a pack is imported, and system speech uses installed offline voices for the passage language when available.

To include dedicated offline sentence translation, build the CTranslate2 and SentencePiece runtime for the APK's ABI. Use CMake 3.24 or later, Ninja, `patch`, a host C++20 compiler, and the Android NDK above. Run these commands from `app/`.

```sh
translation_sources="$PWD/artifacts/mobile-translation/sources"
mkdir -p "$translation_sources"
git clone --branch v4.9.2 https://github.com/OpenNMT/CTranslate2 "$translation_sources/CTranslate2"
git -C "$translation_sources/CTranslate2" submodule update --init --recursive -- \
  third_party/cpu_features third_party/ruy third_party/spdlog
git clone --branch v0.2.3 https://github.com/google/sentencepiece "$translation_sources/sentencepiece"
bash scripts/build_android_translation.sh "$translation_sources/CTranslate2" \
  "$translation_sources/sentencepiece" "$NDK_HOME" aarch64-linux-android
export TYPOLOGUE_ANDROID_TRANSLATION_ROOT="$PWD/artifacts/mobile-translation/android"
npm run build -- web --android --debug
```

For an x86-64 emulator, build the archive for `x86_64-linux-android` and pass `TYPOLOGUE_ANDROID_TARGET=x86_64` to the APK build. The same archive works with the Flutter build. On the device, open **Resources**, select **Import resource**, and pick a compatible local `.tar` from Files. Confirm the direction and size, then choose **Restart and use model** to reload Typologue in place. The model appears under Resources and Storage Management. Build without `TYPOLOGUE_ANDROID_TRANSLATION_ROOT` for the starter pack's authored and corpus translations. [Portable model archive example](#desktop-dedicated-sentence-translation)

The [mobile offline neural speech setup](#mobile-offline-neural-speech) builds a separate runtime for managed voice archives.

Use the [mobile offline language model setup](#mobile-offline-language-models) to add overview generation, contextual analysis and shared model translation.

### iOS and iPadOS

Use macOS with Xcode selected and initialized. The Tauri project generator uses XcodeGen, libimobiledevice and CocoaPods. Use the pinned Rust and Node.js toolchains and prepare the same frontend inputs as for desktop. [Tauri iOS prerequisites](https://v2.tauri.app/start/prerequisites/#ios)

```sh
brew install xcodegen libimobiledevice cocoapods
rustup target add aarch64-apple-ios
npm run tauri -- ios init --ci --skip-targets-install
npm run build -- web --ios
npm run build -- flutter --ios
```

Run the setup from `app/` after installing its Node.js dependencies. If the project has already been generated, keep its local signing configuration and use the build commands directly. Both builds produce an unsigned ARM64 IPA for iOS and iPadOS 15 or later under `artifacts/ios/<frontend>/release/`. For device installation and distribution, use the local Xcode project and the appropriate signing profile. [Tauri iOS signing](https://v2.tauri.app/distribute/sign/ios/)

```sh
rustup target add aarch64-apple-ios-sim
TYPOLOGUE_IOS_TARGET=aarch64-sim npm run build -- web --ios --debug
```

The simulator build produces a `.app` under `artifacts/ios/web/debug/`. Use `TYPOLOGUE_IOS_TARGET=x86_64` with `rustup target add x86_64-apple-ios` for an Intel simulator. The same simulator options apply to Flutter. Like desktop and Android, iOS starts without a bundled pack and imports `.typopack` files through **Resources -> Import resource**. System speech uses Apple voices already installed for the selected passage language. iOS verification (`typologue-docs: content/verification/ios.md`)

To include dedicated offline sentence translation, prepare the pinned CTranslate2 and SentencePiece source checkouts described in the Android section. Use CMake 3.24 or later, Ninja, `patch`, and a selected Xcode toolchain with C++20 support. From `app/`, build the archive and package either frontend with it.

```sh
translation_sources="$PWD/artifacts/mobile-translation/sources"
bash scripts/build_ios_translation.sh "$translation_sources/CTranslate2" \
  "$translation_sources/sentencepiece" aarch64-apple-ios
export TYPOLOGUE_IOS_TRANSLATION_ROOT="$PWD/artifacts/mobile-translation/ios"
npm run build -- web --ios
```

For a simulator, build the archive for the corresponding Rust target, `aarch64-apple-ios-sim` or `x86_64-apple-ios`, and set `TYPOLOGUE_IOS_TARGET` as in the simulator build above. Open **Resources**, choose **Import resource**, and select a local translation model `.tar` in Files. Confirm the language direction and size, then choose **Restart and use model** to activate it in place. Eligible archives can be moved to Trash after installation. [Portable model archive example](#desktop-dedicated-sentence-translation)

The [mobile offline neural speech setup](#mobile-offline-neural-speech) builds a separate runtime for managed voice archives.

### Mobile offline language models

Android, iOS and iPadOS can link a CPU-only llama.cpp runtime for article overviews, summary translations, contextual explanations and shared model sentence translation. Build it separately and then import a Qwen2.5 Instruct GGUF archive through Resources. The app reads weights from the selected release on the first uncached job. It keeps a single resident model between requests and releases it after 30 idle seconds, when the app goes into the background, or under memory pressure. Cached results can be opened before the model loads. Analysis lifecycle (`typologue-docs: content/design/subsystems/local-analysis.md#4-scheduling-and-lifecycle`)

Use CMake 3.24 or newer, Ninja and the mobile toolchain described above. Prepare the pinned llama.cpp checkout and candidate model from the repository root.

```sh
mobile_llama="$PWD/artifacts/mobile-inference/sources/llama.cpp"
mkdir -p "${mobile_llama%/*}"
git clone https://github.com/ggml-org/llama.cpp "$mobile_llama"
git -C "$mobile_llama" checkout 1579b02545274244eb159d204218d8dfab37baf0
python3 ../resources/scripts/fetch.py --models
bash scripts/package_mobile_inference.sh 0.5b
```

Pass `1.5b` to package the larger tier (set `TYPOLOGUE_MODELS_DIR` if your `typologue-resources` checkout lives at a custom path). Each mobile archive contains the weights and their notices and checksum manifest. The runtime stays in the app bundle. The package script writes a `Typologue_Inference_Qwen2.5-<tier>_Mobile.tar` file under `artifacts/mobile-inference/`.

For Android, run from `app/`.

```sh
bash scripts/build_android_inference.sh "$mobile_llama" "$NDK_HOME" aarch64-linux-android
export TYPOLOGUE_ANDROID_INFERENCE_ROOT="$PWD/artifacts/mobile-inference/android"
npm run build -- web --android --debug
```

For iOS or iPadOS, run from `app/` with Xcode selected.

```sh
bash scripts/build_ios_inference.sh "$mobile_llama" aarch64-apple-ios
export TYPOLOGUE_IOS_INFERENCE_ROOT="$PWD/artifacts/mobile-inference/ios"
npm run build -- web --ios
```

The same runtimes work with the Flutter build. Use `x86_64-linux-android` for an Android x86-64 build or `aarch64-apple-ios-sim` for an Apple Silicon simulator build and select the matching ABI in the app build. Copy the model archive to the device, open **Resources**, and choose **Import resource** from Files. Review the name and size, complete the import, then choose **Restart and use model** to apply the selection in place.

### Study and local data

Choose a learning language in My Practice and open a passage. The overview shows the original passage and its summary in the learning language and available reference languages. Settings opens the ordered reference-language editor and selects interface language separately. Switch a sentence's reference language within study while keeping its checkpoint. The app opens directly to the local library and keeps preferences and progress on disk.

With Japanese selected, My Practice and Discover also list the complete editions of *I Am a Cat* and *The Cat Office*. Open either title to inspect a bounded section of the original, adjust the starting and ending sentences, and confirm a portion. Reopening resumes its unfinished typing checkpoint. Completing one lets you select the next range. These two works use the local dictionary and have independent coverage.

Open Review when practice finishes or return to it from My Practice. The passage, vocabulary and grammar tabs share the completed selection. Open a word to see its occurrences and mark it unfamiliar, or use the mistakes filter to review words you mistyped. Completed portions remain listed with their original sentence ranges.

Save words, grammar or sentences to Favorites, or attach a note without saving the item as a favorite. Use Language Elements from a completed passage to browse its available words, grammar and sentences. Open an occurrence to reread its pinned source. The saved collection remains available after clearing generated material.

In Settings, open Backup and restore to save a portable ZIP or a separate CSV of mistyped words. Choose a ZIP to validate it before the app asks whether to replace the current local study data. The ZIP includes preferences, imported articles, progress, reviewed word marks, feed settings and eligible cache. Keep the language packs and model files separately. Backup format and restore contract (`typologue-docs: content/design/architecture/storage-and-backup.md#5-preferences-transfer-and-evolution`)

The native app uses the system file picker to save ZIP backups and mistake CSV reports and to open an existing ZIP for restore. On iOS and iPadOS, choose a location under On My iPhone or On My iPad in Files to keep a local copy. The picker returns to Backup and restore after saving or cancellation.

Type English letters and spaces for English. Japanese passages show contextual romaji above the text and typing keys below the active word. For the topic particle は, type `ha`. Its annotation is `ha (wa)`, and playback pronounces it `wa`. The default keys are `Tab` to retry the current sentence while typing, `Alt+S` for sentence playback, `Alt+W` for word playback, `Alt+T` to toggle translations, and `Alt+N` to skip the active input unit. Open Keyboard Shortcuts in Settings to change or restore these bindings. The Focus Mode button hides the reference panels, and `Esc` closes Focus lookup before exiting Focus Mode. Reopening a passage resumes its saved cursor, including a partially typed word. Restarting a passage starts a new run and preserves the preceding run's counts and mistakes in its practice history.

Discover accepts pasted text, TXT, Markdown, and individual EPUB chapters. Choose the file and select a chapter before importing an EPUB. Use Edit article in My Practice or Discover to update imported text. A studied older revision remains in My Practice with its own typing cursor.

In Typing settings, choose direct romaji or the Japanese input method. Japanese IME text is matched when it is committed. Continue Studying opens the saved run with its starting input preferences, including for a saved portion. Restarting starts a fresh run with the current input preferences. Use the physical two-set keyboard for Korean text. Analysis settings control the summary, word and grammar panes in Standard Study. My Practice lists dates for completed passages and shows activity in the last seven days.

### Daemon engine process

From `app/`, build the optional engine process with `cargo build --locked --manifest-path src-tauri/Cargo.toml --no-default-features --features daemon-cli --bin typologue-daemon`. Pass `--pack` and `--data-dir` to select the installed pack and local profile. This process uses standard input and output for the browser host. Close standard input for an orderly shutdown. Daemon process protocol (`typologue-docs: content/design/architecture/engine-protocol.md#11-draft-daemon-process-binding`)

On Linux, run `cargo test --locked --manifest-path src-tauri/Cargo.toml --no-default-features --features daemon-cli --bin typologue-daemon --test daemon` to verify framing, persistent typing progress, concurrent overview waits, and shutdown during active inference.

### Linux compatibility

The portable Linux x86_64 packages target Ubuntu 22.04 with glibc 2.35 and WebKitGTK 4.1. Each standalone executable uses the `pack/` directory beside it. The Debian packages declare their native runtime dependencies. Candidate 0.1.5 verification (`typologue-docs: content/verification/draft-linux/README.md#stabilization-candidate-015`)

Build the portable Linux artifacts with a separate Ubuntu 22.04 sysroot. Start from the verified [Ubuntu Base 22.04 archive](https://cdimage.ubuntu.com/ubuntu-base/releases/22.04/release/) and install these packages inside that root. The app build host supplies Node.js, Rust, GCC, binutils, util-linux and Flutter.

```sh
sudo chroot "$TYPOLOGUE_LINUX_SYSROOT" apt-get update
sudo chroot "$TYPOLOGUE_LINUX_SYSROOT" apt-get install -y \
  build-essential pkg-config libwebkit2gtk-4.1-dev libayatana-appindicator3-dev \
  librsvg2-dev libssl-dev fonts-noto-cjk
sudo python3 scripts/relocate_linux_sysroot.py "$TYPOLOGUE_LINUX_SYSROOT"
npm run build -- web
npm run build -- flutter
```

Set `TYPOLOGUE_LINUX_SYSROOT` to the absolute path of the extracted root before running the commands. An ordinary Linux build without that variable uses the host toolchain. The build inspects the ELF symbol requirements before publishing an artifact and writes the configured baseline into its Debian dependency list. [Tauri Linux build compatibility](https://v2.tauri.app/distribute/appimage/)

### Linux local inference companion

On supported Linux x86_64 desktops, open Resources and choose Import to select a Typologue inference companion `.tar`. Review the model name, original archive size, installed size, and executable source notice. Choose an archive from a source you trust. The app verifies its contents against the included `SHA256SUMS`. It keeps the original archive by default, with an option to move it to Trash after a successful installation.

Use Import update on a model detail to install another release. Relaunch to use the selected model. To uninstall a selected or running release, choose Stop using or select another release, then relaunch and uninstall the inactive one. Resources and Storage show each installed release's measured size, and the translation detail links to the model that serves it. Storage counts the files once under the language model. The recording detail can preview a verified sentence and opens the owning language pack.

For manual setup, unpack the companion into the application's local data directory or beside a standalone executable. With no selected managed release, the app looks for a complete companion in the data directory, then beside the executable. Relaunch after adding a companion.

```sh
typologue_data="${XDG_DATA_HOME:-$HOME/.local/share}/org.typologue.desktop"
mkdir -p "$typologue_data"
tar -xf /path/to/Typologue_Inference_Qwen3-4B-Instruct-2507_amd64.tar -C "$typologue_data"
```

Open a short lesson to start generating a summary and its reference translations. The article remains readable and practice can start immediately. The app labels the language-pack summary while local generation is pending, then shows validated results and caches them on disk. Vocabulary definitions, grammar notes, sentence translations and prerecorded audio for starter lessons come from the language pack at this stage.

The desktop adapter also accepts a native llama.cpp completion executable through `TYPOLOGUE_LLAMA_COMPLETION` and the matching local GGUF through `TYPOLOGUE_MODEL`. On Windows the runner is an `.exe`. Each prompt uses a fresh temporary directory that the app releases after the job. [Windows and macOS companions](#windows-and-macos-local-inference-companions)

Build a companion with `bash scripts/build_linux_inference.sh /path/to/llama.cpp 4b` after downloading the pinned model in the resource workflow and configuring the Ubuntu 22.04 sysroot. The script also accepts `1.5b` and `0.5b` for evaluation. Resource and model setup (`typologue-resources: README.md`)

To verify managed import and a local completion against a built archive, run this from `app/` on a compatible Linux host.

```sh
TYPOLOGUE_INFERENCE_TEST_ARCHIVE=/path/to/companion.tar \
  cargo test --locked --manifest-path src-tauri/Cargo.toml --no-default-features \
  --features daemon-cli publisher_archive_import_is_detected_by_the_platform_and_listed -- --ignored
```

To verify model discovery and generation in the release UI, extract the companion and run the keyboard driver against each frontend with `--live-overview`.

```sh
xvfb-run -a -s '-screen 0 1600x1000x24' python3 scripts/smoke_linux.py web \
  --binary artifacts/web/release/typologue --live-overview \
  --inference-directory /path/to/extracted/inference
```

### Windows and macOS local inference companions

Open Resources and choose **Import resource** to select an offline inference companion `.tar` built for the app's OS and architecture. Review the executable notice and measured sizes, install the selected archive, then restart Typologue. Import update, Stop using, restart, and removal follow the same release lifecycle as on Linux. Windows can move an eligible original to the Recycle Bin after installation. macOS can move it to Trash.

To build an archive, use the clean llama.cpp v1.1.1 checkout at `1579b02545274244eb159d204218d8dfab37baf0` and obtain the pinned weights and license through the model setup. Run the commands below from the repository root. The packaging command defaults to tier `1.5b`, accepts `0.5b` and `4b`, and writes a target-specific TAR under `app/artifacts/desktop-inference/`. Resource and model setup (`typologue-resources: README.md#download-and-run-local-models`)

On macOS, use Xcode command-line tools, CMake, Ninja and Python 3. Set `LLAMA_CPP_SOURCE` to the checkout and choose the architecture for the installed app. Use `x86_64` for an Intel build or `arm64` for Apple Silicon.

```sh
mac_arch=arm64
package_arch=aarch64
# For Intel, set both variables to x86_64.
runner_build="$PWD/app/artifacts/llama-macos-$package_arch"
cmake -S "$LLAMA_CPP_SOURCE" -B "$runner_build" -G Ninja \
  -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_ARCHITECTURES="$mac_arch" \
  -DCMAKE_OSX_DEPLOYMENT_TARGET=11.0 -DBUILD_SHARED_LIBS=OFF \
  -DGGML_BACKEND_DL=OFF -DGGML_NATIVE=OFF -DGGML_OPENMP=OFF -DGGML_CCACHE=OFF \
  -DGGML_METAL=OFF -DGGML_SSE42=OFF -DGGML_AVX=OFF -DGGML_AVX2=OFF \
  -DGGML_BMI2=OFF -DGGML_FMA=OFF -DGGML_F16C=OFF \
  -DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_EXAMPLES=OFF -DLLAMA_BUILD_SERVER=OFF \
  -DLLAMA_BUILD_APP=OFF -DLLAMA_OPENSSL=OFF
cmake --build "$runner_build" --config Release --target llama-completion
python3 app/scripts/package_desktop_inference.py \
  --source "$LLAMA_CPP_SOURCE" --runner "$runner_build/bin/llama-completion" \
  --target "macos-$package_arch"
```

On Windows, use a Visual Studio Developer PowerShell configured for the target architecture, with Clang, the Windows SDK, CMake, Ninja and Python 3 available. Set `LLAMA_CPP_SOURCE` to the checkout and set `$targetArch` to `x86_64` or `aarch64` to match the app. [Clang support in Visual Studio CMake projects](https://learn.microsoft.com/en-us/cpp/build/clang-support-cmake?view=msvc-170)

```powershell
$targetArch = 'x86_64'
$triple = "$targetArch-pc-windows-msvc"
$runnerBuild = Join-Path $PWD "app/artifacts/llama-windows-$targetArch"
cmake -S $env:LLAMA_CPP_SOURCE -B $runnerBuild -G Ninja `
  -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_COMPILER=clang-cl -DCMAKE_CXX_COMPILER=clang-cl `
  "-DCMAKE_C_COMPILER_TARGET=$triple" "-DCMAKE_CXX_COMPILER_TARGET=$triple" `
  -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded -DBUILD_SHARED_LIBS=OFF `
  -DGGML_BACKEND_DL=OFF -DGGML_NATIVE=OFF -DGGML_OPENMP=OFF -DGGML_CCACHE=OFF `
  -DGGML_SSE42=OFF -DGGML_AVX=OFF -DGGML_AVX2=OFF `
  -DGGML_BMI2=OFF -DGGML_FMA=OFF -DGGML_F16C=OFF `
  -DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_EXAMPLES=OFF -DLLAMA_BUILD_SERVER=OFF `
  -DLLAMA_BUILD_APP=OFF -DLLAMA_OPENSSL=OFF
cmake --build $runnerBuild --config Release --target llama-completion
py -3 app/scripts/package_desktop_inference.py `
  --source $env:LLAMA_CPP_SOURCE --runner (Join-Path $runnerBuild 'bin/llama-completion.exe') `
  --target "windows-$targetArch"
```

The [managed companion test](#linux-local-inference-companion) also runs on Windows and macOS with a matching archive. Set `TYPOLOGUE_INFERENCE_TEST_ARCHIVE` to the built TAR and optionally set `TYPOLOGUE_INFERENCE_TEST_PACK` to a compiled starter pack. The test exercises install, restart, local completion, release protection and removal.

### Desktop dedicated sentence translation

The optional CTranslate2 companion supplies sentence translations even when no llama.cpp model is configured. Resources and Storage Management show each imported release's language direction and measured size. The active reference language determines which translation is requested in Preview and Standard Study.

On Linux, macOS and Windows, choose **Import resource** in Resources to install a translation model archive. The confirmation shows the direction and size. Select **Restart Typologue** after import to use the new version. Open a release in Resources or Storage Management to import an update for the same direction, choose an older installed version, or stop using the model. Restart after changing the selection. Uninstall becomes available when the release is neither selected nor in use by a running Typologue process.

Configure the runtime separately. Set `TYPOLOGUE_TRANSLATION_RUNNER` to the absolute path of a local executable or put it in the profile's `translation/` folder as `typologue-translate` on Linux and macOS or `typologue-translate.exe` on Windows. Typologue uses selected managed releases per direction, then looks for unpacked models for the remaining directions in that folder. `TYPOLOGUE_TRANSLATION_DIR` supplies unpacked models and their companion executable in place of the profile. Set both `TYPOLOGUE_TRANSLATION_RUNNER` and `TYPOLOGUE_TRANSLATION_SCRIPT` to use a local Python interpreter with the supplied script.

An unpacked companion contains one directory per bilingual direction, such as `ja-en`. Use a CTranslate2 model with `config.json`, `model.bin`, and its shared or paired JSON vocabulary files, plus `source.spm` and `target.spm`. The runner reports its runtime version on `--version`. It accepts `--model PATH` and reads one UTF-8 sentence from standard input, then writes one UTF-8 translation to standard output. Typologue bounds the input, output and runtime of each invocation. Use a local executable and model from sources you trust.

For a multilingual OPUS-MT checkpoint that selects its output language with an input token, set the optional `typologue_source_tag` string in the converted `config.json` before computing the archive checksums. The desktop Python companion and linked mobile runtime prepend that token after SentencePiece encoding. For example, use `">>cmn_Hans<<"` for Simplified Mandarin with the multilingual English-to-Chinese checkpoint. The token must appear in the model's source or shared vocabulary. [Publisher's language tags](https://huggingface.co/Helsinki-NLP/opus-mt-en-zh)

The following Linux and macOS example prepares a separate Japanese to English companion from the repository root. It uses CTranslate2 4.9.2, SentencePiece 0.2.3 and the original OPUS-MT checkpoint. [CTranslate2 install requirements](https://opennmt.net/CTranslate2/installation) · [Original checkpoint](https://huggingface.co/Helsinki-NLP/opus-mt-ja-en) · [OPUS-MT conversion guide](https://opennmt.net/CTranslate2/guides/opus_mt.html)

```sh
typologue_workspace="$PWD"
typologue_mt="$HOME/.local/share/typologue/opus-ja-en"
mkdir -p "$typologue_mt/source" "$typologue_mt/translation"
python3 -m venv "$typologue_mt/runtime"
"$typologue_mt/runtime/bin/python" -m pip install 'ctranslate2==4.9.2' 'sentencepiece==0.2.3'
curl -fL 'https://object.pouta.csc.fi/OPUS-MT-models/ja-en/opus-2019-12-18.zip' \
  -o "$typologue_mt/opus-ja-en.zip"
unzip "$typologue_mt/opus-ja-en.zip" -d "$typologue_mt/source"
"$typologue_mt/runtime/bin/ct2-opus-mt-converter" \
  --model_dir "$typologue_mt/source" \
  --output_dir "$typologue_mt/translation/ja-en" --quantization int8
cp "$typologue_mt/source/"{source.spm,target.spm,LICENSE} "$typologue_mt/translation/ja-en/"
python3 - "$typologue_mt" "$typologue_workspace" <<'PY'
from pathlib import Path
from shlex import quote
import sys

root = Path(sys.argv[1])
script = Path(sys.argv[2]) / "resources/scripts/ctranslate2_sentence.py"
runner = root / "translation/typologue-translate"
runner.write_text("#!/bin/sh\nexec " + quote(str(root / "runtime/bin/python"))
                  + " " + quote(str(script)) + ' "$@"\n')
runner.chmod(0o700)
PY
export TYPOLOGUE_TRANSLATION_RUNNER="$typologue_mt/translation/typologue-translate"
```

Prepare an import archive from the converted model. Include the original publisher license and any relevant notices with the model data.

```sh
mkdir -p "$typologue_mt/archive/translation"
cp "$typologue_mt/translation/ja-en/"{config.json,model.bin,source.spm,target.spm,shared_vocabulary.json} \
  "$typologue_mt/archive/translation/"
cp "$typologue_mt/translation/ja-en/LICENSE" "$typologue_mt/archive/translation/LICENSE.txt"
cat > "$typologue_mt/archive/translation/NOTICE.txt" <<'NOTICE'
Typologue CTranslate2 sentence translation model v1
Title OPUS-MT Japanese to English
Direction ja-en
NOTICE
(
  cd "$typologue_mt/archive/translation"
  sha256sum LICENSE.txt NOTICE.txt config.json model.bin shared_vocabulary.json source.spm target.spm > SHA256SUMS
)
tar --format=ustar -cf "$typologue_mt/opus-ja-en.tar" -C "$typologue_mt/archive" translation
```

Launch the native desktop application from that shell, import `opus-ja-en.tar`, restart, and enable English as a Japanese reference language. To run the unpacked files in the desktop or loopback host, set `TYPOLOGUE_TRANSLATION_DIR="$typologue_mt/translation"` before launching. Relaunch after replacing a model or runner.

#### Windows launcher

Run the following in PowerShell from the repository root with Python 3.12 x64 available. The model archive prepared above is portable across all three desktop hosts. This setup uses a Python environment in the current user's local application data. [CTranslate2 Windows requirements](https://opennmt.net/CTranslate2/installation#install-with-pip)

```powershell
$typologueMt = Join-Path $env:LOCALAPPDATA 'Typologue\translation-runtime'
py -3.12 -m venv $typologueMt
$env:TYPOLOGUE_TRANSLATION_RUNNER = Join-Path $typologueMt 'Scripts\python.exe'
$env:TYPOLOGUE_TRANSLATION_SCRIPT = (Resolve-Path 'resources\scripts\ctranslate2_sentence.py').Path
& $env:TYPOLOGUE_TRANSLATION_RUNNER -m pip install 'ctranslate2==4.9.2' 'sentencepiece==0.2.3'
& $env:TYPOLOGUE_TRANSLATION_RUNNER -I $env:TYPOLOGUE_TRANSLATION_SCRIPT --version
```

Launch Typologue from that PowerShell session and import the `.tar` through Resources. To use an unpacked model, also set `TYPOLOGUE_TRANSLATION_DIR` to the directory containing the language-direction folders. Relaunch from the same configured environment after an import or update.

### Desktop system speech

Resources shows **System speech** when the host has an installed English, Japanese, or Korean voice. Open it to preview the available languages. On Windows, add the needed SAPI voice through **Time & language > Speech**. On macOS, manage installed voices in **Accessibility > Read & Speak**. Restart Typologue to refresh the installed voice list. On Linux, the engine uses an installed eSpeak NG voice. [Windows voice settings](https://support.microsoft.com/en-us/accessibility/windows/narrator/appendix-a-supported-languages-and-voices) · [macOS voice settings](https://support.apple.com/en-euro/guide/mac-help/mchlp2290/27/mac/27)

Run the native smoke test on a Windows or macOS machine with an English system voice and a prepared external language pack. The test checks the system speech entry, synthesizes sample audio for every detected language, and reads a sentence and a word from an imported article. Set `TYPOLOGUE_TEST_PACK` to the external pack directory (or a `resources` root containing `packs/starter`).

```sh
cd app
cargo test --locked --manifest-path src-tauri/Cargo.toml --no-default-features --lib native_desktop_system_speech -- --ignored
```

<a id="linux-offline-neural-speech"></a>

### Desktop offline neural speech

Linux, macOS and Windows use the local Sherpa-ONNX VITS command-line interface in CPU mode. Download the v1.12.20 shared runtime for your platform and keep the executable with its distributed libraries. Set `TYPOLOGUE_SHERPA_TTS` to the executable's absolute path. The default path in the Typologue data directory is `speech/sherpa-onnx-offline-tts` on Linux and macOS or `speech/sherpa-onnx-offline-tts.exe` on Windows. [Sherpa-ONNX runtime release](https://github.com/k2-fsa/sherpa-onnx/releases/tag/v1.12.20) · [Lexicon-based VITS models](https://k2-fsa.github.io/sherpa/onnx/tts/pretrained_models/vits.html)

On macOS 11 or later, sign the extracted universal runtime and its ONNX Runtime library for local use. Run these commands in the extracted runtime directory.

```sh
codesign --force --sign - lib/libonnxruntime.1.17.1.dylib
codesign --force --sign - bin/sherpa-onnx-offline-tts
export TYPOLOGUE_SHERPA_TTS="$PWD/bin/sherpa-onnx-offline-tts"
```

On Windows 10 version 1903 or later, prepare a local copy of the extracted Windows x64 runtime with the Windows SDK's `mt.exe` on PATH. The helper sets the executable's process code page to UTF-8 for speech text and file paths. Run these commands from the repository root in PowerShell, then launch Typologue from the same shell.

```powershell
$runtime = 'C:\path\to\sherpa-onnx-v1.12.20-win-x64-shared'
$prepared = Join-Path $env:LOCALAPPDATA 'Typologue\sherpa-onnx-v1.12.20-utf8'
$env:TYPOLOGUE_SHERPA_TTS = & .\app\scripts\prepare_windows_sherpa.ps1 `
  -SourceDirectory $runtime -DestinationDirectory $prepared
```

#### Voice archives

Prepare an import archive from a locally obtained lexicon-based VITS model. The same format works on desktop and in mobile builds with neural speech. Include the publisher's license for the resources used in the archive. Adapt the name and language in the notice to the selected voice. Voice archive format (`typologue-docs: content/design/architecture/storage-and-backup.md#31-published-pack-and-local-installation-formats`)

```sh
typologue_voice="$(mktemp -d)"
typologue_voice_source="/absolute/path/to/vits-model"
mkdir "$typologue_voice/speech"
cp "$typologue_voice_source/model.onnx" "$typologue_voice/speech/"
cp "$typologue_voice_source/tokens.txt" "$typologue_voice_source/lexicon.txt" "$typologue_voice/speech/"
cp "$typologue_voice_source/LICENSE.txt" "$typologue_voice/speech/"
cat > "$typologue_voice/speech/NOTICE.txt" <<'NOTICE'
Typologue Sherpa-ONNX VITS speech model v1
Title English neural voice
Language en
NOTICE
(
  cd "$typologue_voice/speech"
  shasum -a 256 LICENSE.txt NOTICE.txt model.onnx tokens.txt lexicon.txt > SHA256SUMS
)
tar --format=ustar -cf "$typologue_voice/voice.tar" -C "$typologue_voice" speech
```

Open Resources, import `voice.tar`, then choose **Restart and use voice**. The voice detail shows its language and installed size and plays an offline sample. Import an update from the same detail to keep the language selection. Each selected release applies to that learning language after the desktop app restarts or the mobile app reloads. The application uses packaged recordings first and falls back to the available system voice when neural speech is unavailable. Synthesis runs locally on the device.

##### Korean Mimic 3

The Sherpa-ONNX conversion of Mimic 3 `ko_KO/kss_low` uses eSpeak NG to convert Korean text to the model's input tokens. Its published archive has SHA-256 `f015d1d15a52ed00d6fe22757c5ef4a74283c53daf829c838fa5c22616ed789c`. Prepare the Typologue archive using the converted `model.onnx`, `tokens.txt` and the listed files from that same archive's `espeak-ng-data`. `en_dict` supplies pronunciation for Latin text embedded in Korean sentences. Take `LICENSE.txt` from the publisher's voice license and include the eSpeak NG data license separately. The model and phonemizer data are separately obtained resources. [Sherpa-ONNX model archive](https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/vits-mimic3-ko_KO-kss_low.tar.bz2) · [Mimic 3 voice license](https://github.com/MycroftAI/mimic3-voices/blob/b8b580fb51afe60fa0abbfaf53df52672f58127b/voices/ko_KO/kss_low/LICENSE) · [eSpeak NG license](https://github.com/espeak-ng/espeak-ng/blob/master/COPYING)

```sh
typologue_voice="$(mktemp -d)"
typologue_voice_source="/absolute/path/to/vits-mimic3-ko_KO-kss_low"
typologue_model_license="/absolute/path/to/kss_low-LICENSE.txt"
typologue_espeak_license="/absolute/path/to/espeak-ng-COPYING"
mkdir -p "$typologue_voice/speech/espeak-ng-data/lang"
cp "$typologue_voice_source/model.onnx" "$typologue_voice_source/tokens.txt" "$typologue_voice/speech/"
cp "$typologue_model_license" "$typologue_voice/speech/LICENSE.txt"
cp "$typologue_espeak_license" "$typologue_voice/speech/espeak-ng-data/LICENSE.txt"
for member in phondata phonindex phontab intonations ko_dict en_dict lang/ko; do
  cp "$typologue_voice_source/espeak-ng-data/$member" "$typologue_voice/speech/espeak-ng-data/$member"
done
cat > "$typologue_voice/speech/NOTICE.txt" <<'NOTICE'
Typologue Sherpa-ONNX VITS speech model v1
Title Mimic 3 KSS Korean
Language ko
Source https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/vits-mimic3-ko_KO-kss_low.tar.bz2
NOTICE
(
  cd "$typologue_voice/speech"
  shasum -a 256 LICENSE.txt NOTICE.txt model.onnx tokens.txt \
    espeak-ng-data/LICENSE.txt espeak-ng-data/phondata espeak-ng-data/phonindex \
    espeak-ng-data/phontab espeak-ng-data/intonations espeak-ng-data/ko_dict \
    espeak-ng-data/en_dict espeak-ng-data/lang/ko > SHA256SUMS
)
tar --format=ustar -cf "$typologue_voice/korean-voice.tar" -C "$typologue_voice" speech
```

Import `korean-voice.tar` through the desktop resource picker or in a [mobile build with eSpeak](#korean-voices-in-mobile-builds).

### Mobile offline neural speech

Android, iOS, and iPadOS builds can statically link the CPU version of Sherpa-ONNX v1.12.20 with ONNX Runtime 1.17.1. The import archives contain model data and work with the system file picker. Build with CMake 3.24 or later, Ninja, Python 3, and the platform toolchain from the Android or iOS setup above. Android also uses `unzip`. From `app/`, prepare the pinned source checkout. [Sherpa-ONNX v1.12.20](https://github.com/k2-fsa/sherpa-onnx/releases/tag/v1.12.20)

```sh
speech_source="$PWD/artifacts/sherpa-onnx-v1.12.20"
git clone --depth 1 --branch v1.12.20 https://github.com/k2-fsa/sherpa-onnx "$speech_source"
```

For an Android ARM64 APK, run the following commands. For an x86-64 emulator, use `x86_64-linux-android` for the archive and `TYPOLOGUE_ANDROID_TARGET=x86_64` for the APK.

```sh
bash scripts/build_android_speech.sh "$speech_source" "$NDK_HOME" aarch64-linux-android
export TYPOLOGUE_ANDROID_SPEECH_ROOT="$PWD/artifacts/mobile-speech/android"
npm run build -- web --android --debug
```

For an iOS or iPadOS ARM64 build, use Xcode and LLVM's `llvm-objcopy` with its adjacent `llvm-nm`. The helper keeps the speech and translation libraries' native dependencies separate when they are linked into one app. The following example uses Homebrew LLVM. For a simulator, build `aarch64-apple-ios-sim` or `x86_64-apple-ios` and set the matching `TYPOLOGUE_IOS_TARGET` for the app build. [Homebrew LLVM](https://formulae.brew.sh/formula/llvm)

```sh
brew install llvm
export TYPOLOGUE_IOS_LLVM_OBJCOPY="$(brew --prefix llvm)/bin/llvm-objcopy"
bash scripts/build_ios_speech.sh "$speech_source" aarch64-apple-ios
export TYPOLOGUE_IOS_SPEECH_ROOT="$PWD/artifacts/mobile-speech/ios"
npm run build -- web --ios
```

Both frontends use these runtime archives. With the app installed, open Resources and select a [voice archive](#voice-archives) from Files. Use the voice detail to preview and update the installed release. **Restart and use voice** applies the selection in place and reloads the study interface. The same activation releases a deselected voice before removal.

#### Korean voices in mobile builds

Set `TYPOLOGUE_MOBILE_SPEECH_ESPEAK=1` when building the native archive to enable the Korean Mimic 3 frontend. This build includes the eSpeak NG and Piper phonemizer versions pinned by Sherpa-ONNX and writes their notices alongside the archive. The app still takes the model and its phonemizer data from the voice archive you select. [Sherpa-ONNX frontend sources](https://github.com/k2-fsa/sherpa-onnx/tree/v1.12.20/cmake) · [eSpeak NG license](https://github.com/espeak-ng/espeak-ng/blob/master/COPYING)

```sh
TYPOLOGUE_MOBILE_SPEECH_ESPEAK=1 bash scripts/build_android_speech.sh "$speech_source" "$NDK_HOME" aarch64-linux-android
export TYPOLOGUE_ANDROID_SPEECH_ROOT="$PWD/artifacts/mobile-speech/android-espeak"
npm run build -- web --android --debug
```

```sh
TYPOLOGUE_MOBILE_SPEECH_ESPEAK=1 bash scripts/build_ios_speech.sh "$speech_source" aarch64-apple-ios
export TYPOLOGUE_IOS_SPEECH_ROOT="$PWD/artifacts/mobile-speech/ios-espeak"
npm run build -- web --ios
```

The enhanced builds accept the same Korean archive and continue to support lexicon-based voices. Import a Korean archive through Files, select **Restart and use voice**, and open a Korean passage to hear its current sentence or word. The sample probe and playback each load the data from the addressed voice release.

### Optional expanded pack and runtime overrides

Open Resources and choose Import resource to select a local `.typopack` language pack. The review shows the archive size and expected installed size. For an exchange archive, it shows an installed range and estimated peak space and compiles the dictionary on this device. Choose Restart and use pack after installation. Android, iOS and iPadOS apply the selected release by reloading the study interface in place. The app keeps the selected archive by default and stores the installed release separately from study history. Linux, macOS and Windows can move an eligible source archive to the system Trash or Recycle Bin. On iOS and iPadOS, the same option moves an eligible archive selected in Files to Trash. On Android, a supported local document provider can permanently delete the original when you select that option. Prepare a language-pack archive (`typologue-resources: README.md#prepare-the-packs`)

If Typologue closes before showing a completed language pack or model import, reopen the app to see the result and the original file's status. Choose Done when you have finished reviewing it.

Open a language pack’s Manage screen to inspect its version and size, choose its next-launch release, or switch back to the built-in pack. Restart Typologue to apply a different choice. Use Uninstall on an inactive release. The resource manager protects releases held by a running window or needed to open saved practice.

Use Settings to set the daily target for each learning language. Its estimate uses recent active practice locally. Discover supports pasting text and selecting a TXT or Markdown file. On Android, iOS, iPadOS and desktops with `curl`, Discover can also fetch a public HTTPS article and refresh public feeds on request. Imported articles and cached feed previews remain readable offline. Open Storage from Settings or Resources to see measured sizes and attributed article cache usage.

```sh
export TYPOLOGUE_PACK_DIR="$(realpath ../resources/packs/expanded)"
export TYPOLOGUE_LLAMA_COMPLETION="$HOME/.local/share/typologue/engines/llama-build/bin/llama-completion"
export TYPOLOGUE_MODEL="$(realpath ../resources/models/qwen2.5-1.5b/qwen2.5-1.5b-instruct-q4_k_m.gguf)"
export TYPOLOGUE_INFERENCE_THREADS=2
artifacts/web/release/typologue
```

The starter pack is self-contained for practice, definitions, grammar, sentence translation and prerecorded synthetic speech. An eSpeak NG system installation on Linux also provides offline sentence and word playback for eligible imported passages and long-work portions. Japanese playback uses the saved reading of the selected text. The expanded directory adds full dictionaries and parallel sentence pairs. Configuring a local provider also enables the on-demand Model Explanation for a sentence.

| Variable | Scope |
| --- | --- |
| `TYPOLOGUE_FLUTTER` | Flutter executable used for builds and static checks. Defaults to `flutter` on PATH |
| `TYPOLOGUE_ANDROID_TARGET` | Android APK target, `aarch64` by default or `x86_64` |
| `TYPOLOGUE_ANDROID_TRANSLATION_ROOT` | Absolute path to the native runtime build's `android/` directory with a static archive for the selected Rust target |
| `TYPOLOGUE_ANDROID_SPEECH_ROOT` | Absolute path to the neural speech build's `android/` directory with a static archive for the selected Rust target |
| `TYPOLOGUE_IOS_TARGET` | iOS build target, `aarch64` by default or `aarch64-sim` or `x86_64` for a simulator |
| `TYPOLOGUE_IOS_TRANSLATION_ROOT` | Absolute path to the native runtime build's `ios/` directory with a static archive for the selected Rust target |
| `TYPOLOGUE_IOS_SPEECH_ROOT` | Absolute path to the neural speech build's `ios/` directory with a static archive for the selected Rust target |
| `TYPOLOGUE_MOBILE_TRANSLATION_BUILD_DIR` | Output directory for the native runtime helpers. Defaults to `app/artifacts/mobile-translation` |
| `TYPOLOGUE_MOBILE_TRANSLATION_BUILD_JOBS` | Parallel CMake build jobs for the native runtime helpers. Defaults to 4 |
| `TYPOLOGUE_MOBILE_SPEECH_BUILD_DIR` | Output directory for the neural speech helpers. Defaults to `app/artifacts/mobile-speech` |
| `TYPOLOGUE_MOBILE_SPEECH_BUILD_JOBS` | Parallel CMake build jobs for the neural speech helpers. Defaults to 4 |
| `TYPOLOGUE_IPHONEOS_SDK`, `TYPOLOGUE_IPHONESIMULATOR_SDK` | Optional paths to the matching Apple target SDKs for the iOS runtime helper. Defaults to SDKs found through `xcrun` |
| `TYPOLOGUE_IOS_LLVM_BIN` | Optional bin directory of an LLVM toolchain with Darwin cross-compilation tools for the iOS runtime helper |
| `TYPOLOGUE_IOS_LLVM_OBJCOPY` | Path to LLVM's `llvm-objcopy` for the iOS speech archive when the tool is outside PATH |
| `TYPOLOGUE_SPM_PROTOC`, `TYPOLOGUE_SPM_FLATC` | Optional paths to compatible host tools for generating SentencePiece schemas. The helpers build the pinned tools by default |
| `TYPOLOGUE_LINUX_SYSROOT` | Optional Ubuntu 22.04 x86_64 root for the glibc 2.35 release build |
| `TYPOLOGUE_TEST_PACK` | Optional external language pack directory (or `resources` root containing `packs/starter`) used by corpus-dependent tests in `npm test` |
| `TYPOLOGUE_PACK_DIR` | Optional runtime override for an external unpacked language pack directory |
| `TYPOLOGUE_DATA_DIR` | Runtime study data directory override. Defaults to the Tauri app-local data path |
| `TYPOLOGUE_SHERPA_TTS` | Desktop path to the local Sherpa-ONNX speech executable |
| `TYPOLOGUE_LLAMA_COMPLETION` | Linux path to `llama-completion` |
| `TYPOLOGUE_ANDROID_INFERENCE_ROOT`, `TYPOLOGUE_IOS_INFERENCE_ROOT` | Build-time directory containing the linked llama.cpp archive and runtime license for each Rust target |
| `TYPOLOGUE_INFERENCE_IDLE_SECONDS` | Mobile development override for model residency after the last job, from zero to 300 seconds. Default 30. |
| `TYPOLOGUE_MODEL` | Linux path to a compatible local GGUF |
| `TYPOLOGUE_INFERENCE_THREADS` | Linux inference CPU threads, from 1 to 8. Defaults to 2 |
| `TYPOLOGUE_TRANSLATION_RUNNER` | Desktop absolute path to the local CTranslate2 launcher or Python executable |
| `TYPOLOGUE_TRANSLATION_SCRIPT` | Optional local Python script path for the configured interpreter |
| `TYPOLOGUE_TRANSLATION_DIR` | Desktop directory override containing unpacked direction folders and the launcher when using an executable companion |
| `CARGO_BUILD_JOBS` | Parallel Rust build jobs. Defaults to 2 in the build wrapper |

## Local browser mode

Build a portable browser archive from the repository root with Node.js 22 or later, Cargo and `tar` available.

```sh
npm run build -- web --browser
```

Use `flutter --browser` for the Flutter frontend. Add `--debug` to include a debug daemon. The build prints the archive path under `artifacts/browser/<frontend>/<release-or-debug>/`. The filename identifies the target platform. A configured desktop cross-toolchain can select its Rust target through `CARGO_BUILD_TARGET`.

Extract the archive into an empty directory on a matching Linux, Windows or macOS host. Run the launcher with Node.js 22 or later and an explicit study profile directory. Open its printed URL in Chrome or Firefox and leave the launcher running.

```sh
mkdir typologue-browser
tar -xf path/to/Typologue-browser-web-linux-x64.tar -C typologue-browser
node typologue-browser/launch.mjs --data-dir ./typologue-study
```

The archive includes the daemon, launcher, and compiled frontend (pass `--pack PATH` to `launch.mjs` if you want to load an external unpacked language pack directory). Launcher defaults resolve relative to the extracted files, so the command can run from a different working directory.

### Browser development launcher

Build the shared frontend and the small Rust daemon from the repository root.

```sh
npm run build -- web --ui-only
cargo build --locked --manifest-path src-tauri/Cargo.toml \
  --no-default-features --features daemon-cli --bin typologue-daemon
npm run browser -- --data-dir artifacts/browser-profile
```

Use `flutter --ui-only` to stage the Flutter frontend. Both launchers accept `--ui`, `--pack`, and `--daemon` overrides. The default port is `40582`. Keep the same port for the same browser preferences, or use `--port 0` for an isolated run. The launch URL includes a session token that the page removes from the address bar after reading it.

The browser uses its standard file controls and downloads for article files and backup transfer. Manage language-pack installations and release switching from the native application. The browser profile data directory is chosen when launching the daemon. Loopback bridge protocol (`typologue-docs: content/design/architecture/engine-protocol.md#23-draft-loopback-browser-binding`)

## Verification

`node --test scripts/build-platform.test.mjs` checks the three desktop build plans, artifact names, native Flutter argument handling, and the Android Flutter launcher. The Linux verification also builds and inspects real Debian packages. Native macOS and Windows builds and installer launches remain to be verified on their hosts.

Run `bash scripts/verify_linux.sh` to build both artifacts, inspect the Debian contents, and run the core and native window checks. Pass `--existing` to verify existing packages. The commands below run the checks individually.

Run `node --test scripts/browser-server.test.mjs` for the local browser transport, session checks, size limits, and concurrent engine responses.

```sh
npm test
cargo test --locked --manifest-path src-tauri/Cargo.toml --no-default-features \
  --test prototype -- --ignored
for frontend in web flutter; do
  xvfb-run -a -s '-screen 0 1600x1000x24' \
    python3 scripts/smoke_linux.py "$frontend" --binary "artifacts/$frontend/release/typologue"
done
```

Pass `--planning` to the native smoke driver to exercise the daily editor, pasted article import, storage inventory, feed settings and Discover search.

Pass `--krdict` with starter pack revision 6 or newer to check Korean dictionary lookup, source attribution and reference switching in the native frontends. The core test also checks the Japanese reference and exact sense identity. Point it at an unpacked revision 6 pack.

```sh
TYPOLOGUE_KRDICT_TEST_PACK="$(realpath ../resources/packs/starter)" \
  cargo test --locked --manifest-path src-tauri/Cargo.toml --no-default-features --lib \
  krdict_resolves -- --ignored
```

Pass `--reading-layout` to check Japanese reading groups and resuming a partial `nn` through resizing and Focus Mode. The smoke profile supplies a test dictionary entry for `先輩` so the starter pack can exercise the same import and study path.

Pass `--resource-details` to check local model file sizes, shared translation accounting, and playback from the selected pack. Use `--inference-directory` with your companion to show the actual runtime size in the captures.

Pass `--personal` to exercise saved items, occurrence-specific notes, and source navigation. Pass `--mistakes` to review committed mistake words and verify that the drill preserves the original passage checkpoint.

Pass `--studied-elements` to browse the studied library scope and open an observed cross-article source from Favorites.

Pass `--related-expressions` to follow curated grammar relationships and return from their source sentences.

Settings → Appearance offers Follow system, Light, and Dark. The choice applies across study and settings, and travels with portable backups. Pass `--dark-mode` to verify all three choices, persistence on reload, and dark study and Focus layouts.

The Rust integration checks use the generated starter pack. The separate ignored test uses the expanded pack. The WebDriver checks open actual Tauri WebKitGTK windows and type all three study combinations using keyboard events. They save screenshots to `artifacts/snapshots/` by default. Pass `--shortcuts` to verify binding capture, conflict handling, and resumed practice after retrying or skipping with physical key events. Pass `--portion-handles` to exercise drag selection, held-edge scrolling and keyboard steps on a full source work. Use `--services` with the expanded pack and model variables to verify both paths through the native IPC. The smoke script also accepts `--native-driver PATH` for matching a separate WebKitGTK runtime and `--widescreen-only` for launch and desktop interaction checks. Verification evidence and known draft limits (`typologue-docs: content/design/architecture/runtime-and-language-packs.md#verification`)
