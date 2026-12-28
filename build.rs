fn main() {
    raw_decoder();
    jpegli_encoder();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=src/mf_video.cpp");
        println!("cargo:rerun-if-changed=src/shell.cpp");
        cc::Build::new()
            .cpp(true)
            .std("c++17")
            .flag_if_supported("/EHsc")
            .flag_if_supported("/utf-8")
            .file("src/mf_video.cpp")
            .file("src/shell.cpp")
            .compile("seamaestro_video");
        // GUID constants and COM only. Media Foundation is loaded on demand.
        println!("cargo:rustc-link-lib=mfuuid");
        println!("cargo:rustc-link-lib=ole32");
        println!("cargo:rustc-link-lib=shell32");
        println!("cargo:rustc-link-lib=user32");
        println!("cargo:rustc-link-lib=uuid");
    }
    #[cfg(windows)]
    windows_resources();
}

// Use the pinned static source set with the same CRT as the application.
fn raw_decoder() {
    let root = std::path::Path::new("vendor/libraw");
    println!("cargo:rerun-if-changed=vendor/libraw");
    println!("cargo:rerun-if-changed=src/libraw.cpp");
    let sources = include_str!("vendor/libraw/sources.txt");
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .include(root)
        .define("LIBRAW_NODLL", None)
        .define("LIBRAW_BUILDLIB", None)
        .define("USE_X3FTOOLS", None)
        .define("SEAMAESTRO_RAYON", None)
        .flag_if_supported("/EHsc")
        .flag_if_supported("/utf-8")
        .warnings(false)
        .files(sources.lines().map(|name| root.join(name)))
        .file("src/libraw.cpp")
        .compile("seamaestro_libraw");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-lib=ws2_32");
    }
}

