use windows::Win32::Foundation::{HWND, LPARAM, RPC_E_CHANGED_MODE, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

const EDIT_ID: u16 = 100;
const MAX_TEXT: usize = 100_000;

struct EditState {
    text: Vec<u16>,
}

pub fn prompt_text(owner: isize, title: &str, initial: &str, multiline: bool) -> Option<String> {
    text_dialog(owner, title, initial, multiline, 0)
}

pub fn prompt_secret(owner: isize, title: &str) -> Option<String> {
    text_dialog(owner, title, "", false, ES_PASSWORD)
}

pub fn view_text(owner: isize, title: &str, text: &str) {
    let _ = text_dialog(owner, title, text, true, ES_READONLY);
}

pub fn pick_open_file(owner: isize, title: &str) -> Option<String> {
    struct Apartment(bool);
    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if init.is_err() && init != RPC_E_CHANGED_MODE {
            return None;
        }
        let _apartment = Apartment(init.is_ok());
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let wide_title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let _ = dialog.SetTitle(PCWSTR(wide_title.as_ptr()));
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST);
        dialog.Show(HWND(owner as *mut _)).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        path
    }
}

fn text_dialog(
    owner: isize,
    title: &str,
    initial: &str,
    multiline: bool,
    additional_style: i32,
) -> Option<String> {
    let height = if multiline { 160 } else { 55 };
    let style = (WS_POPUP | WS_CAPTION | WS_SYSMENU).0 | (DS_CENTER | DS_SETFONT) as u32;
    // A dialog template is WORD-based with each control DWORD-aligned.
    let mut words = vec![
        style as u16,
        (style >> 16) as u16,
        0,
        0,
        3,
        0,
        0,
        300,
        height,
    ];
    words.extend([0, 0]); // No menu and default dialog class.
    string(&mut words, title);
    words.push(9);
    string(&mut words, "Microsoft YaHei UI");
    let edit_style = WS_BORDER
        | WS_TABSTOP
        | if multiline {
            WS_VSCROLL
        } else {
            WINDOW_STYLE(0)
        };
    let edit_options = if multiline {
        ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL
    } else {
        ES_AUTOHSCROLL
    };
    control(
        &mut words,
        edit_style.0 | (edit_options | additional_style) as u32,
        [8, 8, 284, height - 35],
        EDIT_ID,
        0x81,
        "",
    );
    control(
        &mut words,
        WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32,
        [182, height - 22, 52, 14],
        IDOK.0 as u16,
        0x80,
        "确定",
    );
    control(
        &mut words,
        WS_TABSTOP.0,
        [240, height - 22, 52, 14],
        IDCANCEL.0 as u16,
        0x80,
        "取消",
    );
    if words.len() % 2 != 0 {
        words.push(0);
    }
    let template: Vec<u32> = words
        .chunks_exact(2)
        .map(|pair| u32::from(pair[0]) | (u32::from(pair[1]) << 16))
        .collect();
    let mut state = EditState {
        text: initial.encode_utf16().take(MAX_TEXT).chain([0]).collect(),
    };
    let module = unsafe { GetModuleHandleW(None) }.ok()?;
    let result = unsafe {
        DialogBoxIndirectParamW(
            module,
            template.as_ptr().cast(),
            HWND(owner as *mut _),
            Some(dialog_proc),
            LPARAM((&mut state as *mut EditState) as isize),
        )
    };
    (result == IDOK.0 as isize).then(|| String::from_utf16_lossy(&state.text))
}

fn string(words: &mut Vec<u16>, value: &str) {
    words.extend(value.encode_utf16());
    words.push(0);
}

fn control(words: &mut Vec<u16>, style: u32, rect: [u16; 4], id: u16, class: u16, label: &str) {
    if words.len() % 2 != 0 {
        words.push(0);
    }
    let style = style | (WS_CHILD | WS_VISIBLE).0;
    words.extend([style as u16, (style >> 16) as u16, 0, 0]);
    words.extend(rect);
    words.extend([id, 0xffff, class]);
    string(words, label);
    words.push(0);
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> isize {
    unsafe {
        match message {
            WM_INITDIALOG => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, lp.0);
                let state = &*(lp.0 as *const EditState);
                let _ = SetDlgItemTextW(hwnd, i32::from(EDIT_ID), PCWSTR(state.text.as_ptr()));
                if let Ok(edit) = GetDlgItem(hwnd, i32::from(EDIT_ID)) {
                    const EM_SETLIMITTEXT: u32 = 0xc5;
                    SendMessageW(edit, EM_SETLIMITTEXT, WPARAM(MAX_TEXT), LPARAM(0));
                }
                1
            }
            WM_COMMAND if wp.0 as u16 == IDOK.0 as u16 => {
                let state = &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EditState);
                let mut value = vec![0; MAX_TEXT + 1];
                let len = GetDlgItemTextW(hwnd, i32::from(EDIT_ID), &mut value);
                value.truncate(len as usize);
                state.text = value;
                let _ = EndDialog(hwnd, IDOK.0 as isize);
                1
            }
            WM_CLOSE => {
                let _ = EndDialog(hwnd, IDCANCEL.0 as isize);
                1
            }
            WM_COMMAND if wp.0 as u16 == IDCANCEL.0 as u16 => {
                let _ = EndDialog(hwnd, IDCANCEL.0 as isize);
                1
            }
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use windows::core::w;

    #[test]
    fn native_multiline_dialog_returns_unicode_text() {
        let owner = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let helper = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Ok(hwnd) =
                    unsafe { FindWindowW(w!("#32770"), w!("Wisland 文本输入测试")) }
                {
                    return unsafe {
                        SendMessageW(hwnd, WM_COMMAND, WPARAM(IDOK.0 as usize), LPARAM(0));
                        true
                    };
                }
                if Instant::now() >= deadline {
                    let _ = unsafe { PostThreadMessageW(owner, WM_QUIT, WPARAM(0), LPARAM(0)) };
                    return false;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let result = prompt_text(0, "Wisland 文本输入测试", "第一行\r\n第二行", true);
        assert_eq!(result.as_deref(), Some("第一行\r\n第二行"));
        assert!(helper.join().unwrap());
    }
}
