//! Embeds the application manifest: it asks for themed common controls (the current Windows look
//! for trackbars and buttons) and for per-monitor DPI awareness.

use std::path::Path;

fn main() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("WinSnowRoll.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    // "bins": the manifest is for the program, not for the test executable.
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
}
