fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/brahmin-client.rc");
    println!("cargo:rerun-if-changed=assets/brahmin-client.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/brahmin-client.rc", embed_resource::NONE)
            .manifest_required()
            .expect(
                "the Windows icon must be embedded: install llvm-rc (or set RC) for this target",
            );
    }
}
