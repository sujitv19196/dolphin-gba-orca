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

/// The `screencapturekit` crate's Swift bridge links `libswift_Concurrency`
/// via `@rpath`. Its build script adds `/usr/lib/swift` as an rpath, but
/// `rustc-link-arg` from a dependency never reaches the final binary, so
/// without this the app aborts at launch ("Library not loaded:
/// @rpath/libswift_Concurrency.dylib"). The library ships with macOS 12+.
fn add_swift_rpath() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
}

fn main() {
    check_sidecars();
    add_swift_rpath();
    tauri_build::build()
}
