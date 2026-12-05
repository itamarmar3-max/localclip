fn main() {
    println!("cargo:rerun-if-changed=resources.rc");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=assets/paused.ico");
    // The manifest is embedded via resources.rc; stop the linker from adding its own.
    println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
    embed_resource::compile("resources.rc", embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
