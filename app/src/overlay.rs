// SPDX-License-Identifier: MIT
//! Click-through, top-most overlay that shows recent key combinations as bubbles.

use crate::WINDOW_CLASS;
use crate::field::{Field, Watcher};
use crate::press::{self, Press, Shown};
use lbf_core::{AppPaths, settings as cfg};
use lbf_i18n::tr;
use lbf_ui::layout::Rect;
use lbf_ui::tray::{self, TrayIcon};
use lbf_ui::window::{self, WindowSpec};
use lbf_ui::{Handler, Win};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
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
const MSG_FIELD: u32 = lbf_ui::WM_TOOL + 4;
const TIMER_FADE: usize = 1;
const TIMER_FIELD: usize = 2;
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

/// Waits to be shown, in the order of typing.
struct Waiting {
    /// The question whether this is typed into a password field; None for keys, which are shown anyway.
    question: Option<u64>,
    shown: Shown,
    /// See `App::moves`.
    moves: u32,
    fg: HWND,
}

struct App {
    paths: AppPaths,
    settings: Settings,
    bubbles: Vec<Bubble>,
    waiting: VecDeque<Waiting>,
    watcher: Option<Watcher>,
    questions: u64,
    /// Counts everything that may put the keyboard into another field. A text is only shown when nothing of that kind
    /// happened before it was known whether its field is a password field.
    moves: u32,
    paused: bool,
    /// `LBF_KEYS_DRY=1`: no hooks; shows only what is posted to the window (tests).
    dry: bool,
    tray: Option<TrayIcon>,
    keyboard: Option<HHOOK>,
    mouse: Option<HHOOK>,
    taskbar_created: u32,
}

