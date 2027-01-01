fn main() {
    println!("cargo:rerun-if-changed=pilune-clean.res");
    // Limits the dependent DLLs as soon as Windows loads the PE image, even before main.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=pilune-clean=/DEPENDENTLOADFLAG:0x800");
        let dir = env!("CARGO_MANIFEST_DIR");
        println!("cargo:rustc-link-arg-bin=pilune-clean={dir}/pilune-clean.res");
        // With an embedded manifest Windows does not read a `.manifest` file next to it, where someone could slip in a
        // foreign DLL.
        println!("cargo:rustc-link-arg-bin=pilune-clean=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=pilune-clean=/MANIFESTINPUT:{dir}/../setup/setup.manifest");
    }
}
