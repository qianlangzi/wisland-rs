use windows::Win32::{
    Foundation::HWND,
    UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey},
};

const MOD_NOREPEAT: u32 = 0x4000;

pub fn parse_hotkey(spec: &str) -> Option<(u32, u32)> {
    let mut modifiers = MOD_NOREPEAT;
    let mut key = 0;
    for part in spec.split('+').map(|part| part.trim().to_lowercase()) {
        match part.as_str() {
            "alt" => modifiers |= 0x1,
            "ctrl" | "control" => modifiers |= 0x2,
            "shift" => modifiers |= 0x4,
            "win" => modifiers |= 0x8,
            "space" => key = 0x20,
            token => {
                let mut chars = token.chars();
                if let Some(character) = chars.next()
                    && chars.next().is_none()
                    && character.is_alphanumeric()
                {
                    let mut upper = character.to_uppercase();
                    if let Some(character) = upper.next()
                        && upper.next().is_none()
                    {
                        key = character as u32;
                    }
                } else if let Some(number) = token.strip_prefix('f')
                    && number.bytes().all(|byte| byte.is_ascii_digit())
                    && let Some(vk) = number
                        .parse::<u32>()
                        .ok()
                        .and_then(|value| value.checked_add(0x6f))
                {
                    key = vk;
                }
            }
        }
    }
    (key != 0).then_some((modifiers, key))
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
        assert_eq!(parse_hotkey(" Control ++ f24 "), Some((0x4002, 0x87)));
    }

    #[test]
    fn rejects_specs_without_a_key() {
        for spec in ["", " +  + ", "Ctrl+Alt", "Ctrl+Escape", "F-1", "Ctrl+?"] {
            assert_eq!(parse_hotkey(spec), None, "{spec}");
        }
    }

    #[test]
    fn preserves_reference_token_handling() {
        assert_eq!(parse_hotkey("unknown+A+9"), Some((0x4000, 0x39)));
        assert_eq!(parse_hotkey("F25"), Some((0x4000, 0x88)));
    }
}
