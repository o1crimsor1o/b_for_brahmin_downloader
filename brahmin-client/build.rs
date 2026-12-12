//! Embeds the app icon in the Windows executable.

/// Compiles the icon resource for Windows targets. Panics when the resource compiler is missing, so
/// an EXE never ships without its icon.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/brahmin-client.rc");
    println!("cargo:rerun-if-changed=assets/brahmin-client.ico");
    // The build script runs on the host, so `cfg!(windows)` would be wrong for a cross build.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/brahmin-client.rc", embed_resource::NONE)
            .manifest_required()
            .expect(
                "the Windows icon must be embedded: install llvm-rc (or set RC) for this target",
            );
    }
}
