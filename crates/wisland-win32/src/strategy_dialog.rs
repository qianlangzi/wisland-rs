mod layout;
use layout::FormLayout;
mod paint;
use std::sync::Once;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::dialog::{
    DialogPalette, DialogResources, ModalWindow, draw_centered_text, fill_round_rect, owner_scale,
    pt_in_rect, register_class,
};
use crate::popup_theme_dark;
use wisland_core::investment::Cycle;

const STRATEGY_CLASS: PCWSTR = w!("WislandStrategyDialog");
const EDIT_CODE: i32 = 200;
const EDIT_AMOUNT: i32 = 201;
const EDIT_START: i32 = 202;
const EDIT_EXTRA: i32 = 203;
const EDIT_LIMIT: i32 = 204;

fn kind_label(cycle: Cycle) -> &'static str {
    if cycle == Cycle::Confirmed {
        "导入持仓"
    } else {
        cycle.label()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StrategyEntry {
    pub code: String,
    pub kind: usize,
    pub amount: String,
    pub start: String,
    pub extra: String,
    /// Optional end date for recurring orders, or exact units sold.
    pub limit: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hover {
    None,
    Close,
    Kind(usize),
    Chip(usize),
    Add,
    Delete(usize),
    Row(usize),
    Cancel,
    Save,
}

struct FormState<'a> {
    today: String,
    entries: Vec<StrategyEntry>,
    chips: Vec<(String, String)>,
    validate: &'a dyn Fn(&[StrategyEntry]) -> Result<(), String>,
    selected_kind: Cycle,
    editing: Option<usize>,
    scroll: usize,
    error_msg: String,
    dark: bool,
    glass: bool,
    resources: DialogResources,
    hover: Hover,
    done: bool,
    accepted: bool,
    layout: FormLayout,
}

impl FormState<'_> {
    fn read_edit(&self, hwnd: HWND, id: i32) -> String {
        let mut buf = vec![0u16; 256];
        let len = unsafe { GetDlgItemTextW(hwnd, id, &mut buf) };
        String::from_utf16_lossy(&buf[..len as usize])
            .trim()
            .to_owned()
    }

    fn set_edit(&self, hwnd: HWND, id: i32, text: &str) {
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        unsafe {
            let _ = SetDlgItemTextW(hwnd, id, PCWSTR(wide.as_ptr()));
        }
    }

    fn show_limit(&self, hwnd: HWND) {
        if let Ok(edit) = unsafe { GetDlgItem(hwnd, EDIT_LIMIT) } {
            unsafe {
                let _ = ShowWindow(
                    edit,
                    if self.selected_kind == Cycle::Sell || self.selected_kind.recurring() {
                        SW_SHOW
                    } else {
                        SW_HIDE
                    },
                );
            }
        }
    }

    fn clear_draft(&mut self, hwnd: HWND) {
        self.editing = None;
        self.error_msg.clear();
        self.set_edit(hwnd, EDIT_AMOUNT, "");
        self.set_edit(hwnd, EDIT_EXTRA, "");
        self.set_edit(hwnd, EDIT_LIMIT, "");
    }

    fn try_add_current(&mut self, hwnd: HWND) {
        let entry = StrategyEntry {
            code: self.read_edit(hwnd, EDIT_CODE),
            kind: self.selected_kind as usize,
            amount: self.read_edit(hwnd, EDIT_AMOUNT),
            start: self.read_edit(hwnd, EDIT_START),
            extra: self.read_edit(hwnd, EDIT_EXTRA),
            limit: self.read_edit(hwnd, EDIT_LIMIT),
        };
        let mut next = self.entries.clone();
        if let Some(i) = self.editing {
            next[i] = entry;
        } else {
            next.push(entry);
        }
        match (self.validate)(&next) {
            Ok(()) => {
                self.entries = next;
                if self.editing.is_none() {
                    self.scroll = self
                        .entries
                        .len()
                        .saturating_sub(self.layout.visible_rows());
                }
                self.clear_draft(hwnd);
            }
            Err(err) => {
                self.error_msg = err;
            }
        }
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

fn ensure_strategy_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| register_class(STRATEGY_CLASS, Some(strategy_wnd_proc)));
}

