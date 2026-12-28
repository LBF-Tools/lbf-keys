// SPDX-License-Identifier: MIT
//! Click-through, top-most overlay that shows recent key combinations as bubbles.

use crate::WINDOW_CLASS;
use lbf_core::{AppPaths, settings as cfg};
use lbf_i18n::tr;
use lbf_ui::layout::Rect;
use lbf_ui::tray::{self, TrayIcon};
use lbf_ui::window::{self, WindowSpec};
use lbf_ui::{Handler, Win};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const MSG_KEY: u32 = lbf_ui::WM_TOOL + 1;
const MSG_MOUSE: u32 = lbf_ui::WM_TOOL + 2;
const MSG_TRAY: u32 = lbf_ui::WM_TOOL + 3;
const TIMER_FADE: usize = 1;
const SHOW_FOR: Duration = Duration::from_millis(2500);
const KEY_COLOR: COLORREF = COLORREF(0x0001_0101); // transparent colour key

const MENU_PAUSE: u16 = 900;
const MENU_TYPING: u16 = 901;
const MENU_MOUSE: u16 = 902;
const MENU_TOP: u16 = 903;
const MENU_EXIT: u16 = 999;

static OVERLAY: AtomicIsize = AtomicIsize::new(0);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    show_typing: bool,
    show_mouse: bool,
    top: bool,
}

struct Bubble {
    text: String,
    at: Instant,
}

struct App {
    paths: AppPaths,
    settings: Settings,
    bubbles: Vec<Bubble>,
    paused: bool,
    tray: Option<TrayIcon>,
    hooks: Vec<HHOOK>,
    taskbar_created: u32,
}

pub fn run(paths: AppPaths) {
    let settings: Settings = cfg::load(&paths.settings_file());
    let app = App { paths, settings, bubbles: vec![], paused: false, tray: None, hooks: vec![], taskbar_created: tray::taskbar_created_message() };
    let spec = WindowSpec {
        class: WINDOW_CLASS.into(),
        title: tr("app-title"),
        width: 800,
        height: 90,
        min_width: 100,
        min_height: 40,
        accept_files: false,
        main: true,
        popup: true,
    };
    if window::create(spec, Box::new(app)).is_ok() {
        lbf_ui::run();
    }
}

