mod paint;
use std::sync::Once;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, IsWindowEnabled, ReleaseCapture, SetFocus, TME_LEAVE,
    TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::popup_theme_dark;
use crate::text_dialog::{
    DialogPalette, compute_center_pos, create_ui_font, draw_centered_text, fill_round_rect,
    pt_in_rect,
};

const STRATEGY_CLASS: PCWSTR = w!("WislandStrategyDialog");
const EDIT_CODE: i32 = 200;
const EDIT_AMOUNT: i32 = 201;
const EDIT_START: i32 = 202;
const EDIT_EXTRA: i32 = 203;
const EDIT_LIMIT: i32 = 204;
const EM_SETSEL: u32 = 0x00B1;

pub const STRATEGY_KINDS: [&str; 6] = [
    "导入持仓",
    "单次买入",
    "单次卖出",
    "每周定投",
    "每月定投",
    "每日定投",
];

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
    selected_kind: usize,
    editing: Option<usize>,
    scroll: usize,
    error_msg: String,
    dark: bool,
    glass: bool,
    scale: f32,
    title_font: HFONT,
    body_font: HFONT,
    small_font: HFONT,
    btn_font: HFONT,
    edit_bg_brush: HBRUSH,
    hover: Hover,
    done: bool,
    accepted: bool,
    // Layout rects
    header_h: i32,
    close_rect: RECT,
    kind_rects: [RECT; 6],
    chip_rects: Vec<RECT>,
    field_rects: [RECT; 5],
    add_rect: RECT,
    list_card: RECT,
    cancel_rect: RECT,
    save_rect: RECT,
}

impl Drop for FormState<'_> {
    fn drop(&mut self) {
        unsafe {
            for f in [
                self.title_font,
                self.body_font,
                self.small_font,
                self.btn_font,
            ] {
                if !f.is_invalid() {
                    let _ = DeleteObject(f);
                }
            }
            if !self.edit_bg_brush.is_invalid() {
                let _ = DeleteObject(self.edit_bg_brush);
            }
        }
    }
}

impl FormState<'_> {
    fn s(&self, v: f32) -> i32 {
        (v * self.scale).round() as i32
    }

    fn visible_rows(&self) -> usize {
        4
    }

    fn row_rect(&self, slot: usize) -> RECT {
        let row_h = self.s(36.0);
        let top = self.list_card.top + self.s(30.0) + row_h * slot as i32;
        RECT {
            left: self.list_card.left + self.s(8.0),
            top,
            right: self.list_card.right - self.s(8.0),
            bottom: top + row_h - self.s(4.0),
        }
    }

    fn del_rect(&self, row: RECT) -> RECT {
        RECT {
            left: row.right - self.s(46.0),
            top: row.top + self.s(4.0),
            right: row.right - self.s(6.0),
            bottom: row.bottom - self.s(4.0),
        }
    }

    fn hit(&self, x: i32, y: i32) -> Hover {
        let mut next = Hover::None;
        if pt_in_rect(self.close_rect, x, y) {
            next = Hover::Close;
        } else if pt_in_rect(self.cancel_rect, x, y) {
            next = Hover::Cancel;
        } else if pt_in_rect(self.save_rect, x, y) {
            next = Hover::Save;
        } else if pt_in_rect(self.add_rect, x, y) {
            next = Hover::Add;
        } else if let Some((i, _)) = self
            .kind_rects
            .iter()
            .enumerate()
            .find(|(_, r)| pt_in_rect(**r, x, y))
        {
            next = Hover::Kind(i);
        } else if let Some((i, _)) = self
            .chip_rects
            .iter()
            .enumerate()
            .find(|(_, r)| pt_in_rect(**r, x, y))
        {
            next = Hover::Chip(i);
        } else {
            for slot in 0..self.visible_rows() {
                let idx = self.scroll + slot;
                if idx >= self.entries.len() {
                    break;
                }
                let rr = self.row_rect(slot);
                if pt_in_rect(self.del_rect(rr), x, y) {
                    next = Hover::Delete(idx);
                    break;
                } else if pt_in_rect(rr, x, y) {
                    next = Hover::Row(idx);
                    break;
                }
            }
        }
        next
    }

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
                    if self.selected_kind >= 2 {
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
            kind: self.selected_kind,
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
                    self.scroll = self.entries.len().saturating_sub(self.visible_rows());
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
    ONCE.call_once(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
            lpfnWndProc: Some(strategy_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: STRATEGY_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    });
}