pub fn prompt_strategy_form(
    owner: isize,
    today: &str,
    initial: &[StrategyEntry],
    suggestions: &[(String, String)],
    validate: impl Fn(&[StrategyEntry]) -> Result<(), String>,
) -> Option<Vec<StrategyEntry>> {
    if initial.iter().any(|entry| entry.kind >= Cycle::ALL.len()) {
        return None;
    }
    ensure_strategy_class();
    let owner_hwnd = HWND(owner as *mut _);
    let scale = owner_scale(owner_hwnd);

    let chips: Vec<(String, String)> = suggestions.iter().take(5).cloned().collect();
    let layout = FormLayout::new(scale, &chips);
    let dark = popup_theme_dark();
    let pal = DialogPalette::for_theme(dark);

    let mut state = Box::new(FormState {
        today: today.to_owned(),
        entries: initial.to_vec(),
        chips,
        validate: &validate,
        selected_kind: Cycle::Confirmed,
        editing: None,
        scroll: 0,
        error_msg: String::new(),
        dark,
        glass: false,
        resources: DialogResources::new(scale, &pal),
        hover: Hover::None,
        done: false,
        accepted: false,
        layout,
    });

    // The boxed state precedes the guard and stays at a stable address through DestroyWindow.
    let window = unsafe {
        ModalWindow::create(
            owner_hwnd,
            STRATEGY_CLASS,
            w!("配置投资策略"),
            state.layout.size,
            std::ptr::from_mut(&mut *state).cast(),
            None,
        )?
    };
    let hwnd = window.hwnd;
    unsafe {
        state.show_limit(hwnd);
        state.glass = crate::material::acrylic(hwnd, dark, state.layout.header_h);
        window.show();
        if let Ok(code_edit) = GetDlgItem(hwnd, EDIT_CODE) {
            let _ = SetFocus(code_edit);
        }
    }

    unsafe {
        while !state.done {
            let Some(msg) = window.next(true) else { break };
            if msg.message == WM_KEYDOWN {
                let vk = msg.wParam.0 as u16;
                if vk == VK_RETURN.0 {
                    state.try_add_current(hwnd);
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    drop(window);

    if state.accepted {
        Some(std::mem::take(&mut state.entries))
    } else {
        None
    }
}

unsafe extern "system" fn strategy_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FormState<'_>;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        // Edit notifications can arrive synchronously during SetDlgItemTextW.
        // Handle them without borrowing the form a second time.
        if msg == WM_COMMAND {
            if matches!(wp.0 as i32 & 0xffff, EDIT_CODE..=EDIT_LIMIT)
                && matches!((wp.0 >> 16) as u32, EN_SETFOCUS | EN_KILLFOCUS)
            {
                let _ = InvalidateRect(hwnd, None, false);
            }
            return LRESULT(0);
        }
        let state = &mut *ptr;
        let pal = DialogPalette::for_theme(state.dark);
        let s = |v| state.layout.s(v);

        match msg {
            WM_CREATE => {
                let hinst = GetModuleHandleW(None).unwrap_or_default();
                let style =
                    WINDOW_STYLE((WS_CHILD | WS_VISIBLE | WS_TABSTOP).0 | ES_AUTOHSCROLL as u32);
                let defaults = ["", "", state.today.as_str(), "", ""];
                let inset_x = s(10.0);
                let inset_y = s(7.0);
                for (i, frame) in state.layout.field_rects.iter().enumerate() {
                    let wide: Vec<u16> = defaults[i].encode_utf16().chain([0]).collect();
                    let Ok(edit) = CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        w!("EDIT"),
                        PCWSTR(wide.as_ptr()),
                        style,
                        frame.left + inset_x,
                        frame.top + inset_y,
                        (frame.right - frame.left - inset_x * 2).max(20),
                        (frame.bottom - frame.top - inset_y * 2).max(16),
                        hwnd,
                        HMENU((EDIT_CODE + i as i32) as *mut _),
                        hinst,
                        None,
                    ) else {
                        return LRESULT(-1);
                    };
                    SendMessageW(
                        edit,
                        WM_SETFONT,
                        WPARAM(state.resources.body_font.0 as usize),
                        LPARAM(1),
                    );
                }
                LRESULT(0)
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
                let hdc = HDC(wp.0 as *mut _);
                SetTextColor(hdc, pal.text);
                SetBkColor(hdc, pal.surface);
                LRESULT(state.resources.edit_bg_brush.0 as isize)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                paint::paint(hwnd, state);
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) as i16) as i32;
                let max_scroll = state
                    .entries
                    .len()
                    .saturating_sub(state.layout.visible_rows());
                if delta < 0 && state.scroll < max_scroll {
                    state.scroll += 1;
                    let _ = InvalidateRect(hwnd, None, false);
                } else if delta > 0 && state.scroll > 0 {
                    state.scroll -= 1;
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let x = (lp.0 & 0xFFFF) as i16 as i32;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                let next = state.layout.hit(x, y, state.scroll, state.entries.len());
                if next != state.hover {
                    if next != Hover::None {
                        let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            ..Default::default()
                        });
                    }
                    state.hover = next;
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                state.hover = Hover::None;
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = (lp.0 & 0xFFFF) as i16 as i32;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                match state.layout.hit(x, y, state.scroll, state.entries.len()) {
                    Hover::Close | Hover::Cancel => {
                        state.done = true;
                        state.accepted = false;
                    }
                    Hover::Save => {
                        if state.editing.is_some() || !state.read_edit(hwnd, EDIT_AMOUNT).is_empty()
                        {
                            state.try_add_current(hwnd);
                            if !state.error_msg.is_empty() {
                                return LRESULT(0);
                            }
                        }
                        state.accepted = true;
                        state.done = true;
                    }
                    Hover::Add => {
                        state.try_add_current(hwnd);
                    }
                    Hover::Kind(i) => {
                        let next = Cycle::ALL[i];
                        if state.selected_kind != next {
                            if next == Cycle::Confirmed || state.selected_kind == Cycle::Confirmed {
                                state.set_edit(hwnd, EDIT_EXTRA, "");
                            }
                            if !next.recurring() || !state.selected_kind.recurring() {
                                state.set_edit(hwnd, EDIT_LIMIT, "");
                            }
                            state.selected_kind = next;
                            state.show_limit(hwnd);
                            state.error_msg.clear();
                        }
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    Hover::Chip(i) => {
                        let code = state.chips[i].0.clone();
                        state.set_edit(hwnd, EDIT_CODE, &code);
                        if let Ok(amt) = GetDlgItem(hwnd, EDIT_AMOUNT) {
                            let _ = SetFocus(amt);
                        }
                    }
                    Hover::Delete(idx) => {
                        state.entries.remove(idx);
                        if state.editing == Some(idx) {
                            state.clear_draft(hwnd);
                        } else if let Some(i) = state.editing
                            && i > idx
                        {
                            state.editing = Some(i - 1);
                        }
                        let max_scroll = state
                            .entries
                            .len()
                            .saturating_sub(state.layout.visible_rows());
                        state.scroll = state.scroll.min(max_scroll);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    Hover::Row(idx) => {
                        let item = state.entries[idx].clone();
                        state.editing = Some(idx);
                        state.error_msg.clear();
                        state.selected_kind = Cycle::ALL[item.kind];
                        state.show_limit(hwnd);
                        state.set_edit(hwnd, EDIT_LIMIT, &item.limit);
                        state.set_edit(hwnd, EDIT_CODE, &item.code);
                        state.set_edit(hwnd, EDIT_AMOUNT, &item.amount);
                        state.set_edit(hwnd, EDIT_START, &item.start);
                        state.set_edit(hwnd, EDIT_EXTRA, &item.extra);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    Hover::None if y < state.layout.header_h => {
                        let _ = ReleaseCapture();
                        SendMessageW(
                            hwnd,
                            WM_NCLBUTTONDOWN,
                            WPARAM(HTCAPTION as usize),
                            LPARAM(0),
                        );
                    }
                    Hover::None => {}
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                state.done = true;
                state.accepted = false;
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn editing_a_native_row_replaces_it_and_keeps_the_end_date() {
        let _guard = crate::NATIVE_WINDOW_TEST
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let thread = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let helper = std::thread::spawn(move || unsafe {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(hwnd) = FindWindowW(STRATEGY_CLASS, w!("配置投资策略"))
                    && GetWindowThreadProcessId(hwnd, None) == thread
                    && IsWindowVisible(hwnd).as_bool()
                {
                    // An ownerless form uses 96 DPI. Select the first row, edit and save.
                    SendMessageW(hwnd, WM_LBUTTONDOWN, WPARAM(0), LPARAM((320 << 16) | 120));
                    let _ = SetDlgItemTextW(hwnd, EDIT_AMOUNT, w!("125.50"));
                    let _ =
                        PostMessageW(hwnd, WM_LBUTTONDOWN, WPARAM(0), LPARAM((500 << 16) | 500));
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0));
        });
        let mut entry = StrategyEntry {
            code: "000001".into(),
            kind: 3,
            amount: "100".into(),
            start: "2026-01-01".into(),
            extra: "0.15".into(),
            limit: "2026-12-31".into(),
        };
        let result =
            prompt_strategy_form(0, "2026-01-01", std::slice::from_ref(&entry), &[], |_| {
                Ok(())
            });
        helper.join().unwrap();
        entry.amount = "125.50".into();
        assert_eq!(result, Some(vec![entry]));
    }
}
