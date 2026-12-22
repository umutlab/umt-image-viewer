fn main() {
    println!("cargo:rerun-if-changed=res");
    embed_resource::compile_for("res/app.rc", ["umt-image-viewer"], embed_resource::NONE)
        .manifest_required()
        .expect("the Windows resource compiler is required");
}
