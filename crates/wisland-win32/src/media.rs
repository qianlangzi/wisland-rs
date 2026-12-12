use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::kugou;
use windows::Foundation::IAsyncOperation;
use windows::Storage::Streams::DataReader;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE,
    VK_MEDIA_PREV_TRACK, VIRTUAL_KEY, keybd_event,
};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaState {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub app_id: String,
    pub playing: bool,
    pub position_s: f64,
    pub duration_s: f64,
    pub position_known: bool,
    pub sampled_at: Option<Instant>,
    pub can_seek: bool,
    pub cover: Option<Arc<[u8]>>,
    pub can_play_pause: bool,
    pub can_next: bool,
    pub can_prev: bool,
}

/// Selects a playing or titled session that matches a configured app substring.
/// Playing sessions win first, then priority order, then enumeration order.
pub fn select_session_index(
    sessions: &[(String, bool, bool)],
    priority: &[String],
) -> Option<usize> {
    let priority: Vec<_> = priority.iter().map(|app| app.to_lowercase()).collect();
    sessions
        .iter()
        .enumerate()
        .filter_map(|(index, (app, playing, has_title))| {
            if !playing && !has_title {
                return None;
            }
            let app = app.to_lowercase();
            let rank = priority
                .iter()
                .position(|part| !part.is_empty() && app.contains(part))?;
            Some((!playing, rank, index))
        })
        .min()
        .map(|(_, _, index)| index)
}

#[derive(Default)]
pub struct MediaController {
    cover: Mutex<CoverCache>,
    // Release UIA references before uninitializing this worker's apartment.
    timeline: std::cell::RefCell<kugou::Timeline>,
    apartment: std::cell::OnceCell<Option<Apartment>>,
}

#[derive(Default)]
struct CoverCache {
    track: [String; 4],
    retry_at: Option<Instant>,
    bytes: Option<Arc<[u8]>>,
}

impl CoverCache {
    fn update(&mut self, state: &MediaState, properties: Option<&Properties>) -> Option<Arc<[u8]>> {
        let track = [&state.app_id, &state.title, &state.artist, &state.album];
        if self.track.iter().zip(track).any(|(a, b)| a != b) {
            self.track = track.map(String::clone);
            self.retry_at = None;
            self.bytes = None;
        }
        if !state.title.is_empty() && self.retry_at.is_none_or(|at| Instant::now() >= at) {
            if let Some(bytes) = properties.and_then(read_cover)
                && self.bytes.as_deref() != Some(bytes.as_ref())
            {
                self.bytes = Some(bytes);
            }
            // Some players publish the previous thumbnail before updating it asynchronously.
            self.retry_at = Some(
                Instant::now()
                    + if self.bytes.is_some() {
                        Duration::from_secs(3)
                    } else {
                        Duration::from_millis(600)
                    },
            );
        }
        self.bytes.clone()
    }
}

fn read_cover(properties: &Properties) -> Option<Arc<[u8]>> {
    let stream = properties.Thumbnail().ok()?.OpenReadAsync().ok()?.get().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > 20 * 1024 * 1024 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    let loaded = reader.LoadAsync(size as u32).ok()?.get().ok()? as usize;
    if loaded != size as usize {
        return None;
    }
    let mut bytes = vec![0; loaded];
    reader.ReadBytes(&mut bytes).ok()?;
    Some(bytes.into())
}

