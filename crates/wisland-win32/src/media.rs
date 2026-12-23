use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Foundation::{EventRegistrationToken, TypedEventHandler};

use crate::kugou;
mod caption;
mod cloud;

struct PlaybackWatch {
    session: Session,
    playback: EventRegistrationToken,
    metadata: Option<EventRegistrationToken>,
}

impl Drop for PlaybackWatch {
    fn drop(&mut self) {
        let _ = self.session.RemovePlaybackInfoChanged(self.playback);
        if let Some(token) = self.metadata {
            let _ = self.session.RemoveMediaPropertiesChanged(token);
        }
    }
}

struct ManagerWatch {
    manager: Manager,
    sessions: EventRegistrationToken,
    current: Option<EventRegistrationToken>,
    changed: Arc<AtomicBool>,
}

impl ManagerWatch {
    fn new(manager: &Manager, wake: impl Fn() + Send + Clone + 'static) -> Option<Self> {
        let changed = Arc::new(AtomicBool::new(true));
        let signal = {
            let changed = changed.clone();
            move || {
                changed.store(true, Ordering::Release);
                wake();
                Ok(())
            }
        };
        let list = signal.clone();
        let sessions = manager
            .SessionsChanged(&TypedEventHandler::new(move |_, _| list()))
            .ok()?;
        let current = manager
            .CurrentSessionChanged(&TypedEventHandler::new(move |_, _| signal()))
            .ok();
        Some(Self {
            manager: manager.clone(),
            sessions,
            current,
            changed,
        })
    }
}

impl Drop for ManagerWatch {
    fn drop(&mut self) {
        let _ = self.manager.RemoveSessionsChanged(self.sessions);
        if let Some(token) = self.current {
            let _ = self.manager.RemoveCurrentSessionChanged(token);
        }
    }
}
use std::cell::RefCell;
use windows::Foundation::IAsyncOperation;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Storage::Streams::DataReader;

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
    pub video: bool,
}

impl MediaState {
    pub fn is_music_player(&self) -> bool {
        caption::player(&self.app_id).is_some()
    }

    fn missing_title(&self) -> bool {
        self.title.trim().is_empty()
            || (self.artist.is_empty()
                && caption::player(&self.app_id)
                    .is_some_and(|p| self.title.trim().eq_ignore_ascii_case(p.label)))
    }

    pub fn supports_lyrics(&self) -> bool {
        if self.video
            || self.missing_title()
            || (self.app_id.starts_with("audio:")
                && (!self.is_music_player() || self.artist.is_empty()))
        {
            return false;
        }
        let app = self.app_id.to_lowercase();
        let title = self.title.to_lowercase();
        !["douyin", "bilibili", "抖音", "哔哩哔哩"]
            .iter()
            .any(|s| app.contains(s) || title.contains(s))
    }

    fn fill_from_caption(&mut self, captions: &mut caption::Captions) {
        if self.video || (!self.artist.is_empty() && !self.missing_title()) {
            return;
        }
        if let Some((title, artist)) = captions.track(&self.app_id)
            && (self.missing_title() || title == self.title)
            && (self.artist.is_empty() || artist == self.artist)
        {
            self.title = title;
            self.artist = artist;
        }
    }
}

fn source_label(app: &str) -> String {
    if let Some(player) = caption::player(app) {
        return player.label.into();
    }
    let id = app.to_lowercase();
    for (key, label) in [
        ("douyin", "抖音"),
        ("bilibili", "哔哩哔哩"),
        ("chrome", "Google Chrome"),
        ("msedge", "Microsoft Edge"),
        ("firefox", "Firefox"),
        ("kugou", "酷狗音乐"),
        ("cloudmusic", "网易云音乐"),
    ] {
        if id.contains(key) {
            return label.into();
        }
    }
    app.strip_suffix(".exe").unwrap_or(app).to_owned()
}

fn process_matches_smtc(process: &str, smtc_app_id: &str) -> bool {
    if let Some(player) = caption::player(process)
        && Some(player) == caption::player(smtc_app_id)
    {
        return true;
    }
    let proc_norm = process.trim().to_ascii_lowercase();
    let proc_stem = proc_norm.strip_suffix(".exe").unwrap_or(&proc_norm);
    let app_norm = smtc_app_id.trim().to_ascii_lowercase();
    let app_stem = app_norm.strip_suffix(".exe").unwrap_or(&app_norm);
    if proc_stem.is_empty() || app_stem.is_empty() {
        return false;
    }
    app_norm.contains(proc_stem) || proc_stem.contains(app_stem)
}