#[cfg(windows)]
fn windows_resources() {
    let cut = std::env::var_os("CARGO_FEATURE_BG").is_some();
    let icon = if cut { "icon-cut.ico" } else { "icon.ico" };
    println!("cargo:rerun-if-changed={icon}");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_BG");
    println!("cargo:rerun-if-env-changed=SEAMAESTRO_CUT_MODEL");
    println!("cargo:rerun-if-env-changed=SEAMAESTRO_ORT_DLL");
    println!("cargo:rerun-if-env-changed=SEAMAESTRO_DML_DLL");
    println!("cargo:rerun-if-env-changed=SEAMAESTRO_ORT_SHARED_DLL");

    let mut res = winres::WindowsResource::new();

    res.set_icon(icon);

    if cut {
        cut_redist();
        res.set("FileDescription", "SeaMaestro Multiformat Image Resizer + Background Cut");
        res.set("ProductName", "SeaMaestro Image Resizer + Background Cut");
        res.set("InternalName", "SeaMaestroCut");
        res.set("OriginalFilename", "SeaMaestroCut.exe");
        res.set("Comments", "Multiformat batch/group image resizer with built-in AI background removal. Email: seamaestro@proton.me");
    } else {
        res.set("FileDescription", "SeaMaestro Multiformat Image Resizer");
        res.set("ProductName", "SeaMaestro Image Resizer");
        res.set("InternalName", "SeaMaestro");
        res.set("OriginalFilename", "SeaMaestro.exe");
        res.set("Comments", "Multiformat batch/group image resizer tool. Email: seamaestro@proton.me");
    }

    res.set("CompanyName", "Independent Developer — Capt. Volodymyr Gumanyuk");
    let version = if env!("CARGO_PKG_VERSION_PRE").is_empty() {
        format!("{}.0", env!("CARGO_PKG_VERSION"))
    } else {
        env!("CARGO_PKG_VERSION").to_owned()
    };
    res.set("FileVersion", &version);
    res.set("ProductVersion", &version);
    res.set("LegalCopyright", "Copyright (c) Captain Volodymyr Gumanyuk");

    res.set_manifest(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#);

    res.compile().unwrap();

    println!("cargo:rustc-link-lib=advapi32");
}

// Use the x64 redistributable shipped with the build tools, never DLLs from
// System32, PATH or a download made by the application.
#[cfg(windows)]
fn cut_redist() {
    use std::{env, path::PathBuf, process::Command};

    println!("cargo:rerun-if-env-changed=VCToolsRedistDir");
    let redist = env::var_os("VCToolsRedistDir").map(PathBuf::from).unwrap_or_else(|| {
        let cl = cc::windows_registry::find("x64", "cl.exe").expect("MSVC x64 required");
        let vc = std::path::Path::new(cl.get_program()).ancestors()
            .find(|p| p.ends_with("VC")).expect("Run from an x64 Developer Command Prompt");
        let version = vc.join("Auxiliary/Build/Microsoft.VCRedistVersion.default.txt");
        println!("cargo:rerun-if-changed={}", version.display());
        vc.join("Redist/MSVC").join(std::fs::read_to_string(version).expect("MSVC redist version").trim())
    });
    let dir = ["Microsoft.VC145.CRT", "Microsoft.VC143.CRT"].into_iter()
        .map(|name| redist.join("x64").join(name))
        .find(|p| p.is_dir()).expect("Install the x64 MSVC 2022 or 2026 redistributable build files");
    let ps = PathBuf::from(env::var_os("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0");
    let status = Command::new(ps.join("powershell.exe"))
        .env("PSModulePath", ps.join("Modules"))
        .env("SM_CRT", &dir)
        .args(["-NoProfile", "-NonInteractive", "-Command", r#"
            $ErrorActionPreference = 'Stop'
            foreach ($name in 'vcruntime140.dll','vcruntime140_1.dll','msvcp140.dll','msvcp140_1.dll') {
                $file = Join-Path $env:SM_CRT $name
                $sig = Get-AuthenticodeSignature -LiteralPath $file
                if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notlike '*O=Microsoft Corporation,*') {
                    throw "Invalid Microsoft signature on $file"
                }
            }
        "#]).status().expect("verify MSVC redistributable signatures");
    assert!(status.success(), "Cannot verify x64 Visual C++ redistributable");
    println!("cargo:rerun-if-changed={}", dir.display());
    println!("cargo:rustc-env=SEAMAESTRO_CRT_DIR={}", dir.display());
}
// Build only the encoder and its shared helpers. Highway selects SIMD at runtime.
// Never compile the whole executable for the build host's instruction set.
fn jpegli_encoder() {
    println!("cargo:rerun-if-changed=vendor/jpegli");
    println!("cargo:rerun-if-changed=src/jpegli.cpp");
    let highway = vcpkg::Config::new()
        .find_package("highway")
        .expect("static Highway is required for JPEG encoding");
    let mut build = cc::Build::new();
    build.cpp(true)
        .std("c++17")
        .include("vendor/jpegli")
        .include("vendor/jpegli/include")
        .includes(highway.include_paths)
        .define("HWY_STATIC_DEFINE", None)
        .define("_CRT_SECURE_NO_WARNINGS", None)
        .define("HWY_DISABLED_TARGETS",
            "(HWY_AVX3|HWY_AVX3_SPR|HWY_AVX3_ZEN4|HWY_RVV|HWY_SSSE3|HWY_SVE|HWY_SVE_256|HWY_SVE2|HWY_SVE2_128)")
        .flag_if_supported("/EHsc")
        .file("src/jpegli.cpp");
    for name in [
        "adaptive_quantization.cc",
        "bit_writer.cc",
        "bitstream.cc",
        "color_transform.cc",
        "common.cc",
        "destination_manager.cc",
        "downsample.cc",
        "encode.cc",
        "encode_finish.cc",
        "encode_streaming.cc",
        "entropy_coding.cc",
        "error.cc",
        "huffman.cc",
        "input.cc",
        "memory_manager.cc",
        "quant.cc",
        "simd.cc",
    ] {
        build.file(format!("vendor/jpegli/lib/jpegli/{name}"));
    }
    build.compile("seamaestro_jpegli");
}
