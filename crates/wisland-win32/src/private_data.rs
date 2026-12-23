use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

pub fn protect(input: &mut [u8]) -> Option<Vec<u8>> {
    transform(input, true)
}

pub fn unprotect(input: &mut [u8]) -> Option<Vec<u8>> {
    transform(input, false)
}

fn transform(input: &mut [u8], seal: bool) -> Option<Vec<u8>> {
    if input.is_empty() {
        return None;
    }
    let src = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into().ok()?,
        pbData: input.as_mut_ptr(),
    };
    let mut dst = CRYPT_INTEGER_BLOB::default();
    // Both calls are synchronous. The destination is allocated by DPAPI, not Rust.
    unsafe {
        if seal {
            CryptProtectData(
                &src,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        } else {
            CryptUnprotectData(
                &src,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        }
        .ok()?;
        if dst.pbData.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts_mut(dst.pbData, dst.cbData as usize);
        let copy = bytes.to_vec();
        for byte in bytes {
            std::ptr::write_volatile(byte, 0);
        }
        let _ = LocalFree(HLOCAL(dst.pbData.cast()));
        Some(copy)
    }
}
