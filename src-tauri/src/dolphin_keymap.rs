//! Dolphin `GBA.ini` matching the keys `input.rs` injects per slot, so a host
//! can set up all four "GBA (Integrated)" ports in one step instead of
//! binding 40 buttons by hand.
//!
//! The physical keys per slot must stay in sync with `SLOT_VK` (Windows) and
//! `SLOT_KC` (macOS) in `input.rs`. Key and device names are Dolphin's own:
//! DInput on Windows (`DInput/NamedKeys.h`), Quartz on macOS
//! (`QuartzKeyboardAndMouse.mm`). Linux is absent because key injection
//! isn't implemented there yet.

/// Dolphin control names, in the same order as each slot row below.
const CONTROLS: [&str; 10] = [
    "D-Pad/Up", "D-Pad/Down", "D-Pad/Left", "D-Pad/Right",
    "Buttons/A", "Buttons/B", "Buttons/L", "Buttons/R",
    "Buttons/START", "Buttons/SELECT",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DolphinOs {
    Windows,
    Macos,
}

impl DolphinOs {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "windows" | "win" => Some(Self::Windows),
            "macos" | "mac" | "darwin" => Some(Self::Macos),
            _ => None,
        }
    }

    /// The OS GBA Orca itself is running on, if it can inject keys there.
    pub fn host() -> Option<Self> {
        if cfg!(windows) {
            Some(Self::Windows)
        } else if cfg!(target_os = "macos") {
            Some(Self::Macos)
        } else {
            None
        }
    }

    fn device(self) -> &'static str {
        match self {
            Self::Windows => "DInput/0/Keyboard Mouse",
            Self::Macos => "Quartz/0/Keyboard & Mouse",
        }
    }

    /// Per slot (index 0 = slot 1), Dolphin's key name for each control.
    fn keys(self) -> [[&'static str; 10]; 4] {
        match self {
            Self::Windows => [
                ["UP", "DOWN", "LEFT", "RIGHT", "Z", "X", "C", "V", "B", "BACK"],
                ["W", "S", "A", "D", "E", "Q", "R", "T", "F", "G"],
                ["I", "K", "J", "L", "P", "O", "U", "Y", "H", "N"],
                ["NUMPAD8", "NUMPAD5", "NUMPAD4", "NUMPAD6", "NUMPAD1",
                 "NUMPAD2", "NUMPAD3", "NUMPAD0", "NUMPAD9", "DECIMAL"],
            ],
            Self::Macos => [
                ["Up Arrow", "Down Arrow", "Left Arrow", "Right Arrow",
                 "Z", "X", "C", "V", "B", "Backspace"],
                ["W", "S", "A", "D", "E", "Q", "R", "T", "F", "G"],
                ["I", "K", "J", "L", "P", "O", "U", "Y", "H", "N"],
                ["Keypad 8", "Keypad 5", "Keypad 4", "Keypad 6", "Keypad 1",
                 "Keypad 2", "Keypad 3", "Keypad 0", "Keypad 9", "Keypad ."],
            ],
        }
    }
}

/// Full `GBA.ini` contents for all four GBA ports.
pub fn gba_ini(os: DolphinOs) -> String {
    let mut out = String::new();
    for (i, keys) in os.keys().iter().enumerate() {
        out.push_str(&format!("[GBA{}]\n", i + 1));
        out.push_str(&format!("Device = {}\n", os.device()));
        for (control, key) in CONTROLS.iter().zip(keys) {
            out.push_str(&format!("{control} = `{key}`\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The macOS output must match the GBA.ini verified working in Dolphin.
    #[test]
    fn macos_matches_verified_ini() {
        let ini = gba_ini(DolphinOs::Macos);
        assert_eq!(ini.lines().count(), 4 * 12);
        for line in [
            "[GBA1]",
            "Device = Quartz/0/Keyboard & Mouse",
            "D-Pad/Up = `Up Arrow`",
            "Buttons/SELECT = `Backspace`",
            "[GBA2]",
            "Buttons/A = `E`",
            "Buttons/START = `F`",
            "[GBA4]",
            "Buttons/SELECT = `Keypad .`",
        ] {
            assert!(ini.lines().any(|l| l == line), "missing line: {line}");
        }
    }

    #[test]
    fn windows_uses_dinput_names() {
        let ini = gba_ini(DolphinOs::Windows);
        assert!(ini.contains("Device = DInput/0/Keyboard Mouse"));
        assert!(ini.contains("D-Pad/Up = `UP`"));
        assert!(ini.contains("Buttons/SELECT = `BACK`"));
        assert!(ini.contains("Buttons/SELECT = `DECIMAL`"));
    }
}
