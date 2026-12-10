use std::{env, path::Path, process::Command};

#[cfg(feature = "desktop-shell")]
fn link_mobile_runtime(platform: &str, runtime: &str, system_libraries: &[&str]) {
    let root_variable = format!("TYPOLOGUE_{platform}_{}_ROOT", runtime.to_uppercase());
    let tauri_variable = format!("TAURI_{root_variable}");
    println!("cargo:rerun-if-env-changed={root_variable}");
    println!("cargo:rerun-if-env-changed={tauri_variable}");
    let Some(root) = env::var_os(&tauri_variable).or_else(|| env::var_os(&root_variable)) else {
        return;
    };
    let target = env::var("TARGET").expect("Cargo target is available");
    let directory = Path::new(&root).join(&target);
    let config = format!("typologue_mobile_{runtime}");
    let library = if runtime == "inference" {
        "typologue_gguf"
    } else {
        &config
    };
    let archive = directory.join(format!("lib{library}.a"));
    println!("cargo:rerun-if-changed={}", archive.display());
    assert!(
        archive.is_file(),
        "missing {runtime} runtime for {target}: {}",
        archive.display()
    );
    println!("cargo:rustc-link-search=native={}", directory.display());
    println!("cargo:rustc-link-lib=static={library}");
    for system_library in system_libraries {
        println!("cargo:rustc-link-lib={system_library}");
    }
    println!("cargo:rustc-cfg={config}");
    if runtime == "speech" {
        let espeak = directory.join("espeak.enabled");
        if espeak.is_file() {
            println!("cargo:rerun-if-changed={}", espeak.display());
            println!("cargo:rustc-cfg=typologue_mobile_speech_espeak");
        }
    }
}

#[cfg(feature = "desktop-shell")]
fn build_ios_bridge() {
    println!("cargo:rerun-if-env-changed=SDKROOT");
    println!("cargo:rerun-if-env-changed=IPHONEOS_DEPLOYMENT_TARGET");

    let target = env::var("TARGET").expect("Cargo target is available");
    let deployment = env::var("IPHONEOS_DEPLOYMENT_TARGET").unwrap_or_else(|_| "15.0".into());
    let (sdk, triple) = match target.as_str() {
        "aarch64-apple-ios" => ("iphoneos", format!("arm64-apple-ios{deployment}")),
        "aarch64-apple-ios-sim" => (
            "iphonesimulator",
            format!("arm64-apple-ios{deployment}-simulator"),
        ),
        "x86_64-apple-ios" => (
            "iphonesimulator",
            format!("x86_64-apple-ios{deployment}-simulator"),
        ),
        _ => panic!("unsupported iOS Rust target: {target}"),
    };
    build_apple_bridge(
        "ios",
        sdk,
        &triple,
        &["speech", "document", "network", "keyboard", "inference"],
    );
    println!("cargo:rustc-link-lib=framework=AVFAudio");
    println!("cargo:rustc-link-lib=framework=GameController");
    println!("cargo:rustc-link-lib=framework=Network");
    println!("cargo:rustc-link-lib=framework=Security");
    println!("cargo:rustc-link-lib=framework=UniformTypeIdentifiers");
    println!("cargo:rustc-link-lib=framework=UIKit");
}

#[cfg(feature = "desktop-shell")]
fn build_macos_bridge() {
    println!("cargo:rerun-if-env-changed=SDKROOT");
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("Cargo architecture is available");
    let (arch, baseline) = match arch.as_str() {
        "aarch64" => ("arm64", "11.0"),
        "x86_64" => ("x86_64", "10.13"),
        _ => panic!("unsupported macOS architecture: {arch}"),
    };
    let deployment = env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| baseline.into());
    let triple = format!("{arch}-apple-macos{deployment}");
    build_apple_bridge("darwin", "macosx", &triple, &["document"]);
    println!("cargo:rustc-link-lib=framework=AppKit");
}