impl MediaController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Waits for SMTC on a background apartment; call from a service worker.
    pub fn poll_state(&self, priority: &[String]) -> Option<MediaState> {
        use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
        crate::ensure_winrt_mta();
        if self
            .apartment
            .get_or_init(|| {
                unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
                    .ok()
                    .map(|_| Apartment(Default::default()))
            })
            .is_none()
        {
            let cache = &self.cover;
            return crate::on_winrt(|| {
                Self::sample(priority, cache, &mut kugou::Timeline::default())
            })?;
        }
        Self::sample(priority, &self.cover, &mut self.timeline.borrow_mut())
    }

    fn sample(
        priority: &[String],
        cover_cache: &Mutex<CoverCache>,
        native: &mut kugou::Timeline,
    ) -> Option<MediaState> {
        let (session, properties) = selected_session(priority)?;
        let mut state = MediaState {
            app_id: app_id(&session),
            ..MediaState::default()
        };
        if let Some(properties) = &properties {
            state.title = properties.Title().unwrap_or_default().to_string_lossy();
            state.artist = properties.Artist().unwrap_or_default().to_string_lossy();
            state.album = properties
                .AlbumTitle()
                .unwrap_or_default()
                .to_string_lossy();
        }
        if let Ok(info) = session.GetPlaybackInfo() {
            state.playing = info.PlaybackStatus() == Ok(PlaybackStatus::Playing);
            if let Ok(controls) = info.Controls() {
                state.can_play_pause = controls.IsPlayPauseToggleEnabled().unwrap_or(false);
                state.can_seek = controls.IsPlaybackPositionEnabled().unwrap_or(false);
                state.can_next = controls.IsNextEnabled().unwrap_or(false);
                state.can_prev = controls.IsPreviousEnabled().unwrap_or(false);
            }
        }
        if let Ok(timeline) = session.GetTimelineProperties() {
            let seconds = |ticks: i64| ticks as f64 / 1e7;
            let start = seconds(timeline.StartTime().unwrap_or_default().Duration);
            let end = timeline
                .EndTime()
                .map(|time| seconds(time.Duration))
                .unwrap_or(start);
            let position = timeline
                .Position()
                .map(|time| seconds(time.Duration))
                .unwrap_or(start);
            state.duration_s = (end - start).max(0.0);
            state.position_s = (position - start).max(0.0);
            state.position_known = state.duration_s > 0.0 || state.position_s > 0.0;
            if state.playing
                && state.position_known
                && let Ok(updated) = timeline.LastUpdatedTime()
                && updated.UniversalTime > 0
                && let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH)
            {
                let age = now.as_secs_f64() + 11_644_473_600.0 - seconds(updated.UniversalTime);
                if age > 0.0 && age < 6.0 * 3600.0 {
                    state.position_s += age;
                }
            }
            if state.duration_s > 0.0 {
                state.position_s = state.position_s.min(state.duration_s);
            }
        }
        if kugou::matches(&state.app_id)
            && let Some((position, duration, seekable)) = native.sample()
        {
            state.position_s = position;
            state.duration_s = duration;
            state.position_known = true;
            state.can_seek |= seekable;
        }
        state.sampled_at = Some(Instant::now());
        state.can_seek &= state.duration_s > 0.0;
        if let Ok(mut cover) = cover_cache.lock() {
            state.cover = cover.update(&state, properties.as_ref());
        }
        Some(state)
    }

    pub fn play_pause(&self, priority: &[String]) -> bool {
        control(priority, Session::TryTogglePlayPauseAsync)
    }

    pub fn play_pause_for(&self, priority: &[String], app: &str, title: &str) -> bool {
        control_for(priority, app, title, Session::TryTogglePlayPauseAsync, VK_MEDIA_PLAY_PAUSE)
    }

    pub fn skip_for(&self, priority: &[String], app: &str, title: &str, next: bool) -> bool {
        if next {
            control_for(priority, app, title, Session::TrySkipNextAsync, VK_MEDIA_NEXT_TRACK)
        } else {
            control_for(priority, app, title, Session::TrySkipPreviousAsync, VK_MEDIA_PREV_TRACK)
        }
    }

    pub fn seek(&self, priority: &[String], app: &str, title: &str, ratio: f64) -> bool {
        crate::on_winrt(|| {
            let (session, props) = selected_session(priority)?;
            if !matches_track(&session, props.as_ref(), app, title) {
                return Some(false);
            }
            let ratio = ratio.clamp(0.0, 1.0);
            if session.GetPlaybackInfo().and_then(|info| info.Controls())
                .and_then(|controls| controls.IsPlaybackPositionEnabled()).unwrap_or(false)
                && let Ok(timeline) = session.GetTimelineProperties()
                && let (Ok(start), Ok(end)) = (timeline.StartTime(), timeline.EndTime())
                && end.Duration > start.Duration
            {
                let position = start.Duration
                    + (end.Duration.saturating_sub(start.Duration) as f64 * ratio) as i64;
                return session.TryChangePlaybackPositionAsync(position).ok()?.get().ok();
            }
            Some(kugou::matches(app) && kugou::seek(ratio))
        })
        .flatten()
        .unwrap_or(false)
    }

    pub fn next(&self, priority: &[String]) -> bool {
        control(priority, Session::TrySkipNextAsync)
    }

    pub fn prev(&self, priority: &[String]) -> bool {
        control(priority, Session::TrySkipPreviousAsync)
    }
}

