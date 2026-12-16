use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};

const HKEY_CURRENT_USER: isize = -2147483647; // 0x8000_0001u32 as isize
const KEY_READ: u32 = 0x20019;
const KEY_SET_VALUE: u32 = 0x0002;
const REG_SZ: u32 = 1;
const ERROR_SUCCESS: i32 = 0;
const ERROR_FILE_NOT_FOUND: i32 = 2;

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "Wisland";

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(
        hkey: isize,
        lp_sub_key: *const u16,
        ul_options: u32,
        sam_desired: u32,
        phk_result: *mut isize,
    ) -> i32;
    fn RegQueryValueExW(
        hkey: isize,
        lp_value_name: *const u16,
        lp_reserved: *const u32,
        lp_type: *mut u32,
        lp_data: *mut u8,
        lpcb_data: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        hkey: isize,
        lp_value_name: *const u16,
        reserved: u32,
        dw_type: u32,
        lp_data: *const u8,
        cb_data: u32,
    ) -> i32;
    fn RegDeleteValueW(hkey: isize, lp_value_name: *const u16) -> i32;
    fn RegCloseKey(hkey: isize) -> i32;
}

fn wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain([0]).collect()
}

pub fn is_autostart_enabled() -> bool {
    let subkey = wide_null(RUN_SUBKEY);
    let name = wide_null(VALUE_NAME);
    let mut hkey: isize = 0;
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if status != ERROR_SUCCESS || hkey == 0 {
        return false;
    }
    let mut ty: u32 = 0;
    let mut size: u32 = 0;
    let q = unsafe {
        RegQueryValueExW(
            hkey,
            name.as_ptr(),
            null(),
            &mut ty,
            null_mut(),
            &mut size,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }
    q == ERROR_SUCCESS && ty == REG_SZ && size > 2
}

pub fn set_autostart_enabled(enable: bool) -> Result<(), String> {
    let subkey = wide_null(RUN_SUBKEY);
    let name = wide_null(VALUE_NAME);
    let mut hkey: isize = 0;
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if status != ERROR_SUCCESS || hkey == 0 {
        return Err(format!("无法打开开机自启注册表项（错误码 {status}）"));
    }
    let res = if enable {
        let exe = std::env::current_exe().map_err(|e| format!("无法获取程序路径：{e}"))?;
        let command = format!("\"{}\"", exe.display());
        let wide = wide_null(&command);
        let bytes = (wide.len() * std::mem::size_of::<u16>()) as u32;
        let code = unsafe {
            RegSetValueExW(
                hkey,
                name.as_ptr(),
                0,
                REG_SZ,
                wide.as_ptr() as *const u8,
                bytes,
            )
        };
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("写入开机自启失败（错误码 {code}）"))
        }
    } else {
        let code = unsafe { RegDeleteValueW(hkey, name.as_ptr()) };
        if code == ERROR_SUCCESS || code == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("取消开机自启失败（错误码 {code}）"))
        }
    };
    unsafe {
        RegCloseKey(hkey);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_query_does_not_panic() {
        let _ = is_autostart_enabled();
    }
}
