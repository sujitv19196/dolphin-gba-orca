use std::path::Path;

/// Sidecars declared as `externalBin` in tauri.conf.json. Tauri fails the
/// build when one is missing, but happily bundles an empty (0-byte) file,
/// which then fails at runtime with a confusing error. Catch that here.
const SIDECARS: [&str; 2] = ["ffmpeg", "mediamtx"];

fn check_sidecars() {
    let target = std::env::var("TARGET").unwrap_or_default();
    let ext = if target.contains("windows") { ".exe" } else { "" };
    for name in SIDECARS {
        let path = format!("binaries/{name}-{target}{ext}");
        println!("cargo:rerun-if-changed={path}");
        // A missing file is reported by tauri_build with its own message.
        if let Ok(meta) = Path::new(&path).metadata() {
            if meta.len() == 0 {
                panic!(
                    "sidecar `{path}` is empty (0 bytes). Replace it with the real \
                     {name} binary for {target} before building."
                );
            }
        }
    }
}

fn main() {
    check_sidecars();
    tauri_build::build()
}
