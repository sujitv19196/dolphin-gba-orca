//! macOS window enumeration via `CGWindowListCopyWindowInfo`.
//!
//! The `hwnd` handed to the rest of the app is the `CGWindowID`. Capture is
//! done with FFmpeg's `avfoundation` screen grabber cropped to the window's
//! bounds (see `stream::capture_input_args`), so these helpers only need to
//! enumerate windows and report their geometry.
//!
//! Note: since macOS 10.15, window titles (`kCGWindowName`) are only
//! returned when the app has Screen Recording permission. Without it every
//! title is empty and no GBA window can be detected.

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_graphics::display::CGDisplay;
use core_graphics::window::{
    copy_window_info, kCGNullWindowID, kCGWindowBounds, kCGWindowLayer,
    kCGWindowListOptionIncludingWindow, kCGWindowListOptionOnScreenOnly, kCGWindowName,
    kCGWindowNumber, kCGWindowOwnerPID, CGWindowID,
};
use serde::Serialize;

#[derive(Serialize, Clone, Debug)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub title: String,
    pub pid: u32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub gba_slot: Option<u8>,
}

type Dict = CFDictionary<CFString, CFType>;

fn get<'a>(dict: &'a Dict, key: core_foundation::string::CFStringRef) -> Option<CFType> {
    let key = unsafe { CFString::wrap_under_get_rule(key) };
    dict.find(&key).map(|v| v.clone())
}

fn get_i64(dict: &Dict, key: core_foundation::string::CFStringRef) -> Option<i64> {
    get(dict, key)?.downcast::<CFNumber>()?.to_i64()
}

fn get_string(dict: &Dict, key: core_foundation::string::CFStringRef) -> Option<String> {
    Some(get(dict, key)?.downcast::<CFString>()?.to_string())
}

/// Window bounds in global display points (origin top-left of main display).
fn get_bounds(dict: &Dict) -> Option<(f64, f64, f64, f64)> {
    let b = get(dict, unsafe { kCGWindowBounds })?.downcast::<CFDictionary>()?;
    let b: Dict = unsafe { CFDictionary::wrap_under_get_rule(b.as_concrete_TypeRef()) };
    let num = |k: &str| -> Option<f64> {
        b.find(&CFString::new(k))?.downcast::<CFNumber>()?.to_f64()
    };
    Some((num("X")?, num("Y")?, num("Width")?, num("Height")?))
}

fn window_dicts(option: u32, relative_to: CGWindowID) -> Vec<Dict> {
    let Some(arr) = copy_window_info(option, relative_to) else { return Vec::new(); };
    let arr: CFArray<Dict> = unsafe { CFArray::wrap_under_get_rule(arr.as_concrete_TypeRef()) };
    arr.iter().map(|d| d.clone()).collect()
}

fn to_info(d: &Dict) -> Option<WindowInfo> {
    // Layer 0 = normal application windows (skip menu bar, dock, overlays).
    if get_i64(d, unsafe { kCGWindowLayer })? != 0 {
        return None;
    }
    let title = get_string(d, unsafe { kCGWindowName }).unwrap_or_default();
    if title.is_empty() {
        return None;
    }
    let id = get_i64(d, unsafe { kCGWindowNumber })?;
    let pid = get_i64(d, unsafe { kCGWindowOwnerPID }).unwrap_or(0);
    let (x, y, w, h) = get_bounds(d).unwrap_or((0.0, 0.0, 0.0, 0.0));
    Some(WindowInfo {
        hwnd: id as isize,
        gba_slot: crate::detect_gba_slot(&title),
        title,
        pid: pid as u32,
        x: x as i32,
        y: y as i32,
        width: w as i32,
        height: h as i32,
    })
}

#[tauri::command]
pub fn list_windows() -> Vec<WindowInfo> {
    window_dicts(kCGWindowListOptionOnScreenOnly, kCGNullWindowID)
        .iter()
        .filter_map(to_info)
        .collect()
}

#[tauri::command]
pub fn list_gba_windows() -> Vec<WindowInfo> {
    list_windows().into_iter().filter(|w| w.gba_slot.is_some()).collect()
}

fn find_window(id: isize) -> Option<Dict> {
    window_dicts(kCGWindowListOptionIncludingWindow, id as CGWindowID)
        .into_iter()
        .find(|d| get_i64(d, unsafe { kCGWindowNumber }) == Some(id as i64))
}