#[cfg(feature = "desktop-shell")]
fn build_apple_bridge(platform: &str, sdk: &str, triple: &str, modules: &[&str]) {
    let out = env::var_os("OUT_DIR").expect("Cargo output directory is available");
    let mut objects = Vec::new();
    for module in modules {
        let source = format!("src/platform/{platform}/{module}.m");
        let object = Path::new(&out).join(format!("{platform}-{module}.o"));
        println!("cargo:rerun-if-changed={source}");
        let mut clang = Command::new("xcrun");
        clang.args(["--sdk", sdk, "clang", "-target", triple]);
        if matches!(*module, "network" | "keyboard") {
            // Keep framework linker options in the object for existing generated Xcode projects.
            let mut cache = std::ffi::OsString::from("-fmodules-cache-path=");
            cache.push(Path::new(&out).join("clang-modules"));
            clang.arg("-fmodules").arg(cache);
        }
        let compiled = clang
            .args([
                "-fobjc-arc",
                "-fblocks",
                "-Wall",
                "-Wextra",
                "-c",
                &source,
                "-o",
            ])
            .arg(&object)
            .status()
            .expect("compile the Apple bridge with Xcode clang");
        assert!(
            compiled.success(),
            "Apple bridge compilation failed for {source}: {compiled}"
        );
        objects.push(object);
    }

    let library = Path::new(&out).join(format!("libtypologue_{platform}.a"));
    let archived = Command::new("xcrun")
        .args(["--sdk", sdk, "ar", "rcs"])
        .arg(&library)
        .args(&objects)
        .status()
        .expect("archive the Apple bridge");
    assert!(
        archived.success(),
        "Apple bridge archiving failed: {archived}"
    );
    println!(
        "cargo:rustc-link-search=native={}",
        Path::new(&out).display()
    );
    println!("cargo:rustc-link-lib=static=typologue_{platform}");
}

fn output(program: &str, arguments: &[&str]) -> Option<String> {
    let result = Command::new(program).args(arguments).output().ok()?;
    if !result.status.success() {
        return None;
    }
    Some(String::from_utf8(result.stdout).ok()?.trim().to_owned())
}

fn main() {
    println!("cargo:rustc-check-cfg=cfg(typologue_mobile_translation)");
    println!("cargo:rustc-check-cfg=cfg(typologue_mobile_speech)");
    println!("cargo:rustc-check-cfg=cfg(typologue_mobile_speech_espeak)");
    println!("cargo:rustc-check-cfg=cfg(typologue_mobile_inference)");
    if let Some(git_dir) = output("git", &["rev-parse", "--git-dir"]) {
        for entry in ["HEAD", "index", "packed-refs"] {
            let path = Path::new(&git_dir).join(entry);
            if path.exists() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
        if let Some(branch) = output("git", &["symbolic-ref", "--quiet", "HEAD"]) {
            let reference = Path::new(&git_dir).join(branch);
            if reference.exists() {
                println!("cargo:rerun-if-changed={}", reference.display());
            }
        }
    }
    println!("cargo:rerun-if-env-changed=TYPOLOGUE_FRONTEND");
    println!("cargo:rerun-if-env-changed=TYPOLOGUE_MINIMUM_GLIBC");
    let description = output("git", &["describe", "--always", "--dirty", "--tags"]);
    if description.is_none() {
        println!("cargo:warning=Git metadata unavailable");
    }
    let tracked_tag = output("git", &["describe", "--tags", "--exact-match", "HEAD"]);
    let fields = [
        (
            "GIT_COMMIT",
            output("git", &["show", "-s", "--format=%H", "HEAD"]),
        ),
        (
            "GIT_TIMESTAMP",
            output("git", &["show", "-s", "--format=%ct", "HEAD"]),
        ),
        ("GIT_TAG", tracked_tag),
        (
            "GIT_DIRTY",
            description.map(|value| value.ends_with("-dirty").to_string()),
        ),
        (
            "COMPILER",
            output(
                &env::var("RUSTC").unwrap_or_else(|_| "rustc".into()),
                &["--version"],
            ),
        ),
        ("BUILD_GLIBC", output("getconf", &["GNU_LIBC_VERSION"])),
        ("FRONTEND", env::var("TYPOLOGUE_FRONTEND").ok()),
        ("MIN_GLIBC", env::var("TYPOLOGUE_MINIMUM_GLIBC").ok()),
    ];
    for (name, value) in fields {
        println!(
            "cargo:rustc-env=TYPOLOGUE_{name}={}",
            value.unwrap_or_default()
        );
    }
    #[cfg(feature = "desktop-shell")]
    {
        match env::var("CARGO_CFG_TARGET_OS").as_deref() {
            Ok("android") => {
                link_mobile_runtime("ANDROID", "translation", &["dl", "log", "m"]);
                link_mobile_runtime("ANDROID", "speech", &["android", "dl", "log", "m"]);
                link_mobile_runtime("ANDROID", "inference", &["dl", "log", "m"]);
            }
            Ok("ios") => {
                build_ios_bridge();
                link_mobile_runtime("IOS", "translation", &["c++"]);
                link_mobile_runtime("IOS", "inference", &["c++"]);
                link_mobile_runtime(
                    "IOS",
                    "speech",
                    &["c++", "framework=Foundation", "framework=CoreML"],
                );
            }
            Ok("macos") => build_macos_bridge(),
            _ => {}
        }
        tauri_build::build();
    }
}
