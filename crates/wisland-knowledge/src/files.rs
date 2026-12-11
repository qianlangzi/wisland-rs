use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use uuid::Uuid;

pub(crate) fn source_hasher(kind: &str) -> Sha256 {
    let mut checksum = Sha256::new();
    checksum.update(kind);
    checksum.update([0]);
    checksum
}

pub(crate) fn safe_name(value: &str, limit: usize) -> String {
    let name: String = value
        .chars()
        .map(|character| {
            if character <= '\x1f' || "<>:\"/\\|?*[]#^".contains(character) {
                '_'
            } else {
                character
            }
        })
        .collect();
    let name: String = name.trim_matches([' ', '.']).chars().take(limit).collect();
    let name = name.trim_end_matches([' ', '.']);
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let numbered = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    if name.is_empty()
        || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || numbered.is_some_and(|digit| {
            matches!(
                digit,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    {
        format!("收集资料_{name}")
    } else {
        name.to_owned()
    }
}

pub(crate) struct StagedFile(PathBuf);

impl StagedFile {
    pub(crate) fn new(dir: &Path) -> io::Result<(Self, File)> {
        let path = dir.join(format!(".{}.tmp", Uuid::new_v4()));
        let file = File::options().write(true).create_new(true).open(&path)?;
        Ok((Self(path), file))
    }

    pub(crate) fn publish_new(&self, path: &Path) -> io::Result<()> {
        fs::hard_link(&self.0, path)
    }
    pub(crate) fn replace(&self, path: &Path) -> io::Result<()> {
        fs::rename(&self.0, path)
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub(crate) fn hash_reader(mut reader: impl Read) -> io::Result<String> {
    let mut checksum = Sha256::new();
    io::copy(&mut reader, &mut checksum)?;
    Ok(format!("{:x}", checksum.finalize()))
}

pub(crate) fn fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\u{13a0}'..='\u{13fd}' | '\u{ab70}'..='\u{abbf}' => {
                folded.extend(character.to_uppercase())
            }
            '\u{b5}' => folded.push_str("\u{3bc}"),
            '\u{df}' => folded.push_str("\u{73}\u{73}"),
            '\u{149}' => folded.push_str("\u{2bc}\u{6e}"),
            '\u{17f}' => folded.push_str("\u{73}"),
            '\u{1f0}' => folded.push_str("\u{6a}\u{30c}"),
            '\u{345}' => folded.push_str("\u{3b9}"),
            '\u{390}' => folded.push_str("\u{3b9}\u{308}\u{301}"),
            '\u{3b0}' => folded.push_str("\u{3c5}\u{308}\u{301}"),
            '\u{3c2}' => folded.push_str("\u{3c3}"),
            '\u{3d0}' => folded.push_str("\u{3b2}"),
            '\u{3d1}' => folded.push_str("\u{3b8}"),
            '\u{3d5}' => folded.push_str("\u{3c6}"),
            '\u{3d6}' => folded.push_str("\u{3c0}"),
            '\u{3f0}' => folded.push_str("\u{3ba}"),
            '\u{3f1}' => folded.push_str("\u{3c1}"),
            '\u{3f5}' => folded.push_str("\u{3b5}"),
            '\u{587}' => folded.push_str("\u{565}\u{582}"),
            '\u{1c80}' => folded.push_str("\u{432}"),
            '\u{1c81}' => folded.push_str("\u{434}"),
            '\u{1c82}' => folded.push_str("\u{43e}"),
            '\u{1c83}' => folded.push_str("\u{441}"),
            '\u{1c84}' => folded.push_str("\u{442}"),
            '\u{1c85}' => folded.push_str("\u{442}"),
            '\u{1c86}' => folded.push_str("\u{44a}"),
            '\u{1c87}' => folded.push_str("\u{463}"),
            '\u{1c88}' => folded.push_str("\u{a64b}"),
            '\u{1e96}' => folded.push_str("\u{68}\u{331}"),
            '\u{1e97}' => folded.push_str("\u{74}\u{308}"),
            '\u{1e98}' => folded.push_str("\u{77}\u{30a}"),
            '\u{1e99}' => folded.push_str("\u{79}\u{30a}"),
            '\u{1e9a}' => folded.push_str("\u{61}\u{2be}"),
            '\u{1e9b}' => folded.push_str("\u{1e61}"),
            '\u{1e9e}' => folded.push_str("\u{73}\u{73}"),
            '\u{1f50}' => folded.push_str("\u{3c5}\u{313}"),
            '\u{1f52}' => folded.push_str("\u{3c5}\u{313}\u{300}"),
            '\u{1f54}' => folded.push_str("\u{3c5}\u{313}\u{301}"),
            '\u{1f56}' => folded.push_str("\u{3c5}\u{313}\u{342}"),
            '\u{1f80}' => folded.push_str("\u{1f00}\u{3b9}"),
            '\u{1f81}' => folded.push_str("\u{1f01}\u{3b9}"),
            '\u{1f82}' => folded.push_str("\u{1f02}\u{3b9}"),
            '\u{1f83}' => folded.push_str("\u{1f03}\u{3b9}"),
            '\u{1f84}' => folded.push_str("\u{1f04}\u{3b9}"),
            '\u{1f85}' => folded.push_str("\u{1f05}\u{3b9}"),
            '\u{1f86}' => folded.push_str("\u{1f06}\u{3b9}"),
            '\u{1f87}' => folded.push_str("\u{1f07}\u{3b9}"),
            '\u{1f88}' => folded.push_str("\u{1f00}\u{3b9}"),
            '\u{1f89}' => folded.push_str("\u{1f01}\u{3b9}"),
            '\u{1f8a}' => folded.push_str("\u{1f02}\u{3b9}"),
            '\u{1f8b}' => folded.push_str("\u{1f03}\u{3b9}"),
            '\u{1f8c}' => folded.push_str("\u{1f04}\u{3b9}"),
            '\u{1f8d}' => folded.push_str("\u{1f05}\u{3b9}"),
            '\u{1f8e}' => folded.push_str("\u{1f06}\u{3b9}"),
            '\u{1f8f}' => folded.push_str("\u{1f07}\u{3b9}"),
            '\u{1f90}' => folded.push_str("\u{1f20}\u{3b9}"),
            '\u{1f91}' => folded.push_str("\u{1f21}\u{3b9}"),
            '\u{1f92}' => folded.push_str("\u{1f22}\u{3b9}"),
            '\u{1f93}' => folded.push_str("\u{1f23}\u{3b9}"),
            '\u{1f94}' => folded.push_str("\u{1f24}\u{3b9}"),
            '\u{1f95}' => folded.push_str("\u{1f25}\u{3b9}"),
            '\u{1f96}' => folded.push_str("\u{1f26}\u{3b9}"),
            '\u{1f97}' => folded.push_str("\u{1f27}\u{3b9}"),
            '\u{1f98}' => folded.push_str("\u{1f20}\u{3b9}"),
            '\u{1f99}' => folded.push_str("\u{1f21}\u{3b9}"),
            '\u{1f9a}' => folded.push_str("\u{1f22}\u{3b9}"),
            '\u{1f9b}' => folded.push_str("\u{1f23}\u{3b9}"),
            '\u{1f9c}' => folded.push_str("\u{1f24}\u{3b9}"),
            '\u{1f9d}' => folded.push_str("\u{1f25}\u{3b9}"),
            '\u{1f9e}' => folded.push_str("\u{1f26}\u{3b9}"),
            '\u{1f9f}' => folded.push_str("\u{1f27}\u{3b9}"),
            '\u{1fa0}' => folded.push_str("\u{1f60}\u{3b9}"),
            '\u{1fa1}' => folded.push_str("\u{1f61}\u{3b9}"),
            '\u{1fa2}' => folded.push_str("\u{1f62}\u{3b9}"),
            '\u{1fa3}' => folded.push_str("\u{1f63}\u{3b9}"),
            '\u{1fa4}' => folded.push_str("\u{1f64}\u{3b9}"),
            '\u{1fa5}' => folded.push_str("\u{1f65}\u{3b9}"),
            '\u{1fa6}' => folded.push_str("\u{1f66}\u{3b9}"),
            '\u{1fa7}' => folded.push_str("\u{1f67}\u{3b9}"),
            '\u{1fa8}' => folded.push_str("\u{1f60}\u{3b9}"),
            '\u{1fa9}' => folded.push_str("\u{1f61}\u{3b9}"),
            '\u{1faa}' => folded.push_str("\u{1f62}\u{3b9}"),
            '\u{1fab}' => folded.push_str("\u{1f63}\u{3b9}"),
            '\u{1fac}' => folded.push_str("\u{1f64}\u{3b9}"),
            '\u{1fad}' => folded.push_str("\u{1f65}\u{3b9}"),
            '\u{1fae}' => folded.push_str("\u{1f66}\u{3b9}"),
            '\u{1faf}' => folded.push_str("\u{1f67}\u{3b9}"),
            '\u{1fb2}' => folded.push_str("\u{1f70}\u{3b9}"),
            '\u{1fb3}' => folded.push_str("\u{3b1}\u{3b9}"),
            '\u{1fb4}' => folded.push_str("\u{3ac}\u{3b9}"),
            '\u{1fb6}' => folded.push_str("\u{3b1}\u{342}"),
            '\u{1fb7}' => folded.push_str("\u{3b1}\u{342}\u{3b9}"),
            '\u{1fbc}' => folded.push_str("\u{3b1}\u{3b9}"),
            '\u{1fbe}' => folded.push_str("\u{3b9}"),
            '\u{1fc2}' => folded.push_str("\u{1f74}\u{3b9}"),
            '\u{1fc3}' => folded.push_str("\u{3b7}\u{3b9}"),
            '\u{1fc4}' => folded.push_str("\u{3ae}\u{3b9}"),
            '\u{1fc6}' => folded.push_str("\u{3b7}\u{342}"),
            '\u{1fc7}' => folded.push_str("\u{3b7}\u{342}\u{3b9}"),
            '\u{1fcc}' => folded.push_str("\u{3b7}\u{3b9}"),
            '\u{1fd2}' => folded.push_str("\u{3b9}\u{308}\u{300}"),
            '\u{1fd3}' => folded.push_str("\u{3b9}\u{308}\u{301}"),
            '\u{1fd6}' => folded.push_str("\u{3b9}\u{342}"),
            '\u{1fd7}' => folded.push_str("\u{3b9}\u{308}\u{342}"),
            '\u{1fe2}' => folded.push_str("\u{3c5}\u{308}\u{300}"),
            '\u{1fe3}' => folded.push_str("\u{3c5}\u{308}\u{301}"),
            '\u{1fe4}' => folded.push_str("\u{3c1}\u{313}"),
            '\u{1fe6}' => folded.push_str("\u{3c5}\u{342}"),
            '\u{1fe7}' => folded.push_str("\u{3c5}\u{308}\u{342}"),
            '\u{1ff2}' => folded.push_str("\u{1f7c}\u{3b9}"),
            '\u{1ff3}' => folded.push_str("\u{3c9}\u{3b9}"),
            '\u{1ff4}' => folded.push_str("\u{3ce}\u{3b9}"),
            '\u{1ff6}' => folded.push_str("\u{3c9}\u{342}"),
            '\u{1ff7}' => folded.push_str("\u{3c9}\u{342}\u{3b9}"),
            '\u{1ffc}' => folded.push_str("\u{3c9}\u{3b9}"),
            '\u{fb00}' => folded.push_str("\u{66}\u{66}"),
            '\u{fb01}' => folded.push_str("\u{66}\u{69}"),
            '\u{fb02}' => folded.push_str("\u{66}\u{6c}"),
            '\u{fb03}' => folded.push_str("\u{66}\u{66}\u{69}"),
            '\u{fb04}' => folded.push_str("\u{66}\u{66}\u{6c}"),
            '\u{fb05}' => folded.push_str("\u{73}\u{74}"),
            '\u{fb06}' => folded.push_str("\u{73}\u{74}"),
            '\u{fb13}' => folded.push_str("\u{574}\u{576}"),
            '\u{fb14}' => folded.push_str("\u{574}\u{565}"),
            '\u{fb15}' => folded.push_str("\u{574}\u{56b}"),
            '\u{fb16}' => folded.push_str("\u{57e}\u{576}"),
            '\u{fb17}' => folded.push_str("\u{574}\u{56d}"),
            _ => folded.extend(character.to_lowercase()),
        }
    }
    folded
}