pub fn is_window_alive(hwnd: isize) -> bool {
    find_window(hwnd).is_some()
}

/// A window that exists but isn't in the on-screen list is minimized (or on
/// another Space / hidden app).
pub fn is_window_minimized(hwnd: isize) -> bool {
    if !is_window_alive(hwnd) {
        return false;
    }
    !window_dicts(kCGWindowListOptionOnScreenOnly, kCGNullWindowID)
        .iter()
        .any(|d| get_i64(d, unsafe { kCGWindowNumber }) == Some(hwnd as i64))
}

/// Un-minimizing another app's window requires the Accessibility API, which
/// needs a separate user permission; not implemented. The user must keep the
/// GBA windows visible while streaming.
pub fn restore_window_silent(_hwnd: isize) {}

/// Crop rectangle (in captured-screen *pixels*) for a window on the main
/// display: `(x, y, width, height)`, all even so yuv420p encoders accept it.
pub fn window_crop_pixels(hwnd: isize) -> Option<(u32, u32, u32, u32)> {
    let d = find_window(hwnd)?;
    let (x, y, w, h) = get_bounds(&d)?;
    let main = CGDisplay::main();
    let points_wide = main.bounds().size.width;
    // Pixel width of the current mode (2x on Retina); CGDisplayPixelsWide
    // reports points for HiDPI modes, so use the display mode instead.
    let pixels_wide = main.display_mode().map(|m| m.pixel_width()).unwrap_or(0) as f64;
    let scale = if points_wide > 0.0 && pixels_wide > 0.0 { pixels_wide / points_wide } else { 1.0 };
    let even = |v: f64| ((v * scale).max(0.0) as u32) & !1;
    Some((even(x), even(y), even(w).max(2), even(h).max(2)))
}

// ---- Privacy permissions (TCC) ----
//
// Screen Recording: needed to read window titles (GBA detection) and to
// capture pixels. `CGRequestScreenCaptureAccess` shows the standard system
// dialog the first time and adds the app to the list in System Settings;
// macOS only applies a grant after the app is relaunched.
//
// Accessibility: needed for `CGEventPost` (Controller over Stream). Unlike
// Screen Recording, a grant takes effect immediately.

mod tcc {
    use core_foundation::dictionary::CFDictionaryRef;
    use core_foundation::string::CFStringRef;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        pub fn CGPreflightScreenCaptureAccess() -> bool;
        pub fn CGRequestScreenCaptureAccess() -> bool;
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        pub fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
        pub static kAXTrustedCheckOptionPrompt: CFStringRef;
    }
}

pub fn screen_capture_granted() -> bool {
    unsafe { tcc::CGPreflightScreenCaptureAccess() }
}

/// Shows the system Screen Recording prompt if access hasn't been granted.
/// macOS only shows the dialog once per app; later calls are no-ops.
pub fn request_screen_capture() -> bool {
    screen_capture_granted() || unsafe { tcc::CGRequestScreenCaptureAccess() }
}

/// Whether we may post synthetic input events. With `prompt`, an untrusted
/// app gets the system "grant Accessibility access" dialog.
pub fn accessibility_granted(prompt: bool) -> bool {
    use core_foundation::boolean::CFBoolean;
    use core_foundation::string::CFString;
    unsafe {
        let key = CFString::wrap_under_get_rule(tcc::kAXTrustedCheckOptionPrompt);
        let opts = CFDictionary::from_CFType_pairs(&[(
            key.as_CFType(),
            CFBoolean::from(prompt).as_CFType(),
        )]);
        tcc::AXIsProcessTrustedWithOptions(opts.as_concrete_TypeRef())
    }
}

/// Opens the matching pane of System Settings → Privacy & Security.
pub fn open_privacy_pane(kind: &str) {
    let anchor = match kind {
        "screen" => "Privacy_ScreenCapture",
        "accessibility" => "Privacy_Accessibility",
        _ => return,
    };
    let url = format!("x-apple.systempreferences:com.apple.preference.security?{anchor}");
    if let Err(e) = std::process::Command::new("open").arg(url).spawn() {
        tracing::warn!("[permissions] failed to open System Settings: {e}");
    }
}
