use std::time::{SystemTime, UNIX_EPOCH};

use windows::Foundation::IAsyncOperation;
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
pub struct MediaController;

impl MediaController {
    pub fn new() -> Self {
        Self
    }

    /// Waits for SMTC on a background apartment; call from a service worker.
    pub fn poll_state(&self, priority: &[String]) -> Option<MediaState> {
        crate::on_winrt(|| {
            let (session, properties) = selected_session(priority)?;
            let mut state = MediaState {
                app_id: app_id(&session),
                ..MediaState::default()
            };
            if let Some(properties) = properties {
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
                if state.playing
                    && (state.duration_s > 0.0 || state.position_s > 0.0)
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
            Some(state)
        })?
    }

    pub fn play_pause(&self, priority: &[String]) -> bool {
        control(priority, Session::TryTogglePlayPauseAsync)
    }

    pub fn next(&self, priority: &[String]) -> bool {
        control(priority, Session::TrySkipNextAsync)
    }

    pub fn prev(&self, priority: &[String]) -> bool {
        control(priority, Session::TrySkipPreviousAsync)
    }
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
