//! The watchdog shares the program file with the bar but draws nothing. The graphics DLLs are loaded late, so it only
//! takes
//! a few MB of RAM: a DLL that was never called is not in memory.

const LAZY: [&str; 12] = [
    "d2d1", "d3d11", "dwrite", "dxgi", "dcomp", "dwmapi", "imm32", "winmm", "mmdevapi", "wlanapi", "iphlpapi", "secur32",
];

fn main() {
    println!("cargo:rerun-if-changed=../../CHANGELOG.md");
    let log = std::fs::read_to_string("../../CHANGELOG.md").unwrap();
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let notes = log.split("\n## ").find(|section| section.split_whitespace().next() == Some(&version))
        .map(|section| section.lines().skip(1).collect::<Vec<_>>().join("\n")).unwrap_or_default();
    std::fs::write(std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("notes.txt"), notes).unwrap();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=pilune.res");
    println!("cargo:rerun-if-changed=pilune.manifest");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    // The icon and the name in Alt+Tab and Task Manager. Made with `node tools/mockup-capture.mjs --logo`.
    println!("cargo:rustc-link-arg-bins={}/pilune.res", env!("CARGO_MANIFEST_DIR"));
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}/pilune.manifest", env!("CARGO_MANIFEST_DIR"));
    println!("cargo:rustc-link-lib=delayimp");
    for dll in LAZY {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}.dll");
    }
    // No warning when a DLL in the list is not used.
    println!("cargo:rustc-link-arg-bins=/IGNORE:4199");
}