pub fn prompt_strategy_form(
    owner: isize,
    today: &str,
    initial: &[StrategyEntry],
    suggestions: &[(String, String)],
    validate: impl Fn(&[StrategyEntry]) -> Result<(), String>,
) -> Option<Vec<StrategyEntry>> {
    ensure_strategy_class();
    let owner_hwnd = HWND(owner as *mut _);
    let dpi = unsafe {
        if !owner_hwnd.is_invalid() {
            GetDpiForWindow(owner_hwnd)
        } else {
            96
        }
    };
    let scale = (dpi as f32 / 96.0).clamp(1.0, 2.5);
    let s = |v: f32| (v * scale).round() as i32;

    let chips: Vec<(String, String)> = suggestions.iter().take(5).cloned().collect();
    let has_chips = !chips.is_empty();

    let win_w = s(580.0);
    let pad = s(22.0);
    let inner_w = win_w - pad * 2;
    let header_h = s(54.0);

    // Type pills (6 in a row)
    let kind_top = header_h + s(6.0);
    let kind_gap = s(6.0);
    let kind_w = (inner_w - kind_gap * 5) / 6;
    let kind_h = s(28.0);
    let kind_rects = std::array::from_fn(|i| RECT {
        left: pad + (kind_w + kind_gap) * i as i32,
        top: kind_top,
        right: pad + (kind_w + kind_gap) * i as i32 + kind_w,
        bottom: kind_top + kind_h,
    });

    // Optional quick-pick chips row
    let mut y = kind_top + kind_h + s(12.0);
    let mut chip_rects = Vec::new();
    if has_chips {
        let chip_h = s(22.0);
        let mut cx = pad + s(64.0);
        for (code, _) in &chips {
            let cw = s((code.len() as f32 * 7.8 + 18.0).clamp(58.0, 96.0));
            if cx + cw > win_w - pad {
                break;
            }
            chip_rects.push(RECT {
                left: cx,
                top: y,
                right: cx + cw,
                bottom: y + chip_h,
            });
            cx += cw + s(6.0);
        }
        y += chip_h + s(10.0);
    }

    // Code and amount above the date, rate/units and optional limit.
    let col_gap = s(14.0);
    let col_w = (inner_w - col_gap) / 2;
    let field_h = s(34.0);
    let label_gap = s(20.0);
    let row_gap = s(12.0);

    let r1_top = y + label_gap;
    let r2_top = r1_top + field_h + row_gap + label_gap;
    let third = (inner_w - 2 * col_gap) / 3;
    let field_rects = [
        RECT {
            left: pad,
            top: r1_top,
            right: pad + col_w,
            bottom: r1_top + field_h,
        },
        RECT {
            left: pad + col_w + col_gap,
            top: r1_top,
            right: win_w - pad,
            bottom: r1_top + field_h,
        },
        RECT {
            left: pad,
            top: r2_top,
            right: pad + third,
            bottom: r2_top + field_h,
        },
        RECT {
            left: pad + third + col_gap,
            top: r2_top,
            right: pad + 2 * third + col_gap,
            bottom: r2_top + field_h,
        },
        RECT {
            left: win_w - pad - third,
            top: r2_top,
            right: win_w - pad,
            bottom: r2_top + field_h,
        },
    ];

    // Add button row
    let add_top = r2_top + field_h + s(12.0);
    let add_h = s(30.0);
    let add_w = s(112.0);
    let add_rect = RECT {
        left: win_w - pad - add_w,
        top: add_top,
        right: win_w - pad,
        bottom: add_top + add_h,
    };

    // List card
    let list_top = add_top + add_h + s(14.0);
    let list_h = s(182.0);
    let list_card = RECT {
        left: pad,
        top: list_top,
        right: win_w - pad,
        bottom: list_top + list_h,
    };

    // Footer
    let btn_h = s(32.0);
    let btn_gap = s(10.0);
    let save_w = s(102.0);
    let cancel_w = s(82.0);
    let win_h = list_top + list_h + s(72.0);
    let footer_y = win_h - s(16.0) - btn_h;
    let save_rect = RECT {
        left: win_w - pad - save_w,
        top: footer_y,
        right: win_w - pad,
        bottom: footer_y + btn_h,
    };
    let cancel_rect = RECT {
        left: save_rect.left - btn_gap - cancel_w,
        top: footer_y,
        right: save_rect.left - btn_gap,
        bottom: footer_y + btn_h,
    };
    let close_sz = s(28.0);
    let close_rect = RECT {
        left: win_w - s(16.0) - close_sz,
        top: (header_h - close_sz) / 2,
        right: win_w - s(16.0),
        bottom: (header_h + close_sz) / 2,
    };

    let (x, y) = compute_center_pos(owner_hwnd, win_w, win_h);
    let dark = popup_theme_dark();
    let pal = DialogPalette::for_theme(dark);

    let mut state = Box::new(FormState {
        today: today.to_owned(),
        entries: initial.to_vec(),
        chips,
        validate: &validate,
        selected_kind: 0,
        editing: None,
        scroll: 0,
        error_msg: String::new(),
        dark,
        glass: false,
        scale,
        title_font: create_ui_font(s(15.5), FW_SEMIBOLD.0 as i32),
        body_font: create_ui_font(s(13.0), FW_NORMAL.0 as i32),
        small_font: create_ui_font(s(11.5), FW_NORMAL.0 as i32),
        btn_font: create_ui_font(s(12.5), FW_MEDIUM.0 as i32),
        edit_bg_brush: unsafe { CreateSolidBrush(pal.surface) },
        hover: Hover::None,
        done: false,
        accepted: false,
        header_h,
        close_rect,
        kind_rects,
        chip_rects,
        field_rects,
        add_rect,
        list_card,
        cancel_rect,
        save_rect,
    });

    let hinst = unsafe { GetModuleHandleW(None) }.ok()?;
    let state_ptr = (&mut *state as *mut FormState) as *const std::ffi::c_void;
    let ex_style = if owner_hwnd.is_invalid() {
        WS_EX_APPWINDOW
    } else {
        WS_EX_TOOLWINDOW
    };
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            STRATEGY_CLASS,
            w!("配置投资策略"),
            WS_POPUP | WS_CLIPCHILDREN,
            x,
            y,
            win_w,
            win_h,
            owner_hwnd,
            None,
            hinst,
            Some(state_ptr),
        )
        .ok()?
    };

    let disable_owner =
        !owner_hwnd.is_invalid() && unsafe { IsWindowEnabled(owner_hwnd).as_bool() };
    unsafe {
        if disable_owner {
            let _ = EnableWindow(owner_hwnd, false);
        }
        state.show_limit(hwnd);
        state.glass = crate::material::acrylic(hwnd, dark, header_h);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        if let Ok(code_edit) = GetDlgItem(hwnd, EDIT_CODE) {
            let _ = SetFocus(code_edit);
        }
    }

    let mut msg = MSG::default();
    unsafe {
        while !state.done {
            let ret = GetMessageW(&mut msg, None, 0, 0).0;
            if ret == 0 {
                PostQuitMessage(msg.wParam.0 as i32);
            }
            if ret <= 0 {
                break;
            }
            if msg.message == WM_KEYDOWN {
                let vk = msg.wParam.0 as u16;
                if vk == 9 {
                    let reverse = GetKeyState(16) < 0;
                    if let Ok(next) = GetNextDlgTabItem(hwnd, msg.hwnd, reverse) {
                        let _ = SetFocus(next);
                        SendMessageW(next, EM_SETSEL, WPARAM(0), LPARAM(-1));
                    }
                    continue;
                }
                if vk == VK_ESCAPE.0 {
                    state.done = true;
                    state.accepted = false;
                    break;
                }
                if vk == VK_RETURN.0 {
                    state.try_add_current(hwnd);
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if disable_owner {
            let _ = EnableWindow(owner_hwnd, true);
        }
        let _ = DestroyWindow(hwnd);
    }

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
        let s = |v: f32| (v * state.scale).round() as i32;

        match msg {
            WM_CREATE => {
                let hinst = GetModuleHandleW(None).unwrap_or_default();
                let style =
                    WINDOW_STYLE((WS_CHILD | WS_VISIBLE | WS_TABSTOP).0 | ES_AUTOHSCROLL as u32);
                let defaults = ["", "", state.today.as_str(), "", ""];
                let inset_x = s(10.0);
                let inset_y = s(7.0);
                for (i, frame) in state.field_rects.iter().enumerate() {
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
                        WPARAM(state.body_font.0 as usize),
                        LPARAM(1),
                    );
                }
                LRESULT(0)
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
                let hdc = HDC(wp.0 as *mut _);
                SetTextColor(hdc, pal.text);
                SetBkColor(hdc, pal.surface);
                LRESULT(state.edit_bg_brush.0 as isize)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                paint::paint(hwnd, state);
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) as i16) as i32;
                let max_scroll = state.entries.len().saturating_sub(state.visible_rows());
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
                let next = state.hit(x, y);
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
                match state.hit(x, y) {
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
                        if state.selected_kind != i {
                            if i == 0 || state.selected_kind == 0 {
                                state.set_edit(hwnd, EDIT_EXTRA, "");
                            }
                            if i < 3 || state.selected_kind < 3 {
                                state.set_edit(hwnd, EDIT_LIMIT, "");
                            }
                            state.selected_kind = i;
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
                        let max_scroll = state.entries.len().saturating_sub(state.visible_rows());
                        state.scroll = state.scroll.min(max_scroll);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    Hover::Row(idx) => {
                        let item = state.entries[idx].clone();
                        state.editing = Some(idx);
                        state.error_msg.clear();
                        state.selected_kind = item.kind;
                        state.show_limit(hwnd);
                        state.set_edit(hwnd, EDIT_LIMIT, &item.limit);
                        state.set_edit(hwnd, EDIT_CODE, &item.code);
                        state.set_edit(hwnd, EDIT_AMOUNT, &item.amount);
                        state.set_edit(hwnd, EDIT_START, &item.start);
                        state.set_edit(hwnd, EDIT_EXTRA, &item.extra);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    Hover::None if y < state.header_h => {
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