#[derive(Default)]
struct OutputActivity {
    last: Option<(String, Instant)>,
    candidate: Option<(String, Instant)>,
    track: Option<MediaState>,
}
impl OutputActivity {
    fn remember(&mut self, active: &MediaState) {
        self.track = active.supports_lyrics().then(|| active.clone());
    }

    fn paused(
        &mut self,
        read: impl FnOnce(&str) -> Option<(String, String)>,
    ) -> Option<MediaState> {
        let mut track = self.track.take()?;
        let (title, artist) = read(&track.app_id)?;
        if track.title != title || track.artist != artist {
            return None;
        }
        track.playing = false;
        track.sampled_at = Some(Instant::now());
        self.track = Some(track.clone());
        Some(track)
    }

    fn update(&mut self, name: Option<String>, now: Instant) -> Option<MediaState> {
        if let Some(name) = name {
            if self.last.as_ref().is_some_and(|(old, _)| old == &name)
                || self.candidate.as_ref().is_some_and(|(old, at)| {
                    old == &name && now.duration_since(*at) <= Duration::from_millis(900)
                })
            {
                self.last = Some((name, now));
                self.candidate = None;
            } else {
                self.candidate = Some((name, now));
            }
        }
        let (app, stamp) = self.last.as_ref()?;
        if now.duration_since(*stamp) > Duration::from_millis(1350) {
            self.last = None;
            return None;
        }
        Some(MediaState {
            app_id: format!("audio:{app}"),
            title: source_label(app),
            playing: true,
            ..Default::default()
        })
    }
}

/// Priority ranks sessions, it never excludes players outside the preference list.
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
                .position(|part| !part.is_empty() && app.contains(part))
                .unwrap_or(priority.len());
            Some((!playing, rank, index))
        })
        .min()
        .map(|(_, _, index)| index)
}

#[derive(Default)]
struct SessionManager {
    cached: Option<Manager>,
    retry_at: Option<Instant>,
    watch: Option<ManagerWatch>,
    empty_until: Option<Instant>,
}

impl SessionManager {
    fn acquire(
        &mut self,
        now: Instant,
        request: impl FnOnce() -> Option<Manager>,
    ) -> Option<Manager> {
        if let Some(manager) = self.cached.take() {
            return Some(manager);
        }
        if self.retry_at.is_some_and(|deadline| now < deadline) {
            return None;
        }
        let manager = request();
        self.retry_at = manager
            .is_none()
            .then(|| Instant::now() + Duration::from_secs(10));
        manager
    }
}

#[derive(Default)]
pub struct MediaController {
    cover: Mutex<CoverCache>,
    published: RefCell<Option<Session>>,
    watch: RefCell<Option<PlaybackWatch>>,
    cloud: RefCell<Option<cloud::CloudPlayback>>,
    manager: RefCell<SessionManager>,
    output: RefCell<OutputActivity>,
    captions: RefCell<caption::Captions>,
    last_reconnect: std::cell::Cell<Option<Instant>>,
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
        if properties.is_some() && self.retry_at.is_none_or(|at| Instant::now() >= at) {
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
    let stream = properties
        .Thumbnail()
        .ok()?
        .OpenReadAsync()
        .ok()?
        .get()
        .ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > 20 * 1024 * 1024 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    let loaded = reader.LoadAsync(size as u32).ok()?.get().ok()? as usize;
    if loaded != size as usize {
        return None;
    }
    // Allocate the shared slice once. Large covers previously occupied both
    // a Vec and an Arc allocation during every metadata refresh.
    // SAFETY: all-zero bytes are valid u8 values.
    let mut bytes = unsafe { Arc::<[u8]>::new_zeroed_slice(loaded).assume_init() };
    reader.ReadBytes(Arc::get_mut(&mut bytes)?).ok()?;
    Some(bytes)
}

impl MediaController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Waits for SMTC on a background apartment; call from a service worker.
    pub fn poll_state(&self, priority: &[String]) -> Option<MediaState> {
        self.poll_for_display(priority, true)
    }