pub fn run(paths: AppPaths) {
    let settings: Settings = cfg::load(&paths.settings_file());
    let app = App {
        paths,
        settings,
        bubbles: vec![],
        waiting: VecDeque::new(),
        watcher: None,
        questions: 0,
        moves: 0,
        paused: false,
        dry: std::env::var("LBF_KEYS_DRY").is_ok_and(|v| v == "1"),
        tray: None,
        keyboard: None,
        mouse: None,
        taskbar_created: tray::taskbar_created_message(),
    };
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

fn foreground() -> HWND {
    // SAFETY: plain query.
    unsafe { GetForegroundWindow() }
}

/// Where the bubbles go in a work area.
fn place(area: Rect, dpi: u32, top: bool) -> Rect {
    let s = |v| lbf_ui::layout::scale(v, dpi);
    let (w, h) = ((area.w * 6 / 10).max(s(400)).min(area.w), s(84));
    let y = if top { area.y + s(24) } else { area.bottom() - h - s(24) };
    Rect::new(area.x + (area.w - w) / 2, y, w, h)
}

// ---- hooks (keep callbacks minimal: post and return) ---------------------------

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: hook contract; KBDLLHOOKSTRUCT is valid for HC_ACTION.
    unsafe {
        if code == HC_ACTION as i32 {
            let k = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let h = OVERLAY.load(Ordering::Relaxed);
            if h != 0 && matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
                // The modifiers of this moment: they may be released by the time the message is handled.
                let held = |k: VIRTUAL_KEY| GetAsyncKeyState(k.0 as i32) < 0;
                let press = Press {
                    vk: k.vkCode,
                    scan: k.scanCode,
                    extended: k.flags.contains(LLKHF_EXTENDED),
                    ctrl: held(VK_CONTROL),
                    alt: held(VK_MENU),
                    right_alt: held(VK_RMENU),
                    shift: held(VK_SHIFT),
                    win: held(VK_LWIN) || held(VK_RWIN),
                    caps: GetKeyState(VK_CAPITAL.0 as i32) & 1 != 0,
                };
                let (key, flags) = press.pack();
                let _ = PostMessageW(Some(HWND(h as *mut _)), MSG_KEY, WPARAM(key), LPARAM(flags));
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

/// Whether most letters are of a right-to-left script. (A Persian sentence may start with “LBF Keys”.)
fn mostly_rtl(s: &str) -> bool {
    let rtl = |c: &char| matches!(*c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF);
    let letters = s.chars().filter(|c| c.is_alphabetic());
    letters.clone().filter(rtl).count() * 2 > letters.count()
}

/// Whether typed text may be shown: only when its field is known not to be a password field, and the keyboard was still in
/// that field (`same_field`) when this was found out.
fn may_show(field: Field, same_field: bool) -> bool {
    field == Field::Other && same_field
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

    fn on_key(&mut self, w: Win, p: Press) {
        if self.paused {
            return;
        }
        let fg = foreground();
        // SAFETY: plain query.
        let layout = unsafe { GetKeyboardLayout(GetWindowThreadProcessId(fg, None)) };
        let Some(shown) = press::show(&p, layout) else { return };
        let question = match &shown {
            Shown::Typed(_) if !self.settings.show_typing => return,
            Shown::Typed(_) => {
                self.questions += 1;
                Some(self.questions)
            }
            Shown::Key(_) => {
                // Tab, Enter, a shortcut… Backspace and the arrows stay in the field, but it does no harm.
                self.moves = self.moves.wrapping_add(1);
                None
            }
        };
        self.waiting.push_back(Waiting { question, shown, moves: self.moves, fg });
        match question {
            Some(n) if self.dry => self.answered(w, n, Field::Other),
            Some(n) => {
                self.watcher.get_or_insert_with(|| Watcher::start(w.handle(), MSG_FIELD)).ask(n);
                w.set_timer(TIMER_FIELD, 1500);
            }
            None => self.show_ready(w),
        }
    }

    /// The answer for a typed character.
    fn answered(&mut self, w: Win, n: u64, field: Field) {
        if let Some(i) = self.waiting.iter().position(|x| x.question == Some(n)) {
            let x = &mut self.waiting[i];
            if may_show(field, x.moves == self.moves && x.fg == foreground()) {
                x.question = None;
            } else {
                self.waiting.remove(i);
            }
        }
        self.show_ready(w);
    }

    /// Shows what does not have to wait any more.
    fn show_ready(&mut self, w: Win) {
        if self.waiting.front().is_some_and(|x| x.question.is_none()) {
            self.place(w, false);
        }
        while let Some(x) = self.waiting.pop_front_if(|x| x.question.is_none()) {
            match x.shown {
                Shown::Key(t) => self.push(w, t, false),
                Shown::Typed(t) => self.push(w, t, true),
            }
        }
        if self.waiting.is_empty() {
            w.kill_timer(TIMER_FIELD);
        }
    }

    /// Hooks exist only while they are needed: not while paused, and the one for the mouse only for mouse buttons and for
    /// typed text (a click may lead into a password field).
    fn sync_hooks(&mut self) {
        let on = !self.paused && !self.dry;
        let (key, mouse) = (on, on && (self.settings.show_mouse || self.settings.show_typing));
        // SAFETY: global low-level hooks owned by this process; removed here or in on_destroy.
        unsafe {
            let hinst = GetModuleHandleW(None).ok().map(|h| h.into());
            if key && self.keyboard.is_none() {
                self.keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hinst, 0).ok();
            }
            if mouse && self.mouse.is_none() {
                self.mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hinst, 0).ok();
            }
            for h in [if key { None } else { self.keyboard.take() }, if mouse { None } else { self.mouse.take() }].into_iter().flatten() {
                let _ = UnhookWindowsHookEx(h);
            }
        }
    }

    /// Moves the overlay to the screen where things happen: that of the active window, or of the mouse after a click.
    fn place(&self, w: Win, at_mouse: bool) {
        let (mut x, mut y) = window::cursor_pos();
        let fg = foreground();
        let mut r = RECT::default();
        // SAFETY: plain window queries.
        if !at_mouse && unsafe { !IsIconic(fg).as_bool() && GetWindowRect(fg, &mut r).is_ok() } {
            (x, y) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        }
        let area = window::work_area_at(x, y);
        // Twice: another screen may have another scale.
        for _ in 0..2 {
            let r = place(area, w.dpi(), self.settings.top);
            let mut now = RECT::default();
            // SAFETY: our own window.
            let _ = unsafe { GetWindowRect(w.hwnd, &mut now) };
            if (now.left, now.top, now.right, now.bottom) != (r.x, r.y, r.right(), r.bottom()) {
                w.set_bounds(r);
            }
        }
    }

    fn say_started(&mut self, w: Win) {
        self.place(w, false);
        self.push(w, tr(if self.settings.show_typing { "started-typing" } else { "started" }), false);
    }

    fn tip(&self) -> String {
        tr(if self.paused { "tray-tip-paused" } else { "tray-tip" })
    }

    fn paint(&self, w: Win, dc: HDC) {
        let r = w.client_rect();
        // SAFETY: GDI drawing on the paint DC; created objects are deleted here.
        unsafe {
            let key = CreateSolidBrush(KEY_COLOR);
            FillRect(dc, &RECT { left: 0, top: 0, right: r.w, bottom: r.h }, key);
            let _ = DeleteObject(HGDIOBJ(key.0));
            let face = lbf_win::wide("Segoe UI Semibold");
            // Measure bubbles, then lay them out centred.
            let texts: Vec<Vec<u16>> = self.bubbles.iter().map(|b| b.text.encode_utf16().collect()).collect();
            let pad = w.s(18);
            let measure = |texts: &[Vec<u16>]| -> Vec<i32> {
                texts
                    .iter()
                    .map(|t| {
                        let mut sz = windows::Win32::Foundation::SIZE::default();
                        let _ = GetTextExtentPoint32W(dc, t, &mut sz);
                        sz.cx + pad * 2
                    })
                    .collect()
            };
            let font = |size: i32| {
                CreateFontW(
                    -size,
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
                )
            };
            let mut normal = font(w.s(26));
            let oldf = SelectObject(dc, HGDIOBJ(normal.0));
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x00FF_FFFF));
            let bg = CreateSolidBrush(COLORREF(0x0028_2828));
            let pen = CreatePen(PS_SOLID, 1, COLORREF(0x0050_5050));
            let ob = SelectObject(dc, HGDIOBJ(bg.0));
            let op = SelectObject(dc, HGDIOBJ(pen.0));
            let mut widths = measure(&texts);
            // One that is wider than the window gets smaller letters.
            let room = r.w - w.s(20) - pad * 2;
            let widest = widths.iter().max().copied().unwrap_or(0) - pad * 2;
            if widest > room && widest > 0 {
                let small = font((w.s(26) * room / widest).max(w.s(12)));
                SelectObject(dc, HGDIOBJ(small.0));
                let _ = DeleteObject(HGDIOBJ(normal.0));
                normal = small;
                widths = measure(&texts);
            }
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
                let rtl = if mostly_rtl(&String::from_utf16_lossy(t)) { DT_RTLREADING } else { DRAW_TEXT_FORMAT(0) };
                DrawTextW(dc, &mut tt, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | rtl);
                x += bw + gap;
            }
            SelectObject(dc, ob);
            SelectObject(dc, op);
            SelectObject(dc, oldf);
            let _ = DeleteObject(HGDIOBJ(bg.0));
            let _ = DeleteObject(HGDIOBJ(pen.0));
            let _ = DeleteObject(HGDIOBJ(normal.0));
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
            Some(MENU_PAUSE) => {
                self.paused = !self.paused;
                self.sync_hooks();
                self.waiting.clear();
                if let Some(t) = &self.tray {
                    t.update(None, Some(&self.tip()));
                }
            }
            Some(MENU_TYPING) => {
                self.settings.show_typing = !self.settings.show_typing;
                self.changed();
            }
            Some(MENU_MOUSE) => {
                self.settings.show_mouse = !self.settings.show_mouse;
                self.changed();
            }
            Some(MENU_TOP) => {
                self.settings.top = !self.settings.top;
                self.place(w, false);
                self.changed();
            }
            Some(MENU_EXIT) => w.close(),
            _ => {}
        }
    }

    fn changed(&mut self) {
        self.sync_hooks();
        if cfg::save(&self.paths.settings_file(), &self.settings).is_err()
            && let Some(t) = &self.tray
        {
            t.notify(&tr("app-title"), &tr("not-saved"));
        }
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
            // “Ctrl + ←” reads from left to right in every language.
            w.keep_ltr();
            let _ = SetLayeredWindowAttributes(w.hwnd, KEY_COLOR, 235, LWA_COLORKEY | LWA_ALPHA);
        }
        OVERLAY.store(w.hwnd.0 as isize, Ordering::Relaxed);
        self.sync_hooks();
        self.tray = Some(TrayIcon::add(w.hwnd, 1, MSG_TRAY, window::app_icon(true, w.dpi()), &self.tip()));
        self.place(w, false);
        // SAFETY: show without activating.
        unsafe {
            let _ = ShowWindow(w.hwnd, SW_SHOWNOACTIVATE);
        }
        self.say_started(w);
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
            MSG_KEY => self.on_key(w, Press::unpack(wparam.0, lparam.0)),
            MSG_FIELD => {
                // SAFETY: posted by the `Watcher` with this type.
                let (n, field) = unsafe { lbf_ui::post::take::<(u64, Field)>(lparam) };
                self.answered(w, n, field);
            }
            MSG_MOUSE if !self.paused => {
                if wparam.0 as u32 != WM_MOUSEWHEEL {
                    self.moves = self.moves.wrapping_add(1);
                }
                if !self.settings.show_mouse {
                    return;
                }
                let key = match wparam.0 as u32 {
                    WM_LBUTTONDOWN => "mouse-left",
                    WM_RBUTTONDOWN => "mouse-right",
                    WM_MBUTTONDOWN => "mouse-middle",
                    _ => "mouse-wheel",
                };
                self.place(w, true);
                self.push(w, tr(key), false);
            }
            MSG_TRAY => {
                // Each click arrives as WM_xBUTTONUP too; the second one would open the menu again after it was closed.
                if matches!((lparam.0 & 0xFFFF) as u32, 0x007B | 0x0400 | 0x0401) {
                    self.menu(w);
                }
            }
            // Explorer started anew. (A new `TrayIcon` in place of the old one would be removed by it.)
            m if m == self.taskbar_created => {
                if let Some(t) = &self.tray {
                    t.readd(window::app_icon(true, w.dpi()), &self.tip());
                }
            }
            _ => {}
        }
    }

    /// Started a second time: show that it is running, and where to end it.
    fn on_forwarded_args(&mut self, w: Win, _args: Vec<String>) {
        self.say_started(w);
    }

    fn on_timer(&mut self, w: Win, id: usize) {
        if id == TIMER_FIELD {
            // No answer: not shown.
            self.waiting.retain(|x| x.question.is_none());
            self.show_ready(w);
            return;
        }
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
        self.paused = true;
        self.sync_hooks();
        self.tray = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_is_shown_only_when_it_is_known_to_be_harmless() {
        assert!(may_show(Field::Other, true));
        // Asked after Tab was pressed: the answer is about the next field.
        assert!(!may_show(Field::Other, false));
        for f in [Field::Password, Field::Unknown] {
            assert!(!may_show(f, true) && !may_show(f, false));
        }
    }

    #[test]
    fn reading_direction() {
        assert!(mostly_rtl("LBF Keys کلیدهای شما را نمایش می‌دهد") && mostly_rtl("✎ سلام"));
        assert!(!mostly_rtl("Ctrl + ←") && !mostly_rtl("✎ hello س") && !mostly_rtl("←"));
    }

    #[test]
    fn bubbles_stay_on_their_screen() {
        // The second screen, left of the first one.
        let area = Rect::new(-1280, 100, 1280, 680);
        assert_eq!(place(area, 96, false), Rect::new(-1024, 672, 768, 84));
        assert_eq!(place(area, 96, true), Rect::new(-1024, 124, 768, 84));
        let r = place(Rect::new(0, 0, 800, 560), 240, false);
        assert!(r.x >= 0 && r.right() <= 800 && r.bottom() <= 560);
    }
}
