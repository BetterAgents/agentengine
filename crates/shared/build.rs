fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|system| system == "macos") {
        // By default the linker writes the whole path of the file into every program. A copied folder would then go on
        // with the library of the first one.
        println!("cargo::rustc-link-arg=-Wl,-install_name,@rpath/libagentengine_shared.dylib");
    }
}
