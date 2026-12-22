fn main() {
    // Windows must look for system DLLs in System32 only, never next to the program: a portable
    // exe often runs from the downloads folder. 0x800 is LOAD_LIBRARY_SEARCH_SYSTEM32.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    println!("cargo:rerun-if-changed=res");
    embed_resource::compile_for("res/app.rc", ["umt-image-viewer"], embed_resource::NONE)
        .manifest_required()
        .expect("the Windows resource compiler is required");
}