    /// Keep playback detection live when the island is hidden or minimized.
    /// Only the media and Home views need the native KuGou progress slider.
    pub fn poll_for_display(&self, priority: &[String], need_timeline: bool) -> Option<MediaState> {
        use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
        crate::ensure_winrt_mta();
        let selected = if self
            .apartment
            .get_or_init(|| {
                unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
                    .ok()
                    .map(|_| Apartment(Default::default()))
            })
            .is_none()
        {
            let cache = &self.cover;
            let mut manager = self.manager.take();
            let result = crate::on_winrt(|| {
                Self::sample(
                    priority,
                    cache,
                    &mut kugou::Timeline::default(),
                    &mut caption::Captions::default(),
                    None,
                    &mut manager,
                    need_timeline,
                )
            })
            .flatten();
            self.manager.replace(manager);
            result
        } else {
            Self::sample(
                priority,
                &self.cover,
                &mut self.timeline.borrow_mut(),
                &mut self.captions.borrow_mut(),
                self.published.borrow().as_ref(),
                &mut self.manager.borrow_mut(),
                need_timeline,
            )
        };
        let mut selected = selected;
        if let Some((session, state)) = selected.as_mut()
            && state.app_id.eq_ignore_ascii_case("cloudmusic.exe")
            && self.apartment.get().is_some_and(Option::is_some)
        {
            let mut cloud = self.cloud.borrow_mut();
            if self.published.borrow().as_ref() != Some(&*session) {
                *cloud = None;
            }
            state.playing = cloud
                .get_or_insert_with(Default::default)
                .sync(state.playing, Instant::now());
        } else {
            self.cloud.replace(None);
        }
        if selected.as_ref().is_some_and(|(_, state)| state.playing) {
            *self.output.borrow_mut() = OutputActivity::default();
        } else {
            let audible = crate::audio::audible_process().filter(|proc_name| {
                selected
                    .as_ref()
                    .is_none_or(|(_, state)| !process_matches_smtc(proc_name, &state.app_id))
            });
            let mut output = self.output.borrow_mut();
            if let Some(mut active) = output.update(audible, Instant::now()) {
                // A manager can keep returning an empty session list after an audio
                // service restart. Retry only while a real player is audible.
                if active.is_music_player()
                    && self
                        .last_reconnect
                        .get()
                        .is_none_or(|at| at.elapsed() >= Duration::from_secs(10))
                {
                    self.manager.borrow_mut().cached = None;
                    self.last_reconnect.set(Some(Instant::now()));
                }
                self.cloud.replace(None);
                self.published.replace(None);
                self.complete_output(&mut active, need_timeline);
                output.remember(&active);
                return Some(active);
            }
            // Silence alone cannot distinguish a closed player from a pause.
            // Keep the same track key only while the player still confirms it.
            if let Some(mut paused) = output.paused(|id| {
                let process = id.strip_prefix("audio:")?;
                if selected
                    .as_ref()
                    .is_some_and(|(_, s)| process_matches_smtc(process, &s.app_id))
                {
                    return None;
                }
                self.captions.borrow_mut().track(id)
            }) {
                self.cloud.replace(None);
                self.published.replace(None);
                // Freeze estimated clocks, but still read a native slider: the
                // user can seek while paused, including in the player's own UI.
                if need_timeline && kugou::matches(&paused.app_id) {
                    self.complete_output(&mut paused, true);
                    output.remember(&paused);
                }
                return Some(paused);
            }
        }
        let (session, state) = selected.unzip();
        self.published.replace(session);
        state
    }

    fn complete_output(&self, state: &mut MediaState, need_timeline: bool) {
        state.fill_from_caption(&mut self.captions.borrow_mut());
        if need_timeline
            && kugou::matches(&state.app_id)
            && self.apartment.get().is_some_and(Option::is_some)
            && let Some((position, duration, seekable)) =
                self.timeline.borrow_mut().sample(state.playing)
        {
            state.position_s = position;
            state.duration_s = duration;
            state.position_known = true;
            state.can_seek = seekable && duration > 0.;
        }
        state.sampled_at = Some(Instant::now());
    }

