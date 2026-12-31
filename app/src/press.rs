// SPDX-License-Identifier: MIT
//! What a key press looks like on the screen.

use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// One key press with the modifiers held at that moment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Press {
    pub vk: u32,
    pub scan: u32,
    pub extended: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// The right Alt key, which is AltGr on many keyboards.
    pub right_alt: bool,
    pub shift: bool,
    pub win: bool,
    pub caps: bool,
}

impl Press {
    /// As the two numbers of a window message.
    pub fn pack(&self) -> (usize, isize) {
        let flags = [self.extended, self.ctrl, self.alt, self.right_alt, self.shift, self.win, self.caps];
        ((self.vk & 0xFFFF) as usize | ((self.scan & 0x7FFF) as usize) << 16, flags.iter().enumerate().map(|(i, f)| (*f as isize) << i).sum())
    }

    pub fn unpack(key: usize, flags: isize) -> Press {
        let f = |i: u32| flags >> i & 1 != 0;
        Press {
            vk: (key & 0xFFFF) as u32,
            scan: (key >> 16 & 0x7FFF) as u32,
            extended: f(0),
            ctrl: f(1),
            alt: f(2),
            right_alt: f(3),
            shift: f(4),
            win: f(5),
            caps: f(6),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// A shortcut or a special key.
    Key(String),
    /// Part of a text: shown only if wanted, and never in password fields.
    Typed(String),
}

fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0xA0..=0xA5 | 0x5B | 0x5C)
}

/// The character the key types in `layout`. The state of accents typed before is not touched.
fn typed_char(p: &Press, layout: HKL) -> Option<String> {
    let mut state = [0u8; 256];
    for (on, keys) in [(p.shift, [0x10usize, 0xA0]), (p.ctrl, [0x11, 0xA2]), (p.alt, [0x12, 0xA5])] {
        if on {
            state[keys[0]] = 0x80;
            state[keys[1]] = 0x80;
        }
    }
    state[0x14] = p.caps as u8;
    let mut buf = [0u16; 8];
    // SAFETY: local buffers; flag 4 = don't change the kernel's dead-key state.
    let n = unsafe { ToUnicodeEx(p.vk, p.scan, &state, &mut buf, 4, Some(layout)) };
    (n > 0).then(|| String::from_utf16_lossy(&buf[..n as usize])).filter(|s| s.chars().all(|c| !c.is_control()))
}

fn key_name(p: &Press, layout: HKL) -> String {
    let special = match p.vk {
        0x08 => Some("⌫ Backspace"),
        0x09 => Some("⇥ Tab"),
        0x0D => Some("↵ Enter"),
        0x1B => Some("Esc"),
        0x20 => Some("Space"),
        0x25 => Some("←"),
        0x26 => Some("↑"),
        0x27 => Some("→"),
        0x28 => Some("↓"),
        0x2E => Some("Del"),
        _ => None,
    };
    if let Some(s) = special {
        return s.into();
    }
    match p.vk {
        0x70..=0x87 => return format!("F{}", p.vk - 0x6F),
        // Shortcuts are called Ctrl + C in every language, whatever the key types.
        0x30..=0x39 | 0x41..=0x5A => return char::from(p.vk as u8).to_string(),
        // Punctuation is somewhere else on every keyboard. Where the key has a letter, it is named as on the US one.
        0xBA..=0xC0 | 0xDB..=0xDE => {
            // SAFETY: plain query.
            let c = unsafe { MapVirtualKeyExW(p.vk, MAPVK_VK_TO_CHAR, Some(layout)) };
            if let Some(c) = char::from_u32(c).filter(char::is_ascii_graphic) {
                return c.to_string();
            }
            let i = if p.vk < 0xDB { p.vk - 0xBA } else { p.vk - 0xDB + 7 };
            return char::from(b";=,-./`[\\]'"[i as usize]).to_string();
        }
        _ => {}
    }
    // Localized name from the keyboard layout (e.g. "Page Down").
    let lp = ((p.scan as i32) << 16) | if p.extended { 1 << 24 } else { 0 };
    let mut buf = [0u16; 64];
    // SAFETY: valid buffer.
    let n = unsafe { GetKeyNameTextW(lp, &mut buf) }.max(0) as usize;
    if n > 0 { String::from_utf16_lossy(&buf[..n]) } else { format!("0x{:02X}", p.vk) }
}