fn matches_track(session: &Session, props: Option<&Properties>, app: &str, title: &str) -> bool {
    !app.is_empty() && app_id(session) == app
        && props.and_then(|p| p.Title().ok()).unwrap_or_default().to_string_lossy() == title
}

fn control_for(
    priority: &[String],
    app: &str,
    title: &str,
    action: fn(&Session) -> windows::core::Result<IAsyncOperation<bool>>,
    key: VIRTUAL_KEY,
) -> bool {
    crate::on_winrt(|| {
        if let Some((session, props)) = selected_session(priority) {
            return matches_track(&session, props.as_ref(), app, title)
                && action(&session).and_then(|operation| operation.get()).unwrap_or(false);
        }
        if !app.is_empty() {
            return false;
        }
        unsafe {
            keybd_event(key.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
            keybd_event(key.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        }
        true
    }).unwrap_or(false)
}

fn control(
    priority: &[String],
    action: fn(&Session) -> windows::core::Result<IAsyncOperation<bool>>,
) -> bool {
    crate::on_winrt(|| {
        let (session, _) = selected_session(priority)?;
        action(&session).ok()?.get().ok()
    })
    .flatten()
    .unwrap_or(false)
}

struct Apartment(std::marker::PhantomData<std::rc::Rc<()>>);
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { windows::Win32::System::WinRT::RoUninitialize() }
    }
}
fn app_id(session: &Session) -> String {
    session
        .SourceAppUserModelId()
        .unwrap_or_default()
        .to_string_lossy()
}

fn properties(session: &Session) -> Option<Properties> {
    session.TryGetMediaPropertiesAsync().ok()?.get().ok()
}

fn selected_session(priority: &[String]) -> Option<(Session, Option<Properties>)> {
    let manager = Manager::RequestAsync().ok()?.get().ok()?;
    if !priority.is_empty()
        && let Ok(sessions) = manager.GetSessions()
    {
        let priority_lower: Vec<_> = priority.iter().map(|part| part.to_lowercase()).collect();
        let mut candidates = Vec::new();
        let mut metadata = Vec::new();
        for index in 0..sessions.Size().unwrap_or(0) {
            let Ok(session) = sessions.GetAt(index) else {
                continue;
            };
            let app = app_id(&session);
            let app_lower = app.to_lowercase();
            if !priority_lower
                .iter()
                .any(|part| !part.is_empty() && app_lower.contains(part))
            {
                continue;
            }
            let playing = session
                .GetPlaybackInfo()
                .and_then(|info| info.PlaybackStatus())
                == Ok(PlaybackStatus::Playing);
            let props = if playing { None } else { properties(&session) };
            let has_title = props
                .as_ref()
                .and_then(|props| props.Title().ok())
                .is_some_and(|title| !title.is_empty());
            metadata.push((app, playing, has_title));
            candidates.push((session, props));
        }
        if let Some(index) = select_session_index(&metadata, priority) {
            let (session, props) = candidates.swap_remove(index);
            let props = props.or_else(|| properties(&session));
            return Some((session, props));
        }
    }
    let current = manager.GetCurrentSession().ok()?;
    let props = properties(&current);
    Some((current, props))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playing_first_then_case_insensitive_substring_priority() {
        let mut sessions = [
            ("Package.Spotify!App".into(), false, true),
            ("browser.exe".into(), true, true),
            ("Player.VLC".into(), true, false),
        ];
        let priority = ["spotify".into(), "VLC".into(), "BROWSER".into()];
        assert_eq!(select_session_index(&sessions, &priority), Some(2));
        sessions[0].1 = true;
        assert_eq!(select_session_index(&sessions, &priority), Some(0));
    }

    #[test]
    fn ignores_idle_and_unmatched_sessions_and_keeps_stable_ties() {
        let sessions = [
            ("player.idle".into(), false, false),
            ("unmatched".into(), true, true),
            ("player.first".into(), false, true),
            ("player.second".into(), false, true),
        ];
        assert_eq!(select_session_index(&sessions, &["player".into()]), Some(2));
        assert_eq!(select_session_index(&sessions, &["idle".into()]), None);
        assert_eq!(select_session_index(&sessions, &[]), None);
        assert_eq!(select_session_index(&[], &["player".into()]), None);
    }
}
