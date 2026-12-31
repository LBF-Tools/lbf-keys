// SPDX-License-Identifier: MIT
//! Is the text field that has the keyboard a password field? Classic windows say so with a style; browsers, Electron, WPF
//! and Store apps only through UI Automation. That is a call into the other program, so it is made on a thread of its own:
//! our window owns the keyboard hook, and every key typed would wait for it.
//! (LBF Type and LBF Keys use the same file.)

use lbf_ui::UiHandle;
use std::sync::mpsc::{Sender, channel};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement, UIA_DocumentControlTypeId, UIA_PaneControlTypeId, UIA_WindowControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongW, GetWindowThreadProcessId,
};
use windows::core::Interface;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Password,
    Other,
    /// The program does not answer, or does not say yet where the keyboard is. Treated like a password field.
    Unknown,
}

/// The control with the keyboard in the active window.
pub fn focused_window() -> HWND {
    // SAFETY: GUI-thread info query.
    unsafe {
        let mut gi = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let _ = GetGUIThreadInfo(GetWindowThreadProcessId(GetForegroundWindow(), None), &mut gi);
        gi.hwndFocus
    }
}

fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 64];
    // SAFETY: valid buffer.
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize]).to_ascii_lowercase()
}

/// What can be told without asking the other program: the password style, and plain Windows text boxes.
fn by_style(focus: HWND) -> Option<Field> {
    // “Edit”, “RichEdit20W”, “WindowsForms10.EDIT.app…”
    if !class_of(focus).contains("edit") {
        return None;
    }
    // SAFETY: plain window query.
    let style = unsafe { GetWindowLongW(focus, GWL_STYLE) as u32 };
    Some(if style & 0x20 /* ES_PASSWORD */ != 0 { Field::Password } else { Field::Other })
}

/// `browser`: the keyboard is in a window of a browser (or of a program built with one).
fn by_element(e: &IUIAutomationElement, browser: bool) -> Field {
    // SAFETY: property reads on a valid element.
    unsafe {
        match e.CurrentIsPassword() {
            Ok(p) if p.as_bool() => return Field::Password,
            Ok(_) => {}
            Err(_) => return Field::Unknown,
        }
        // Browsers build the description of a page only when somebody asks for it. Until it is there, they name the whole
        // page instead of the field.
        let whole = [UIA_DocumentControlTypeId, UIA_PaneControlTypeId, UIA_WindowControlTypeId];
        if browser && e.CurrentControlType().is_ok_and(|t| whole.contains(&t)) { Field::Unknown } else { Field::Other }
    }
}

pub struct Asker(IUIAutomation);

impl Asker {
    /// COM has to be initialised on this thread.
    pub fn new() -> Option<Asker> {
        // SAFETY: COM calls with valid arguments.
        unsafe {
            let a: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
            if let Ok(a2) = a.cast::<IUIAutomation2>() {
                // Programs that hang: “unknown” is a good enough answer.
                let _ = a2.SetConnectionTimeout(500);
                let _ = a2.SetTransactionTimeout(500);
            }
            Some(Asker(a))
        }
    }

    pub fn ask(&self) -> Field {
        let focus = focused_window();
        if focus.is_invalid() {
            return Field::Unknown;
        }
        by_style(focus).unwrap_or_else(|| {
            let class = class_of(focus);
            let browser = class.starts_with("chrome") || class.starts_with("mozilla");
            // SAFETY: COM call on a valid object.
            unsafe { self.0.GetFocusedElement() }.map_or(Field::Unknown, |e| by_element(&e, browser))
        })
    }
}

/// Answers questions one after the other on its own thread, as `(number, Field)` posted to a window.
pub struct Watcher(Sender<u64>);

impl Watcher {
    pub fn start(to: UiHandle, msg: u32) -> Watcher {
        let (tx, rx) = channel::<u64>();
        std::thread::spawn(move || {
            let _com = lbf_win::com::ComGuard::mta();
            // Loaded with the first question only.
            let mut asker = None;
            for n in rx {
                if asker.is_none() {
                    asker = Asker::new();
                }
                to.post(msg, (n, asker.as_ref().map_or(Field::Unknown, Asker::ask)));
            }
        });
        Watcher(tx)
    }

    pub fn ask(&self, n: u64) {
        let _ = self.0.send(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WINDOW_STYLE};
    use windows::core::{PCWSTR, w};

    #[test]
    fn password_fields_are_recognised() {
        let _com = lbf_win::com::ComGuard::sta();
        let asker = Asker::new().expect("UI Automation");
        // Windows that are never shown.
        let ask = |class: PCWSTR, style: u32| {
            // SAFETY: a window of our own.
            unsafe {
                let h = CreateWindowExW(WINDOW_EX_STYLE(0), class, w!("x"), WINDOW_STYLE(style), 0, 0, 100, 20, None, None, None, None).unwrap();
                let e = asker.0.ElementFromHandle(h).unwrap();
                let r = (by_style(h), by_element(&e, false), by_element(&e, true));
                let _ = DestroyWindow(h);
                r
            }
        };
        assert_eq!(ask(w!("EDIT"), 0x20), (Some(Field::Password), Field::Password, Field::Password));
        assert_eq!(ask(w!("EDIT"), 0).0, Some(Field::Other));
        // 0x20 means something else for other windows.
        let (style, element, _) = ask(w!("STATIC"), 0x20);
        assert_eq!((style, element), (None, Field::Other));
        // Only the whole window is known: in a browser the field is not described yet.
        let (_, element, in_browser) = ask(w!("#32770"), 0);
        assert_eq!((element, in_browser), (Field::Other, Field::Unknown));
    }
}
