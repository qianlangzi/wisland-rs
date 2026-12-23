//! Windows account-bound JSON storage. Only the original fund ledger may
//! accept plaintext. A malformed encrypted file must never become an empty ledger.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{fs, io, path::Path};
use wisland_core::config::write_json_atomic;
use wisland_win32::private_data;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Encrypted {
    dpapi_v1: Vec<u8>,
}

pub(crate) fn save(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let mut plain = serde_json::to_vec(value).map_err(|_| "无法编码本地记录")?;
    let protected = private_data::protect(&mut plain);
    plain.fill(0);
    let data = Encrypted {
        dpapi_v1: protected.ok_or("Windows 加密失败，未保存")?,
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| "无法创建本地目录")?;
    }
    write_json_atomic(path, &data).map_err(|_| "写入失败，原记录已保留".to_owned())
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    let mut data: Encrypted = serde_json::from_slice(bytes).ok()?;
    let mut plain = private_data::unprotect(&mut data.dpapi_v1)?;
    let result = serde_json::from_slice(&plain).ok();
    plain.fill(0);
    result
}

pub(crate) fn load<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    load_with_legacy(path, |_| None)
}

pub(crate) fn load_with_legacy<T: DeserializeOwned + Default>(
    path: &Path,
    legacy: impl FnOnce(&[u8]) -> Option<T>,
) -> io::Result<T> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(e),
    };
    decode(&bytes)
        .or_else(|| legacy(&bytes))
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}
