use super::{LyricLine, LyricsTrack, normalized};
use flate2::read::ZlibDecoder;
use regex::Regex;
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::LazyLock,
};

const LIMIT: u64 = 1024 * 1024;
const MASK: [u8; 16] = [
    0x40, 0x47, 0x61, 0x77, 0x5e, 0x32, 0x74, 0x47, 0x51, 0x36, 0x31, 0x2d, 0xce, 0xd2, 0x6e, 0x69,
];

fn decode(data: &[u8]) -> String {
    let (enc, start) = encoding_rs::Encoding::for_bom(data).unwrap_or((
        if std::str::from_utf8(data).is_ok() {
            encoding_rs::UTF_8
        } else {
            encoding_rs::GBK
        },
        0,
    ));
    enc.decode_without_bom_handling(&data[start..])
        .0
        .into_owned()
}

fn folder() -> Option<PathBuf> {
    let ini = PathBuf::from(std::env::var_os("APPDATA")?).join("KuGou8/kugou.ini");
    let text = decode(&std::fs::read(ini).ok()?);
    let path = text
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(k, v)| k.trim().eq_ignore_ascii_case("LyricPath") && !v.trim().is_empty())?
        .1
        .trim()
        .trim_matches('"');
    static ENV: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"%([^%]+)%").unwrap());
    let path = PathBuf::from(
        ENV.replace_all(path, |m: &regex::Captures<'_>| {
            std::env::var(&m[1]).unwrap_or_else(|_| m[0].to_string())
        })
        .as_ref(),
    );
    path.is_absolute().then_some(path)
}

fn parse_krc(data: &[u8]) -> Option<LyricsTrack> {
    let compressed: Vec<u8> = data
        .strip_prefix(b"krc1")?
        .iter()
        .enumerate()
        .map(|(i, b)| b ^ MASK[i % 16])
        .collect();
    let mut raw = String::new();
    ZlibDecoder::new(compressed.as_slice())
        .take(LIMIT + 1)
        .read_to_string(&mut raw)
        .ok()?;
    if raw.len() as u64 > LIMIT {
        return None;
    }
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<-?\d+,\d+,\d+>").unwrap());
    let lines = raw
        .trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|line| {
            let (stamp, text) = line.strip_prefix('[')?.split_once(']')?;
            let (ms, length) = stamp.split_once(',')?;
            length.parse::<u32>().ok()?;
            Some(LyricLine {
                time_s: ms.parse::<u32>().ok()? as f64 / 1000.,
                text: WORD.replace_all(text, "").into_owned(),
            })
        })
        .collect();
    Some(LyricsTrack::prepare(lines))
}

pub(super) fn find(title: &str, artist: &str, duration: f64) -> Option<LyricsTrack> {
    find_in(&folder()?, title, artist, duration)
}
fn find_in(dir: &Path, title: &str, artist: &str, duration: f64) -> Option<LyricsTrack> {
    static SUFFIX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)-[a-f0-9]{32}(?:-[a-f0-9]+)*$").unwrap());
    let artist = normalized(artist);
    let title = normalized(title);
    if artist.is_empty() || title.is_empty() {
        return None;
    }
    let clean = title.strip_suffix("explicit").unwrap_or(&title);
    let mut candidates = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        let krc = ext.eq_ignore_ascii_case("krc");
        if !krc && !ext.eq_ignore_ascii_case("lrc") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some((singer, name)) = stem.split_once(" - ") else {
            continue;
        };
        if normalized(singer) != artist {
            continue;
        }
        let name = normalized(&SUFFIX.replace(name, ""));
        if name != title && name != clean {
            continue;
        }
        if let Ok(meta) = entry.metadata()
            && meta.is_file()
            && meta.len() <= LIMIT
        {
            candidates.push((name == title, meta.modified().ok(), krc, path));
        }
    }
    candidates.sort_unstable();
    for (_, _, krc, path) in candidates.into_iter().rev() {
        let Ok(data) = std::fs::read(path) else {
            continue;
        };
        let track = if krc {
            parse_krc(&data)
        } else {
            Some(LyricsTrack::parse_lrc(&decode(&data)))
        };
        if let Some(track) = track
            && track.fits(duration)
        {
            return Some(track);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_matches_exact_singer_and_skips_corrupt_krc() {
        use std::io::Write;
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all("[0,250]作曲：甲\n[1250,800]<0,300,0>你<300,500,0>好".as_bytes())
            .unwrap();
        let mut bytes = b"krc1".to_vec();
        bytes.extend(
            enc.finish()
                .unwrap()
                .iter()
                .enumerate()
                .map(|(i, b)| b ^ MASK[i % 16]),
        );
        let dir = std::env::temp_dir().join(format!(
            "wisland-krc-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("歌手 - 测试-0123456789abcdef0123456789abcdef-123-00000000.krc");
        std::fs::write(&file, bytes).unwrap();
        assert!(find_in(&dir, "测试", "翻唱者", 180.).is_none());
        assert!(find_in(&dir, "测试 (Live)", "歌手", 180.).is_none());
        let l = find_in(&dir, "测试 (Explicit)", "歌手", 180.).unwrap();
        assert_eq!(l.line_at(1.25), Some((0, "你好")));
        std::fs::write(&file, b"krc1invalid").unwrap();
        assert!(find_in(&dir, "测试", "歌手", 180.).is_none());
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