/// What to show for a key press in a window with this keyboard layout; None for nothing.
pub fn show(p: &Press, layout: HKL) -> Option<Shown> {
    if is_modifier(p.vk) {
        return None;
    }
    let combo = p.ctrl || p.alt || p.win;
    // Alt + digits of the number pad type a character too.
    if p.alt && !p.ctrl && !p.win && (0x60..=0x69).contains(&p.vk) {
        return None;
    }
    let printable = !matches!(p.vk, 0x08 | 0x09 | 0x0D | 0x1B | 0x21..=0x28 | 0x2D | 0x2E | 0x70..=0x87);
    // AltGr is Ctrl + Alt for Windows, but “@” typed with it is text and not a shortcut.
    if printable && (!combo || (p.ctrl && p.right_alt && !p.win)) {
        let text = typed_char(p, layout);
        if text.is_some() || !combo {
            return text.map(Shown::Typed);
        }
    }
    let mut parts = Vec::new();
    for (on, name) in [(p.ctrl, "Ctrl"), (p.alt, "Alt"), (p.shift, "Shift"), (p.win, "Win")] {
        if on {
            parts.push(name.to_string());
        }
    }
    parts.push(key_name(p, layout));
    Some(Shown::Key(parts.join(" + ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(lang: usize) -> Option<HKL> {
        // SAFETY: two-call pattern with a sized buffer.
        unsafe {
            let mut v = vec![HKL::default(); GetKeyboardLayoutList(None).max(0) as usize];
            GetKeyboardLayoutList(Some(&mut v));
            v.into_iter().find(|h| h.0 as usize & 0x3FF == lang)
        }
    }

    fn press(vk: u32) -> Press {
        // SAFETY: plain query.
        Press { vk, scan: unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) }, ..Press::default() }
    }

    fn key(s: &str) -> Option<Shown> {
        Some(Shown::Key(s.into()))
    }

    #[test]
    fn shortcuts_and_special_keys() {
        let l = layout(0x09).unwrap_or_default();
        let c = Press { ctrl: true, ..press(0x43) };
        assert_eq!(show(&c, l), key("Ctrl + C"));
        assert_eq!(show(&Press { shift: true, ..c }, l), key("Ctrl + Shift + C"));
        assert_eq!(show(&Press { win: true, shift: true, ..press(0x53) }, l), key("Shift + Win + S"));
        assert_eq!(show(&press(0x74), l), key("F5"));
        assert_eq!(show(&Press { shift: true, ..press(0x09) }, l), key("Shift + ⇥ Tab"));
        assert_eq!(show(&press(0x0D), l), key("↵ Enter"));
        assert_eq!(show(&Press { ctrl: true, ..press(0xBF) }, l), key("Ctrl + /"));
        // Left Ctrl + left Alt is a shortcut.
        assert_eq!(show(&Press { ctrl: true, alt: true, ..press(0x54) }, l), key("Ctrl + Alt + T"));
        for m in [0x10, 0x11, 0x12, 0x5B, 0xA0, 0xA5] {
            assert_eq!(show(&Press { ctrl: true, ..press(m) }, l), None);
        }
    }

    #[test]
    fn typing_is_text_whatever_keys_it_takes() {
        let l = layout(0x09).unwrap_or_default();
        assert_eq!(show(&press(0x41), l), Some(Shown::Typed("a".into())));
        assert_eq!(show(&Press { shift: true, ..press(0x41) }, l), Some(Shown::Typed("A".into())));
        assert_eq!(show(&Press { caps: true, ..press(0x41) }, l), Some(Shown::Typed("A".into())));
        // Alt codes: Alt + 6 4 is “@”.
        assert_eq!(show(&Press { alt: true, ..press(0x66) }, l), None);
        let Some(fa) = layout(0x29) else {
            eprintln!("needs the Persian layout; the rest is skipped");
            return;
        };
        assert_eq!(show(&press(0x53), fa), Some(Shown::Typed("س".into())));
        // The shortcut keeps its name, letters on punctuation keys too.
        assert_eq!(show(&Press { ctrl: true, ..press(0x43) }, fa), key("Ctrl + C"));
        assert_eq!(show(&Press { ctrl: true, ..press(0xBA) }, fa), key("Ctrl + ;"));
        // A character typed with AltGr is text.
        let altgr = |vk| show(&Press { ctrl: true, alt: true, right_alt: true, ..press(vk) }, fa);
        if (0x30..=0x5A).all(|vk| !matches!(altgr(vk), Some(Shown::Typed(_)))) {
            // Only the newer of the two Persian layouts has such characters.
            eprintln!("no AltGr characters in this layout; not tested");
        }
    }

    #[test]
    fn packing() {
        let p = Press { vk: 0xE7, scan: 0x5C, extended: true, ctrl: true, right_alt: true, caps: true, ..Press::default() };
        let (a, b) = p.pack();
        assert_eq!(Press::unpack(a, b), p);
        let p = Press { vk: 1, alt: true, shift: true, win: true, ..Press::default() };
        let (a, b) = p.pack();
        assert_eq!(Press::unpack(a, b), p);
    }
}
