//! Some desktop players publish a track only in their main window caption.
//! Never submit arbitrary application or browser window titles to lyric providers.
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId,
    IsWindow, IsWindowVisible, WS_EX_TOOLWINDOW,
};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Player {
    exe: &'static str,
    pub label: &'static str,
    artist_first: bool,
}

pub(super) fn player(app: &str) -> Option<Player> {
    let id = app
        .strip_prefix("audio:")
        .unwrap_or(app)
        .to_ascii_lowercase();
    let stem = id.strip_suffix(".exe").unwrap_or(&id);
    let (exe, label, artist_first) = match stem {
        "cloudmusic" | "cloudmusicwebhelper" => ("cloudmusic.exe", "网易云音乐", false),
        "qqmusic" | "qqmusicweb" => ("qqmusic.exe", "QQ音乐", false),
        "kugou" => ("kugou.exe", "酷狗音乐", true),
        "kwmusic" | "kuwo" => ("kwmusic.exe", "酷我音乐", false),
        "spotify" => ("spotify.exe", "Spotify", true),
        _ if id.starts_with("spotifyab.spotifymusic_") => ("spotify.exe", "Spotify", true),
        _ => return None,
    };
    Some(Player {
        exe,
        label,
        artist_first,
    })
}

impl Player {
    fn parse(self, caption: &str) -> Option<(String, String)> {
        let caption = caption.trim();
        let (left, right) = caption.split_once(" - ")?;
        let (left, right) = if left.trim().eq_ignore_ascii_case(self.label) {
            right.split_once(" - ")?
        } else if let Some((track, suffix)) = right.rsplit_once(" - ")
            && suffix.trim().eq_ignore_ascii_case(self.label)
        {
            (left, track)
        } else {
            (left, right)
        };
        let (title, artist) = if self.artist_first {
            (right, left)
        } else {
            (left, right)
        };
        let (title, artist) = (title.trim(), artist.trim());
        for part in [title, artist] {
            if part.is_empty()
                || part.eq_ignore_ascii_case(self.label)
                || part.contains("://")
                || part.contains('\\')
                || part.chars().any(char::is_control)
            {
                return None;
            }
        }
        Some((title.to_owned(), artist.to_owned()))
    }

    fn owns(self, hwnd: HWND) -> bool {
        (unsafe { IsWindow(hwnd).as_bool() })
            && crate::notify::exe_name_of_hwnd(hwnd.0 as isize) == self.exe
    }

    fn read(self, hwnd: HWND) -> Option<(String, String)> {
        unsafe {
            if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
                return None;
            }
            // Same-process GetWindowTextW can synchronously message our UI thread.
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == std::process::id() {
                return None;
            }
            let mut buf = [0u16; 513];
            let len = GetWindowTextW(hwnd, &mut buf) as usize;
            if !(5..512).contains(&len) || !buf[..len].windows(3).any(|s| s == [32, 45, 32]) {
                return None;
            }
            self.parse(&String::from_utf16_lossy(&buf[..len]))
        }
    }
}

#[derive(Default)]
pub(super) struct Captions {
    window: Option<HWND>,
    miss: Option<(Player, Instant)>,
}

impl Captions {
    pub fn track(&mut self, app: &str) -> Option<(String, String)> {
        let player = player(app)?;
        if let Some(hwnd) = self.window
            && player.owns(hwnd)
        {
            // A temporary app-only caption between tracks isn't a failed search.
            // Keep polling this HWND without installing the enumeration cooldown.
            return player.read(hwnd);
        }
        if self
            .miss
            .is_some_and(|(p, at)| p == player && at.elapsed() < Duration::from_secs(2))
        {
            return None;
        }
        struct Search {
            player: Player,
            found: Option<(HWND, (String, String))>,
        }
        unsafe extern "system" fn visit(hwnd: HWND, context: LPARAM) -> BOOL {
            let search = unsafe { &mut *(context.0 as *mut Search) };
            if let Some(track) = search.player.read(hwnd)
                && search.player.owns(hwnd)
            {
                // Minimized and tray-only players can still have a valid caption.
                search.found = Some((hwnd, track));
                return (!unsafe { IsWindowVisible(hwnd) }.as_bool()).into();
            }
            BOOL(1)
        }
        let mut search = Search {
            player,
            found: None,
        };
        unsafe {
            let _ = EnumWindows(Some(visit), LPARAM((&mut search as *mut Search) as isize));
        }
        self.window = search.found.as_ref().map(|v| v.0);
        self.miss = search.found.is_none().then(|| (player, Instant::now()));
        search.found.map(|v| v.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_recognized_players_and_complete_tracks() {
        for (app, caption) in [
            ("audio:CloudMusic", "歌名 - 歌手"),
            ("QQMusic.exe", "歌名 - 歌手 - QQ音乐"),
            ("KuGou.exe", "歌手 - 歌名 - 酷狗音乐 "),
            ("SpotifyAB.SpotifyMusic_123!Spotify", "歌手 - 歌名"),
            ("KwMusic", "酷我音乐 - 歌名 - 歌手"),
        ] {
            assert_eq!(
                player(app).unwrap().parse(caption),
                Some(("歌名".into(), "歌手".into()))
            );
        }
        for caption in [
            "网易云音乐",
            "歌单 - 网易云音乐",
            "网易云音乐 - 首页",
            "https://example.org - 歌手",
        ] {
            assert!(player("cloudmusic").unwrap().parse(caption).is_none());
        }
        for app in ["audio:chrome", "audio:other", "notcloudmusic.exe", "msedge"] {
            assert!(player(app).is_none());
        }
    }
}
