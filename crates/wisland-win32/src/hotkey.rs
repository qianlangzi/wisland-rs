use windows::Win32::{
    Foundation::HWND,
    UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey},
};

const MOD_NOREPEAT: u32 = 0x4000;

pub fn parse_hotkey(spec: &str) -> Option<(u32, u32)> {
    let mut modifiers = MOD_NOREPEAT;
    let mut key = None;
    for part in spec.split('+').map(|part| part.trim().to_lowercase()) {
        match part.as_str() {
            "alt" => modifiers |= 0x1,
            "ctrl" | "control" => modifiers |= 0x2,
            "shift" => modifiers |= 0x4,
            "win" => modifiers |= 0x8,
            token => {
                if key.is_some() {
                    return None;
                }
                key = Some(match token {
                    "space" => 0x20,
                    s if s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric() => {
                        s.as_bytes()[0].to_ascii_uppercase() as u32
                    }
                    s => {
                        let number = s.strip_prefix('f')?.parse::<u32>().ok()?;
                        if !(1..=24).contains(&number) {
                            return None;
                        }
                        0x6f + number
                    }
                });
            }
        }
    }
    Some((modifiers, key?))
}

#[derive(Default)]
pub struct HotkeyManager {
    registered: Vec<(isize, i32)>,
}

impl HotkeyManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, hwnd: isize, id: i32, spec: &str) -> bool {
        let Some((modifiers, key)) = parse_hotkey(spec) else {
            return false;
        };
        if hwnd == 0 || self.registered.contains(&(hwnd, id)) {
            return false;
        }
        if unsafe { RegisterHotKey(HWND(hwnd as *mut _), id, HOT_KEY_MODIFIERS(modifiers), key) }
            .is_err()
        {
            return false;
        }
        self.registered.push((hwnd, id));
        true
    }

    pub fn unregister_all(&mut self, hwnd: isize) {
        self.registered.retain(|&(owner, id)| {
            if owner == hwnd {
                let _ = unsafe { UnregisterHotKey(HWND(hwnd as *mut _), id) };
                false
            } else {
                true
            }
        });
    }

    pub fn unregister(&mut self, hwnd: isize, id: i32) {
        if let Some(index) = self
            .registered
            .iter()
            .position(|entry| *entry == (hwnd, id))
        {
            let _ = unsafe { UnregisterHotKey(HWND(hwnd as *mut _), id) };
            self.registered.swap_remove(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_hotkeys() {
        assert_eq!(parse_hotkey("Ctrl+Alt+I"), Some((0x4003, 0x49)));
        assert_eq!(parse_hotkey("Shift+F12"), Some((0x4004, 0x7b)));
        assert_eq!(parse_hotkey("Win+Space"), Some((0x4008, 0x20)));
        assert_eq!(parse_hotkey(" Control + f24 "), Some((0x4002, 0x87)));
    }

    #[test]
    fn rejects_specs_without_a_key() {
        for spec in ["", " +  + ", "Ctrl+Alt", "Ctrl+Escape", "F-1", "Ctrl+?"] {
            assert_eq!(parse_hotkey(spec), None, "{spec}");
        }
    }

    #[test]
    fn rejects_misspellings_extra_keys_and_invalid_function_keys() {
        for spec in [
            "Ctrl+Altt+Q",
            "Ctrl+Shift+A+B",
            "F25",
            "Ctrl+F0",
            "Ctrl++Q",
            "Alt+中",
        ] {
            assert_eq!(parse_hotkey(spec), None, "{spec}");
        }
    }
}