// ---- hooks (keep callbacks minimal: post and return) ---------------------------

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: hook contract; KBDLLHOOKSTRUCT is valid for HC_ACTION.
    unsafe {
        if code == HC_ACTION as i32 {
            let k = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let packed = (k.vkCode as usize) | ((k.scanCode as usize) << 16) | (((k.flags.0 & 1) as usize) << 30) | ((down as usize) << 31);
            let h = OVERLAY.load(Ordering::Relaxed);
            if h != 0 {
                let _ = PostMessageW(Some(HWND(h as *mut _)), MSG_KEY, WPARAM(packed), LPARAM(0));
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: hook contract.
    unsafe {
        if code == HC_ACTION as i32 && matches!(wparam.0 as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_MOUSEWHEEL) {
            let h = OVERLAY.load(Ordering::Relaxed);
            if h != 0 {
                let _ = PostMessageW(Some(HWND(h as *mut _)), MSG_MOUSE, wparam, LPARAM(0));
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

fn key_name(vk: u32, scan: u32, extended: bool) -> String {
    let special = match vk {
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
        0x5B | 0x5C => Some("Win"),
        _ => None,
    };
    if let Some(s) = special {
        return s.into();
    }
    if (0x70..=0x87).contains(&vk) {
        return format!("F{}", vk - 0x6F);
    }
    // Localized name from the keyboard layout (e.g. "Ctrl", "F5", "Page Down").
    let lp = ((scan as i32) << 16) | if extended { 1 << 24 } else { 0 };
    let mut buf = [0u16; 64];
    // SAFETY: valid buffer.
    let n = unsafe { GetKeyNameTextW(lp, &mut buf) } as usize;
    if n > 0 { String::from_utf16_lossy(&buf[..n]) } else { format!("0x{vk:02X}") }
}

fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0xA0..=0xA5 | 0x5B | 0x5C)
}

/// Character a key would type in the foreground window's layout (for "show typing").
fn typed_char(vk: u32, scan: u32) -> Option<String> {
    // SAFETY: keyboard-state and layout queries; buffer is local.
    unsafe {
        let fg = GetForegroundWindow();
        let tid = GetWindowThreadProcessId(fg, None);
        let hkl = GetKeyboardLayout(tid);
        let mut state = [0u8; 256];
        for k in [0x10usize, 0x14] {
            state[k] = (GetKeyState(k as i32) as u16 & 0x81) as u8;
        }
        let mut buf = [0u16; 8];
        let n = ToUnicodeEx(vk, scan, &state, &mut buf, 4, Some(hkl));
        (n > 0).then(|| String::from_utf16_lossy(&buf[..n as usize])).filter(|s| s.chars().all(|c| !c.is_control()))
    }
}

/// True when the focused control is a password box (never show typing then).
fn password_focused() -> bool {
    // SAFETY: GUI-thread info query of the foreground thread.
    unsafe {
        let mut gi = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let fg = GetForegroundWindow();
        let tid = GetWindowThreadProcessId(fg, None);
        if GetGUIThreadInfo(tid, &mut gi).is_err() || gi.hwndFocus.is_invalid() {
            return false;
        }
        (GetWindowLongW(gi.hwndFocus, GWL_STYLE) as u32 & 0x20/*ES_PASSWORD*/) != 0 && {
            let mut cls = [0u16; 32];
            let n = GetClassNameW(gi.hwndFocus, &mut cls) as usize;
            String::from_utf16_lossy(&cls[..n]).eq_ignore_ascii_case("edit")
        }
    }
}

impl App {
    fn push(&mut self, w: Win, text: String, append_typing: bool) {
        if append_typing {
            if let Some(last) = self.bubbles.last_mut()
                && last.text.starts_with('✎')
                && last.at.elapsed() < Duration::from_millis(1500)
                && last.text.chars().count() < 40
            {
                last.text.push_str(&text);
                last.at = Instant::now();
                w.invalidate();
                return;
            }
            self.bubbles.push(Bubble { text: format!("✎ {text}"), at: Instant::now() });
        } else {
            self.bubbles.push(Bubble { text, at: Instant::now() });
        }
        if self.bubbles.len() > 4 {
            self.bubbles.remove(0);
        }
        w.set_timer(TIMER_FADE, 200);
        w.invalidate();
    }

    fn on_key(&mut self, w: Win, packed: usize) {
        let vk = (packed & 0xFFFF) as u32;
        let scan = ((packed >> 16) & 0x3FFF) as u32;
        let extended = packed & (1 << 30) != 0;
        let down = packed & (1 << 31) != 0;
        if !down || self.paused || is_modifier(vk) {
            return;
        }
        // SAFETY: async key-state queries.
        let held = |k: VIRTUAL_KEY| unsafe { GetAsyncKeyState(k.0 as i32) } < 0;
        let (ctrl, alt, shift, win) = (held(VK_CONTROL), held(VK_MENU), held(VK_SHIFT), held(VK_LWIN) || held(VK_RWIN));
        let combo = ctrl || alt || win;
        if !combo {
            let printable = !matches!(vk, 0x08 | 0x09 | 0x0D | 0x1B | 0x21..=0x28 | 0x2D | 0x2E | 0x70..=0x87);
            if printable {
                if self.settings.show_typing
                    && !password_focused()
                    && let Some(c) = typed_char(vk, scan)
                {
                    self.push(w, c, true);
                }
                return;
            }
        }
        let mut parts = Vec::new();
        if ctrl {
            parts.push("Ctrl".to_string());
        }
        if alt {
            parts.push("Alt".to_string());
        }
        if shift && (combo || !(0x30..=0x5A).contains(&vk)) {
            parts.push("Shift".to_string());
        }
        if win {
            parts.push("Win".to_string());
        }
        parts.push(key_name(vk, scan, extended));
        self.push(w, parts.join(" + "), false);
    }

    fn place(&self, w: Win) {
        let (cx, cy) = window::cursor_pos();
        let area = window::work_area_at(cx, cy);
        let width = (area.w * 6 / 10).max(w.s(400));
        let h = w.s(84);
        let y = if self.settings.top { area.y + w.s(24) } else { area.bottom() - h - w.s(24) };
        w.set_bounds(Rect::new(area.x + (area.w - width) / 2, y, width, h));
    }

    fn paint(&self, w: Win, dc: HDC) {
        let r = w.client_rect();
        // SAFETY: GDI drawing on the paint DC; created objects are deleted here.
        unsafe {
            let key = CreateSolidBrush(KEY_COLOR);
            FillRect(dc, &RECT { left: 0, top: 0, right: r.w, bottom: r.h }, key);
            let _ = DeleteObject(HGDIOBJ(key.0));
            let face = lbf_win::wide("Segoe UI Semibold");
            let font = CreateFontW(
                -w.s(26),
                0,
                0,
                0,
                600,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_TT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                windows::core::PCWSTR(face.as_ptr()),
            );
            let oldf = SelectObject(dc, HGDIOBJ(font.0));
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x00FF_FFFF));
            let bg = CreateSolidBrush(COLORREF(0x0028_2828));
            let pen = CreatePen(PS_SOLID, 1, COLORREF(0x0050_5050));
            let ob = SelectObject(dc, HGDIOBJ(bg.0));
            let op = SelectObject(dc, HGDIOBJ(pen.0));
            // Measure bubbles, then lay them out centred.
            let texts: Vec<Vec<u16>> = self.bubbles.iter().map(|b| b.text.encode_utf16().collect()).collect();
            let pad = w.s(18);
            let widths: Vec<i32> = texts
                .iter()
                .map(|t| {
                    let mut sz = windows::Win32::Foundation::SIZE::default();
                    let _ = GetTextExtentPoint32W(dc, t, &mut sz);
                    sz.cx + pad * 2
                })
                .collect();
            let gap = w.s(10);
            // Drop the oldest bubbles that do not fit.
            let mut first = 0;
            while first + 1 < widths.len() && widths[first..].iter().sum::<i32>() + gap * (widths.len() - first) as i32 > r.w - w.s(20) {
                first += 1;
            }
            let (texts, widths) = (&texts[first..], &widths[first..]);
            let total: i32 = widths.iter().sum::<i32>() + gap * (widths.len() as i32 - 1).max(0);
            let mut x = (r.w - total) / 2;
            let (top, bottom) = (w.s(10), r.h - w.s(10));
            for (t, bw) in texts.iter().zip(widths) {
                let _ = RoundRect(dc, x, top, x + bw, bottom, w.s(16), w.s(16));
                let mut rc = RECT { left: x, top, right: x + bw, bottom };
                let mut tt = t.clone();
                DrawTextW(dc, &mut tt, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                x += bw + gap;
            }
            SelectObject(dc, ob);
            SelectObject(dc, op);
            SelectObject(dc, oldf);
            let _ = DeleteObject(HGDIOBJ(bg.0));
            let _ = DeleteObject(HGDIOBJ(pen.0));
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
    }

    fn menu(&mut self, w: Win) {
        let check = |b: bool, s: String| if b { format!("✓ {s}") } else { s };
        let items = [
            Some((MENU_PAUSE, tr(if self.paused { "menu-resume" } else { "menu-pause" }))),
            Some((MENU_TYPING, check(self.settings.show_typing, tr("menu-typing")))),
            Some((MENU_MOUSE, check(self.settings.show_mouse, tr("menu-mouse")))),
            Some((MENU_TOP, tr(if self.settings.top { "menu-bottom" } else { "menu-top" }))),
            None,
            Some((MENU_EXIT, tr("menu-exit"))),
        ];
        let refs: Vec<tray::MenuItem> = items.iter().map(|i| i.as_ref().map(|(id, s)| (*id, s.as_str()))).collect();
        match tray::popup_menu(w.hwnd, &refs) {
            Some(MENU_PAUSE) => self.paused = !self.paused,
            Some(MENU_TYPING) => self.settings.show_typing = !self.settings.show_typing,
            Some(MENU_MOUSE) => self.settings.show_mouse = !self.settings.show_mouse,
            Some(MENU_TOP) => {
                self.settings.top = !self.settings.top;
                self.place(w);
            }
            Some(MENU_EXIT) => w.close(),
            _ => {}
        }
        let _ = cfg::save(&self.paths.settings_file(), &self.settings);
    }
}

impl Handler for App {
    fn on_create(&mut self, w: Win) {
        // Click-through, never activated, colour-keyed background, slightly translucent bubbles.
        // SAFETY: style changes and layered attributes on our own window.
        unsafe {
            let style = GetWindowLongW(w.hwnd, GWL_STYLE) as u32 & !(WS_THICKFRAME.0);
            SetWindowLongW(w.hwnd, GWL_STYLE, style as i32);
            let ex =
                GetWindowLongW(w.hwnd, GWL_EXSTYLE) as u32 | WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0;
            SetWindowLongW(w.hwnd, GWL_EXSTYLE, ex as i32);
            let _ = SetLayeredWindowAttributes(w.hwnd, KEY_COLOR, 235, LWA_COLORKEY | LWA_ALPHA);
        }
        OVERLAY.store(w.hwnd.0 as isize, Ordering::Relaxed);
        // SAFETY: global low-level hooks owned by this process; removed in on_destroy.
        unsafe {
            let hinst = GetModuleHandleW(None).ok().map(|h| h.into());
            if let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hinst, 0) {
                self.hooks.push(h);
            }
            if let Ok(h) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hinst, 0) {
                self.hooks.push(h);
            }
        }
        self.tray = Some(TrayIcon::add(w.hwnd, 1, MSG_TRAY, window::app_icon(true, w.dpi()), &tr("tray-tip")));
        self.place(w);
        // SAFETY: show without activating.
        unsafe {
            let _ = ShowWindow(w.hwnd, SW_SHOWNOACTIVATE);
        }
        self.push(w, tr("started"), false);
    }

    fn on_message(&mut self, w: Win, msg: u32, _wparam: WPARAM, _lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                // SAFETY: standard paint cycle.
                unsafe {
                    let dc = BeginPaint(w.hwnd, &mut ps);
                    self.paint(w, dc);
                    let _ = EndPaint(w.hwnd, &ps);
                }
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
            _ => None,
        }
    }

    fn on_app(&mut self, w: Win, msg: u32, wparam: WPARAM, lparam: LPARAM) {
        match msg {
            MSG_KEY => self.on_key(w, wparam.0),
            MSG_MOUSE if self.settings.show_mouse && !self.paused => {
                let key = match wparam.0 as u32 {
                    WM_LBUTTONDOWN => "mouse-left",
                    WM_RBUTTONDOWN => "mouse-right",
                    WM_MBUTTONDOWN => "mouse-middle",
                    _ => "mouse-wheel",
                };
                self.push(w, tr(key), false);
            }
            MSG_TRAY => {
                if matches!((lparam.0 & 0xFFFF) as u32, 0x007B | 0x0205 | 0x0400 | 0x0202) {
                    self.menu(w);
                }
            }
            m if m == self.taskbar_created => self.tray = Some(TrayIcon::add(w.hwnd, 1, MSG_TRAY, window::app_icon(true, w.dpi()), &tr("tray-tip"))),
            _ => {}
        }
    }

    fn on_timer(&mut self, w: Win, _id: usize) {
        let before = self.bubbles.len();
        self.bubbles.retain(|b| b.at.elapsed() < SHOW_FOR);
        if self.bubbles.is_empty() {
            w.kill_timer(TIMER_FADE);
        }
        if self.bubbles.len() != before {
            w.invalidate();
        }
    }

    fn on_destroy(&mut self, _w: Win) {
        OVERLAY.store(0, Ordering::Relaxed);
        for h in self.hooks.drain(..) {
            // SAFETY: unhooking our own hooks.
            unsafe {
                let _ = UnhookWindowsHookEx(h);
            }
        }
        self.tray = None;
    }
}
