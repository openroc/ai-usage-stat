//! Puts the app's icon in the executable, so Explorer shows it too.
//!
//! The window carries the same icon at runtime; this one is the file's own.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/icon.rc");
    embed_resource::compile("assets/icon.rc", embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