    /// Watch transitions even when there was no selected player at the last poll.
    pub fn watch_playback(&self, wake: impl Fn() + Send + Clone + 'static) {
        let mut source = self.manager.borrow_mut();
        if source.watch.as_ref().map(|w| &w.manager) != source.cached.as_ref() {
            source.empty_until = None;
            source.watch = source
                .cached
                .as_ref()
                .and_then(|m| ManagerWatch::new(m, wake.clone()));
        }
        let published = self.published.borrow();
        let mut watch = self.watch.borrow_mut();
        if watch.as_ref().map(|w| &w.session) == published.as_ref() {
            return;
        }
        *watch = None;
        if let Some(session) = published.as_ref() {
            let metadata_changed = wake.clone();
            let handler = TypedEventHandler::<Session, _>::new(move |_, _| {
                wake();
                Ok(())
            });
            if let Ok(token) = session.PlaybackInfoChanged(&handler) {
                let metadata = session
                    .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                        metadata_changed();
                        Ok(())
                    }))
                    .ok();
                *watch = Some(PlaybackWatch {
                    session: session.clone(),
                    playback: token,
                    metadata,
                });
            }
        }
    }

    pub fn monitoring_cloud_music(&self) -> bool {
        self.cloud.borrow().as_ref().is_some_and(|c| c.monitoring())
    }

    pub fn cloud_music_changed(&self, playing: bool) -> bool {
        self.cloud
            .borrow_mut()
            .as_mut()
            .is_some_and(|c| c.sample(Instant::now()) != playing)
    }

    fn sample(
        priority: &[String],
        cover_cache: &Mutex<CoverCache>,
        native: &mut kugou::Timeline,
        captions: &mut caption::Captions,
        previous: Option<&Session>,
        manager: &mut SessionManager,
        need_timeline: bool,
    ) -> Option<(Session, MediaState)> {
        let (session, properties) = selected_session(priority, previous, manager, captions)?;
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
            state.video = info
                .PlaybackType()
                .and_then(|t| t.Value())
                .is_ok_and(|t| t == windows::Media::MediaPlaybackType::Video);
            state.playing = info.PlaybackStatus() == Ok(PlaybackStatus::Playing);
            if let Ok(controls) = info.Controls() {
                state.can_play_pause = controls.IsPlayPauseToggleEnabled().unwrap_or(false)
                    || if state.playing {
                        controls.IsPauseEnabled()
                    } else {
                        controls.IsPlayEnabled()
                    }
                    .unwrap_or(false);
                state.can_seek = controls.IsPlaybackPositionEnabled().unwrap_or(false);
                state.can_next = controls.IsNextEnabled().unwrap_or(false);
                state.can_prev = controls.IsPreviousEnabled().unwrap_or(false);
            }
        }
        // Resolve partial sessions before indexing thumbnails by track.
        state.fill_from_caption(captions);
        if state.title.trim().is_empty() && state.playing {
            state.title = source_label(&state.app_id);
            state.video = true;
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
        if need_timeline
            && kugou::matches(&state.app_id)
            && !(state.position_known && state.can_seek && state.duration_s > 0.)
            && let Some((position, duration, seekable)) = native.sample(state.playing)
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
        Some((session, state))
    }

    pub fn play_pause(&self, priority: &[String]) -> bool {
        control(priority, Session::TryTogglePlayPauseAsync)
    }

    fn target(&self, app: &str, title: &str) -> Option<Session> {
        let session = self.published.borrow().clone()?;
        if app.is_empty() || app_id(&session) != app {
            return None;
        }
        let props = properties(&session)?;
        let mut actual = MediaState {
            app_id: app.to_owned(),
            title: props.Title().ok()?.to_string_lossy(),
            artist: props.Artist().unwrap_or_default().to_string_lossy(),
            ..Default::default()
        };
        if actual.missing_title() {
            actual.fill_from_caption(&mut self.captions.borrow_mut());
            if actual.title.trim().is_empty() {
                actual.title = source_label(app);
            }
        }
        (actual.title == title).then_some(session)
    }

    pub fn play_pause_for(&self, _priority: &[String], app: &str, title: &str) -> bool {
        let Some(session) = self.target(app, title) else {
            return false;
        };
        let Ok(info) = session.GetPlaybackInfo() else {
            return false;
        };
        let Ok(status) = info.PlaybackStatus() else {
            return false;
        };
        Self::set_playing(&session, &info, status != PlaybackStatus::Playing)
    }

    pub fn set_playing_for(&self, app: &str, title: &str, desired: bool) -> bool {
        let Some(session) = self.target(app, title) else {
            return false;
        };
        let Ok(info) = session.GetPlaybackInfo() else {
            return false;
        };
        let is_cloud = app.eq_ignore_ascii_case("cloudmusic.exe");
        let now = Instant::now();
        if info
            .PlaybackStatus()
            .is_ok_and(|current| (current == PlaybackStatus::Playing) == desired)
        {
            // CloudMusic can still advertise the previous status for seconds after a transition.
            // Fall back to toggle only when we recently sent the opposite command or the stream
            // monitor observes the opposite state, avoiding accidental resume when already paused.
            if is_cloud
                && self
                    .cloud
                    .borrow_mut()
                    .as_mut()
                    .is_some_and(|c| c.should_toggle_when_reported_matches(desired, now))
            {
                let ok = info
                    .Controls()
                    .and_then(|c| c.IsPlayPauseToggleEnabled())
                    .unwrap_or(false)
                    && session
                        .TryTogglePlayPauseAsync()
                        .and_then(|op| op.get())
                        .unwrap_or(false);
                if ok && let Some(c) = self.cloud.borrow_mut().as_mut() {
                    c.record_command(desired, now);
                }
                return ok;
            }
            return true;
        }
        let ok = Self::set_playing(&session, &info, desired);
        if ok
            && is_cloud
            && let Some(c) = self.cloud.borrow_mut().as_mut()
        {
            c.record_command(desired, now);
        }
        ok
    }

    fn set_playing(
        session: &Session,
        info: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackInfo,
        desired: bool,
    ) -> bool {
        let Ok(controls) = info.Controls() else {
            return false;
        };
        let direct = if desired {
            controls.IsPlayEnabled()
        } else {
            controls.IsPauseEnabled()
        }
        .unwrap_or(false);
        if direct {
            let op = if desired {
                session.TryPlayAsync()
            } else {
                session.TryPauseAsync()
            };
            if op.and_then(|o| o.get()).unwrap_or(false) {
                return true;
            }
        }
        controls.IsPlayPauseToggleEnabled().unwrap_or(false)
            && session
                .TryTogglePlayPauseAsync()
                .and_then(|o| o.get())
                .unwrap_or(false)
    }

    pub fn skip_for(&self, _priority: &[String], app: &str, title: &str, next: bool) -> bool {
        let Some(session) = self.target(app, title) else {
            return false;
        };
        let op = if next {
            session.TrySkipNextAsync()
        } else {
            session.TrySkipPreviousAsync()
        };
        op.and_then(|o| o.get()).unwrap_or(false)
    }

    pub fn seek(&self, _priority: &[String], app: &str, title: &str, ratio: f64) -> bool {
        if !ratio.is_finite() {
            return false;
        }
        let ratio = ratio.clamp(0.0, 1.0);
        if app.starts_with("audio:") {
            if !app.eq_ignore_ascii_case("audio:kugou") || self.published.borrow().is_some() {
                return false;
            }
            let output = self.output.borrow();
            let current = self.captions.borrow_mut().track(app);
            let valid = match (&output.track, current) {
                (Some(track), Some((song, artist))) => {
                    track.can_seek
                        && track.app_id == app
                        && song == title
                        && track.title == title
                        && track.artist == artist
                }
                (None, None) => output.last.as_ref().is_some_and(|(name, _)| {
                    name.eq_ignore_ascii_case("kugou") && title == source_label(name)
                }),
                _ => false,
            };
            return valid && self.timeline.borrow_mut().seek(ratio);
        }
        let Some(session) = self.target(app, title) else {
            return false;
        };
        let native = crate::on_winrt(|| {
            if session
                .GetPlaybackInfo()
                .and_then(|info| info.Controls())
                .and_then(|controls| controls.IsPlaybackPositionEnabled())
                .unwrap_or(false)
                && let Ok(timeline) = session.GetTimelineProperties()
                && let (Ok(start), Ok(end)) = (timeline.StartTime(), timeline.EndTime())
                && end.Duration > start.Duration
            {
                let position = start.Duration
                    + (end.Duration.saturating_sub(start.Duration) as f64 * ratio) as i64;
                return session
                    .TryChangePlaybackPositionAsync(position)
                    .ok()?
                    .get()
                    .ok();
            }
            None
        })
        .flatten()
        .unwrap_or(false);
        native
            || (kugou::matches(app)
                && self.apartment.get().is_some_and(Option::is_some)
                && self.timeline.borrow_mut().seek(ratio))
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
        let (session, _) = selected_session(
            priority,
            None,
            &mut SessionManager::default(),
            &mut caption::Captions::default(),
        )?;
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

fn selected_session(
    priority: &[String],
    previous: Option<&Session>,
    cached: &mut SessionManager,
    captions: &mut caption::Captions,
) -> Option<(Session, Option<Properties>)> {
    // Only a confirmed empty list can skip enumeration. The independent
    // WASAPI fallback still runs, as do the normal timeline polls for players.
    let now = Instant::now();
    if let Some(watch) = &cached.watch
        && cached.cached.as_ref() == Some(&watch.manager)
        && !watch.changed.swap(false, Ordering::AcqRel)
        && cached.empty_until.is_some_and(|at| now < at)
    {
        return None;
    }
    cached.empty_until = None;
    let manager = cached.acquire(now, || {
        Manager::RequestAsync().and_then(|op| op.get()).inspect_err(|err| {
            static WARNING: std::sync::Once = std::sync::Once::new();
            WARNING.call_once(|| {
                tracing::warn!(hresult = ?err.code(), "Windows media sessions unavailable, trying audio output");
            });
        }).ok()
    })?;
    let current = manager.GetCurrentSession().ok();
    let mut candidates = Vec::new();
    if let Ok(sessions) = manager.GetSessions()
        && let Ok(count) = sessions.Size()
    {
        if count == 0 && cached.watch.is_some() {
            cached.empty_until = Some(now + Duration::from_secs(2));
        }
        cached.cached = Some(manager);
        for i in 0..count {
            let Ok(session) = sessions.GetAt(i) else {
                continue;
            };
            let Ok(status) = session.GetPlaybackInfo().and_then(|p| p.PlaybackStatus()) else {
                continue;
            };
            if status == PlaybackStatus::Closed || status == PlaybackStatus::Stopped {
                continue;
            }
            let playing = status == PlaybackStatus::Playing;
            let props = if playing { None } else { properties(&session) };
            let app = app_id(&session);
            let titled = !playing
                && (props
                    .as_ref()
                    .and_then(|p| p.Title().ok())
                    .is_some_and(|s| !s.to_string_lossy().trim().is_empty())
                    || captions.track(&app).is_some());
            // Keep the just-paused session available for resume. Prefer the
            // system's current tab for otherwise tied browser sessions.
            let order = (
                !playing && previous != Some(&session),
                current.as_ref() != Some(&session),
            );
            candidates.push((order, (app, playing, titled), session, props));
        }
    }
    candidates.sort_by_key(|c| c.0);
    let metadata: Vec<_> = candidates.iter().map(|c| c.1.clone()).collect();
    if !metadata.iter().any(|c| c.1)
        && let Some(((_, _), (_, _, true), s, p)) = candidates.first()
        && Some(s) == previous
    {
        return Some((s.clone(), p.clone()));
    }
    if let Some(i) = select_session_index(&metadata, priority) {
        let (_, _, s, p) = candidates.swap_remove(i);
        let props = p.or_else(|| properties(&s));
        return Some((s, props));
    }
    let s = current?;
    let props = properties(&s);
    Some((s, props))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a KuGou desktop player with an active SMTC track"]
    fn kugou_caption_fallback_matches_live_session() {
        let media = MediaController::new();
        let native = media.poll_state(&["kugou".into()]).unwrap();
        assert!(kugou::matches(&native.app_id) && !native.title.is_empty());
        let mut output = MediaState {
            app_id: "audio:KuGou".into(),
            title: "酷狗音乐".into(),
            playing: true,
            ..Default::default()
        };
        media.complete_output(&mut output, true);
        assert!(output.supports_lyrics());
        // KuGou's caption lists collaborators while SMTC may report only the lead.
        assert!(output.title == native.title);
        assert!(
            output.artist == native.artist
                || output.artist.split('、').next() == Some(native.artist.as_str())
        );
        assert!(output.position_known && output.duration_s > 0.);
        let (_, _, seekable) = media.timeline.borrow_mut().sample(true).unwrap();
        assert_eq!(output.can_seek, seekable);
        assert!(!output.can_play_pause);
        media.published.replace(None);
        media.output.borrow_mut().remember(&output);
        let mut paused = media
            .output
            .borrow_mut()
            .paused(|id| media.captions.borrow_mut().track(id))
            .unwrap();
        paused.position_s = -1.;
        media.complete_output(&mut paused, true);
        assert!(
            !paused.playing && paused.position_s >= 0. && paused.position_s <= paused.duration_s
        );
        assert!(!media.seek(&[], &output.app_id, "unrelated track", 0.5));
        assert!(!media.seek(&[], &output.app_id, &output.title, f64::NAN));
    }

    #[test]
    fn identifies_video_apps_and_browser_sessions_without_sending_titles_to_lyrics() {
        for app in [
            "Douyin.exe",
            "Bilibili.Desktop",
            "Chrome",
            "MSEdge",
            "Firefox",
            "Other.Player",
        ] {
            let sessions = [("kugou".into(), false, true), (app.into(), true, true)];
            assert_eq!(
                select_session_index(&sessions, &["kugou".into(), "chrome".into()]),
                Some(1)
            );
            let video = MediaState {
                app_id: app.into(),
                title: "video".into(),
                video: true,
                ..Default::default()
            };
            assert!(!video.supports_lyrics());
        }
        let web = MediaState {
            app_id: "chrome".into(),
            title: "测试 - 哔哩哔哩".into(),
            ..Default::default()
        };
        assert!(!web.supports_lyrics());
    }

    #[test]
    fn failed_manager_requests_back_off_without_blocking_audio_polls() {
        let mut source = SessionManager::default();
        let now = Instant::now();
        assert!(source.acquire(now, || None).is_none());
        let retry = source.retry_at.unwrap();
        assert!(retry >= now + Duration::from_secs(10));
        for n in 1..40 {
            assert!(
                source
                    .acquire(now + Duration::from_millis(n * 250), || panic!("too soon"))
                    .is_none()
            );
        }
        let mut called = false;
        source.acquire(retry, || {
            called = true;
            None
        });
        assert!(called);
    }

    #[test]
    fn paused_smtc_player_is_not_hijacked_by_its_own_wasapi_tail() {
        assert!(process_matches_smtc("KuGou", "KuGou.exe"));
        assert!(process_matches_smtc("kugou.exe", "KuGouMusic"));
        assert!(process_matches_smtc("cloudmusic", "cloudmusic.exe"));
        assert!(!process_matches_smtc("douyin", "KuGou.exe"));
        assert!(!process_matches_smtc("KuGou", ""));
        assert!(!process_matches_smtc("", "KuGou.exe"));
    }

    #[test]
    fn silence_retains_only_the_same_confirmed_music_caption() {
        let t = Instant::now();
        let mut output = OutputActivity::default();
        let name = || Some("cloudmusic".into());
        let caption = || Some(("Song".to_owned(), "Artist".to_owned()));
        output.update(name(), t);
        let mut state = output
            .update(name(), t + Duration::from_millis(250))
            .unwrap();
        (state.title, state.artist) = caption().unwrap();
        state.duration_s = 238.;
        output.remember(&state);
        assert!(output.update(None, t + Duration::from_secs(2)).is_none());
        for _ in 0..3 {
            let frozen = output.paused(|_| caption()).unwrap();
            assert!(!frozen.playing && frozen.duration_s == 238. && frozen.title == state.title);
        }
        assert!(
            output
                .paused(|_| Some(("Next".into(), "Artist".into())))
                .is_none()
        );
        assert!(output.paused(|_| caption()).is_none());
        output.remember(&state);
        assert!(output.paused(|_| None).is_none());
        assert!(output.track.is_none());
    }

    #[test]
    fn output_only_sessions_have_no_transport_and_survive_brief_silence() {
        let mut tracker = OutputActivity::default();
        let t = Instant::now();
        assert!(tracker.update(Some("douyin".into()), t).is_none());
        let active = tracker
            .update(Some("douyin".into()), t + Duration::from_millis(210))
            .unwrap();
        assert_eq!(active.title, "抖音");
        assert!(active.playing && !active.can_play_pause && !active.supports_lyrics());
        assert!(tracker.update(None, t + Duration::from_secs(1)).is_some());
        assert!(tracker.update(None, t + Duration::from_secs(2)).is_none());
    }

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
    fn unlisted_playing_app_beats_paused_favorites_even_with_empty_priority() {
        let sessions = [
            ("player.idle".into(), false, false),
            ("unmatched".into(), true, true),
            ("player.first".into(), false, true),
            ("player.second".into(), false, true),
        ];
        assert_eq!(select_session_index(&sessions, &["player".into()]), Some(1));
        assert_eq!(select_session_index(&sessions, &["idle".into()]), Some(1));
        assert_eq!(select_session_index(&sessions, &[]), Some(1));
        assert_eq!(select_session_index(&[], &["player".into()]), None);
    }
}
