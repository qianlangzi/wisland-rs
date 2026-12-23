use std::path::Path;
use std::time::{Duration, Instant};

use chrono::{Local, Timelike};
use serde_json::{Value, json};
use wisland_core::config::Config;
use wisland_core::shape::PointF;
use wisland_core::spring::Spring;
use wisland_render::{LauncherTileView, PetFace, PetFitMode, PetMood};
use wisland_win32::{MediaState, expand_env_vars, launch_app};

const INTERACTIVE_MOODS: [PetMood; 7] = [
    PetMood::Happy,
    PetMood::Wink,
    PetMood::Love,
    PetMood::Star,
    PetMood::Shy,
    PetMood::Pout,
    PetMood::Squint,
];

#[derive(Clone, Copy, Default)]
pub struct PetInput {
    pub look_px: PointF,
    pub near: bool,
    pub pressed: bool,
    pub compact: bool,
    pub quiet: bool,
    pub audio_peak: f32,
}

pub struct PetController {
    pack: Option<PackCycle>,
    ex: Spring,
    ey: Spring,
    expression: Spring,
    tired: Spring,
    beat: Spring,
    tap_bounce: Spring,
    press: Spring,
    mood: PetMood,
    choices: [PetMood; INTERACTIVE_MOODS.len()],
    remaining: usize,
    next_idle: Instant,
    idle_until: Option<Instant>,
    near: bool,
    rng_state: u64,
    blink_at: Instant,
    last_attention: Instant,
    surprise_until: Option<Instant>,
    tap_hold_until: Option<Instant>,
    start: Instant,
}

struct PackCycle {
    frame: usize,
    frame_count: usize,
    generation: u64,
    fit: PetFitMode,
    since: Option<Instant>,
    interval: Duration,
}

impl PackCycle {
    fn advance(&mut self, now: Instant) {
        if self.frame_count > 1 {
            self.frame = (self.frame + 1) % self.frame_count;
        }
        self.since = Some(now);
    }
}

impl PetController {
    pub fn new(now: Instant) -> Self {
        Self {
            pack: None,
            ex: Spring::new(0.0, 140.0, 0.8, 0.01),
            ey: Spring::new(0.0, 140.0, 0.8, 0.01),
            expression: Spring::new(0.0, 200.0, 0.72, 0.003),
            tired: Spring::new(0.0, 60.0, 1.0, 0.003),
            beat: Spring::new(0.0, 260.0, 0.55, 0.005),
            tap_bounce: Spring::new(0.0, 320.0, 0.42, 0.005),
            press: Spring::new(0.0, 550.0, 0.72, 0.005),
            mood: PetMood::Idle,
            choices: INTERACTIVE_MOODS,
            remaining: 0,
            next_idle: now + Duration::from_secs(3),
            idle_until: None,
            near: false,
            rng_state: u64::from(Local::now().timestamp_subsec_nanos()),
            blink_at: now + Duration::from_millis(2400),
            last_attention: now,
            surprise_until: None,
            tap_hold_until: None,
            start: now,
        }
    }

    pub fn configure(&mut self, config: &Config) {
        let pack_id = config.get_str("island.pet_pack").unwrap_or("classic");
        let fit = PetFitMode::parse(config.get_str("island.pet_fit"));
        let cycle_s = config
            .get_u64("island.pet_cycle_s")
            .or_else(|| config.get_u64("island.gaze_cycle_s"))
            .unwrap_or(10)
            .min(600);
        let (frame_count, generation) = wisland_render::pet_pack::load_active_pack(pack_id);
        self.configure_loaded(frame_count, generation, fit, Duration::from_secs(cycle_s));
    }

    fn configure_loaded(
        &mut self,
        frame_count: usize,
        generation: u64,
        fit: PetFitMode,
        interval: Duration,
    ) {
        self.pack = (frame_count > 0).then(|| PackCycle {
            frame: self.pack.as_ref().map_or(0, |p| p.frame % frame_count),
            frame_count,
            generation,
            fit,
            since: None,
            interval,
        });
    }

    fn next_mood(&mut self) -> PetMood {
        self.rng_state = self
            .rng_state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        // Draw without replacement. At the start of a round the last pick
        // sits at index zero, so exclude it from the first draw.
        let start = usize::from(self.remaining == 0 && self.mood != PetMood::Idle);
        if self.remaining == 0 {
            self.remaining = self.choices.len();
        }
        let idx = start + ((self.rng_state >> 32) as usize) % (self.remaining - start);
        self.remaining -= 1;
        self.choices.swap(idx, self.remaining);
        self.choices[self.remaining]
    }

    pub fn tap(&mut self, now: Instant) {
        if let Some(pack) = &mut self.pack {
            pack.advance(now);
            return;
        }
        self.last_attention = now;
        self.surprise_until = None;
        self.idle_until = None;
        self.next_idle = now + Duration::from_secs(6);
        self.mood = self.next_mood();
        self.near = true;
        self.tap_hold_until = Some(now + Duration::from_millis(1600));
        self.tap_bounce.v += 10.0;
        self.expression.x = self.expression.x.min(0.25);
        self.expression.to(1.0, Some(220.0), Some(0.68));
    }

    pub fn surprise(&mut self, now: Instant) {
        self.last_attention = now;
        self.surprise_until = Some(now + Duration::from_millis(1400));
        self.tap_bounce.v += 5.0;
    }

    pub fn step(&mut self, now: Instant, dt: f32, input: PetInput) -> PetFace {
        let PetInput {
            look_px,
            near,
            pressed,
            compact,
            quiet,
            audio_peak,
        } = input;
        self.press
            .to(if pressed && !quiet { 1. } else { 0. }, None, None);
        self.press.step(dt);
        if let Some(pack) = &mut self.pack {
            let since = *pack.since.get_or_insert(now);
            if !pressed
                && pack.frame_count > 1
                && !pack.interval.is_zero()
                && now.saturating_duration_since(since) >= pack.interval
            {
                pack.advance(now);
            }
            // Smoothly limit travel even when the pointer is on another monitor.
            let (x, y) = (look_px.x / 270., look_px.y / 360.);
            let length = (1. + x * x + y * y).sqrt();
            self.ex.to(x / length, None, None);
            self.ey.to(y / length, None, None);
            self.ex.step(dt);
            self.ey.step(dt);
            return PetFace {
                pack_frame: Some(pack.frame),
                pack_generation: pack.generation,
                fit: pack.fit,
                look: (self.ex.x.clamp(-1., 1.), self.ey.x.clamp(-1., 1.)),
                press: self.press.x.clamp(0., 1.),
                ..PetFace::default()
            };
        }
        let scale = if compact { 1.0 } else { 2.3 };
        let holding_tap = self.tap_hold_until.is_some_and(|until| now < until);
        if near && !self.near {
            self.mood = self.next_mood();
            self.expression.snap(0.2);
        }
        self.near = near;
        if near {
            self.last_attention = now;
            self.next_idle = now + Duration::from_secs(5);
            self.idle_until = None;
        } else if compact && !quiet && !holding_tap && now >= self.next_idle {
            self.mood = self.next_mood();
            self.idle_until = Some(now + Duration::from_millis(2600));
            self.next_idle = now + Duration::from_secs(6);
        }

        let active_mood = if self.surprise_until.is_some_and(|until| now < until) {
            PetMood::Surprise
        } else if near
            || holding_tap
            || (compact && !quiet && self.idle_until.is_some_and(|until| now < until))
        {
            self.mood
        } else {
            PetMood::Idle
        };

        let elapsed = now.duration_since(self.start).as_secs_f32();
        let (mut tx, mut ty) = if !near && look_px.x.abs() > 420.0 * scale {
            (
                (elapsed * 0.55).sin() * 0.8 + (elapsed * 1.7).sin() * 0.15,
                (elapsed * 0.37).sin() * 0.35,
            )
        } else {
            (
                (look_px.x / (90.0 * scale)).clamp(-1.0, 1.0),
                (look_px.y / (60.0 * scale)).clamp(-1.0, 1.0),
            )
        };
        if active_mood == PetMood::Shy {
            tx = tx * 0.3 + 0.5;
            ty = 0.75;
        }

        self.ex.to(tx, None, None);
        self.ey.to(ty, None, None);
        self.expression.to(
            if active_mood == PetMood::Idle {
                0.0
            } else {
                1.0
            },
            None,
            None,
        );

        let hr = Local::now().hour();
        let sleep_delay = if (6..23).contains(&hr) { 60.0 } else { 15.0 };
        let is_tired = active_mood == PetMood::Idle
            && now.duration_since(self.last_attention).as_secs_f32() > sleep_delay;
        self.tired.to(if is_tired { 0.55 } else { 0.0 }, None, None);

        if !quiet && audio_peak > 0.05 {
            self.beat
                .to((audio_peak * 1.4).clamp(0.0, 1.0), Some(260.0), Some(0.55));
        } else {
            self.beat.to(0.0, Some(200.0), Some(0.7));
        }
        self.tap_bounce.to(0.0, Some(320.0), Some(0.42));

        self.ex.step(dt);
        self.ey.step(dt);
        self.expression.step(dt);
        self.tired.step(dt);
        self.beat.step(dt);
        self.tap_bounce.step(dt);

        let blink_dur = Duration::from_secs_f32(0.16 + 0.18 * self.tired.x.clamp(0.0, 1.0));
        if now >= self.blink_at + blink_dur {
            let jitter = ((elapsed * 12.9898).sin() * 0.5 + 0.5) * 3.2;
            let mult = if self.tired.x > 0.3 { 1.6 } else { 1.0 };
            self.blink_at = now + Duration::from_secs_f32((2.4 + jitter) * mult);
        }
        let allow_blink = matches!(
            active_mood,
            PetMood::Idle | PetMood::Pout | PetMood::Shy | PetMood::Star
        );
        let blink = if allow_blink && now >= self.blink_at && now < self.blink_at + blink_dur {
            let t = now.duration_since(self.blink_at).as_secs_f32() / blink_dur.as_secs_f32();
            (t * std::f32::consts::PI).sin()
        } else {
            0.0
        };

        let beat_amt = self.beat.x.clamp(0.0, 1.0);
        let bounce =
            (elapsed * 8.5).sin() * 1.4 * scale * beat_amt - self.tap_bounce.x * 2.2 * scale;
        let pulse = (elapsed * 7.0).sin();

        PetFace {
            pack_frame: None,
            pack_generation: 0,
            fit: PetFitMode::Stretch,
            mood: active_mood,
            expression: self.expression.x.clamp(0.0, 1.0),
            look: (self.ex.x.clamp(-1.0, 1.0), self.ey.x.clamp(-1.0, 1.0)),
            blink,
            tired: self.tired.x.clamp(0.0, 1.0),
            bounce: if quiet { 0. } else { bounce },
            pulse: if quiet { 0. } else { pulse },
            press: self.press.x.clamp(0., 1.),
        }
    }
}

#[derive(Default)]
pub struct PomodoroTimer {
    total_s: u32,
    remaining_s: f64,
    running: bool,
    is_break: bool,
    last_tick: Option<Instant>,
}

impl PomodoroTimer {
    pub fn start_seconds(&mut self, total_s: u32, is_break: bool, now: Instant) {
        let secs = total_s.clamp(1, 86_399);
        self.total_s = secs;
        self.remaining_s = secs as f64;
        self.running = true;
        self.is_break = is_break;
        self.last_tick = Some(now);
    }

    pub fn toggle_pause(&mut self, now: Instant) {
        if self.total_s == 0 {
            return;
        }
        if self.running {
            self.tick(now);
            self.running = false;
            self.last_tick = None;
        } else {
            self.running = true;
            self.last_tick = Some(now);
        }
    }

    pub fn reset(&mut self) {
        self.total_s = 0;
        self.remaining_s = 0.0;
        self.running = false;
        self.is_break = false;
        self.last_tick = None;
    }

    pub fn is_focus_running(&self) -> bool {
        self.running && !self.is_break && self.total_s > 0
    }

    /// Advances the timer; returns `Some(was_break)` on the tick it completes.
    pub fn tick(&mut self, now: Instant) -> Option<bool> {
        if !self.running || self.total_s == 0 {
            return None;
        }
        if let Some(prev) = self.last_tick {
            let dt = now.saturating_duration_since(prev).as_secs_f64();
            self.remaining_s = (self.remaining_s - dt).max(0.0);
        }
        self.last_tick = Some(now);
        if self.remaining_s <= 0.001 {
            let was_break = self.is_break;
            self.reset();
            return Some(was_break);
        }
        None
    }

    pub fn view(&self) -> Option<wisland_render::CompactTimerView> {
        if self.total_s == 0 {
            return None;
        }
        let remaining_s = self.remaining_s.ceil() as u32;
        let progress = (self.remaining_s / self.total_s as f64).clamp(0.0, 1.0) as f32;
        Some(wisland_render::CompactTimerView {
            remaining_s,
            progress,
            running: self.running,
            is_break: self.is_break,
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PlaybackRequest {
    pub at: Instant,
    pub playing: bool,
}

impl PlaybackRequest {
    /// Ignore samples already in flight at click time and give the player a bounded
    /// window to acknowledge. Never apply an old request to a different track.
    pub fn reconcile(
        pending: &mut Option<Self>,
        same_track: bool,
        sampled: Instant,
        reported: bool,
        cloud_music: bool,
    ) -> bool {
        let Some(request) = *pending else {
            return reported;
        };
        let grace = if cloud_music { 5000 } else { 900 };
        if same_track
            && (sampled < request.at
                || (reported != request.playing
                    && sampled.duration_since(request.at) < Duration::from_millis(grace)))
        {
            return request.playing;
        }
        *pending = None;
        reported
    }
}

pub struct MediaTimeline {
    position_s: f64,
    duration_s: f64,
    position_known: bool,
    estimated: bool,
    can_seek: bool,
    playing: bool,
    stamp: Instant,
    seek_at: Option<Instant>,
}

impl MediaTimeline {
    pub fn new(now: Instant) -> Self {
        Self {
            position_s: 0.0,
            duration_s: 0.0,
            position_known: false,
            estimated: false,
            can_seek: false,
            playing: false,
            stamp: now,
            seek_at: None,
        }
    }

    pub fn update(&mut self, media: &MediaState, now: Instant, changed: bool) {
        let sampled = media.sampled_at.unwrap_or(now);
        // A caption-only player has no absolute clock. Count from first
        // observation, freeze on pause and hand back to the real clock as
        // soon as Windows or the player supplies one.
        if !media.position_known
            && media.is_music_player()
            && media.supports_lyrics()
            && (media.playing || (!changed && self.position_known))
        {
            self.position_s = if changed {
                0.
            } else {
                self.current_position(sampled).unwrap_or(0.)
            };
            self.stamp = sampled;
            self.duration_s = media.duration_s.max(0.);
            self.position_known = true;
            self.estimated = true;
            self.can_seek = false;
            self.playing = media.playing;
            self.seek_at = None;
            return;
        }
        let mut pos = media.position_s.max(0.);
        if !changed
            && !self.estimated
            && let Some(old) = self.current_position(sampled)
        {
            let error = pos - old;
            if let Some(seek) = self.seek_at
                && (sampled < seek
                    || (now.saturating_duration_since(seek) < Duration::from_millis(650)
                        && error.abs() > 1.))
            {
                return;
            }
            // Native sliders report quantized positions. Keep the monotonic clock
            // running between ticks, but immediately follow a seek or a pause.
            if media.playing && self.playing && error.abs() < 0.45 {
                pos = old + error * 0.16;
            }
        }
        self.seek_at = None;
        self.position_s = pos;
        self.duration_s = media.duration_s.max(0.0);
        self.position_known = media.position_known;
        self.estimated = false;
        self.can_seek = media.can_seek && self.duration_s > 0.0;
        self.playing = media.playing && media.position_known;
        self.stamp = sampled;
    }

    pub fn set_playing(&mut self, playing: bool, now: Instant) {
        if let Some(pos) = self.current_position(now) {
            self.position_s = pos;
            self.stamp = now;
            self.playing = playing;
        }
    }

    pub fn optimistic_seek(&mut self, ratio: f64, now: Instant) {
        if self.duration_s > 0.0 {
            self.position_s = (ratio.clamp(0.0, 1.0) * self.duration_s).clamp(0.0, self.duration_s);
            self.position_known = true;
            self.seek_at = Some(now);
            self.stamp = now;
        }
    }

    pub fn current_position(&self, now: Instant) -> Option<f64> {
        if !self.position_known {
            return None;
        }
        let elapsed = if self.playing {
            now.duration_since(self.stamp).as_secs_f64()
        } else {
            0.0
        };
        let pos = self.position_s + elapsed;
        Some(if self.duration_s > 0.0 {
            pos.clamp(0.0, self.duration_s)
        } else {
            pos.max(0.0)
        })
    }

    pub fn estimated(&self) -> bool {
        self.estimated
    }

    pub fn supplement_duration(&mut self, seconds: f64) {
        if self.duration_s <= 0. && seconds.is_finite() && seconds > 0. {
            self.duration_s = seconds;
        }
    }

    pub fn duration(&self) -> f64 {
        self.duration_s
    }

    pub fn can_seek(&self) -> bool {
        self.can_seek
    }
}

pub fn extract_home_launchers(config: &Config) -> Vec<LauncherTileView> {
    config
        .get("launcher")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .enumerate()
                .filter_map(|(index, item)| {
                    let raw_path = item.get("path")?.as_str()?;
                    let path = expand_env_vars(raw_path);
                    let name = item
                        .get("name")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            Path::new(&path)
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("应用")
                                .to_owned()
                        });
                    let raw_icon = item.get("icon").and_then(|v| v.as_str()).unwrap_or("");
                    let icon = if raw_icon.starts_with("appx:") {
                        raw_icon.to_owned()
                    } else {
                        expand_env_vars(raw_icon)
                    };
                    Some(LauncherTileView {
                        index,
                        name,
                        path,
                        icon,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn launcher_icon_keys(tiles: &[LauncherTileView]) -> Vec<(String, String)> {
    tiles
        .iter()
        .map(|tile| (tile.path.clone(), tile.icon.clone()))
        .collect()
}

pub fn add_launcher_item(config: &mut Config, selected_path: &str) -> bool {
    let normalized = selected_path.trim().replace('\\', "/");
    if normalized.is_empty() {
        return false;
    }
    let mut items = config
        .get("launcher")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let lower = expand_env_vars(&normalized).to_ascii_lowercase();
    let exists = items.iter().any(|item| {
        item.get("path")
            .and_then(|v| v.as_str())
            .is_some_and(|p| expand_env_vars(p).replace('\\', "/").to_ascii_lowercase() == lower)
    });
    if exists {
        return false;
    }
    let name = Path::new(&normalized)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("应用")
        .to_owned();
    items.push(json!({ "name": name, "path": normalized }));
    config.set("launcher", Value::Array(items));
    true
}

pub fn rename_launcher_item(config: &mut Config, index: usize, new_name: &str) -> bool {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut items = config
        .get("launcher")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let Some(obj) = items.get_mut(index).and_then(|v| v.as_object_mut()) else {
        return false;
    };
    obj.insert("name".into(), Value::String(trimmed.to_owned()));
    config.set("launcher", Value::Array(items));
    true
}

pub fn remove_launcher_item(config: &mut Config, index: usize) -> bool {
    let mut items = config
        .get("launcher")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if index >= items.len() {
        return false;
    }
    items.remove(index);
    config.set("launcher", Value::Array(items));
    true
}

pub fn launch_home_item(config: &Config, index: usize) -> bool {
    let Some(item) = config
        .get("launcher")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.get(index))
    else {
        return false;
    };
    let Some(raw_path) = item.get("path").and_then(|v| v.as_str()) else {
        return false;
    };
    let path = expand_env_vars(raw_path);
    let args: Vec<String> = match item.get("args") {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        Some(Value::String(s)) => s.split_whitespace().map(str::to_owned).collect(),
        _ => Vec::new(),
    };
    if args.is_empty() {
        launch_app(&path)
    } else {
        std::process::Command::new(&path)
            .args(&args)
            .spawn()
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_taps_reset_the_timer_and_both_views_share_the_cycle() {
        let start = Instant::now();
        let mut pet = PetController::new(start);
        pet.configure_loaded(10, 1, PetFitMode::Stretch, Duration::from_secs(10));
        let compact = PetInput {
            compact: true,
            ..Default::default()
        };
        let home = PetInput::default();
        let t = |seconds| start + Duration::from_secs(seconds);
        // The first visible frame starts the timer, even after a long hidden period.
        let first = pet.step(t(30), 0.016, compact);
        assert_eq!(first.pack_frame, Some(0));
        assert_eq!(first.fit, PetFitMode::Stretch);
        pet.tap(t(39));
        let second = pet.step(t(40), 0.016, home);
        assert_eq!(second.pack_frame, Some(1));
        assert!(second.visibly_differs(first));
        assert_eq!(pet.step(t(48), 0.016, compact).pack_frame, Some(1));
        for i in 2..=10 {
            assert_eq!(
                pet.step(t(29 + 10 * i), 0.016, home).pack_frame,
                Some(i as usize % 10)
            );
        }
        let held = pet.step(
            t(139),
            0.016,
            PetInput {
                pressed: true,
                ..compact
            },
        );
        assert_eq!(held.pack_frame, Some(0));
        assert!(held.press > 0.);
        pet.tap(t(140));
        assert_eq!(pet.step(t(140), 0.016, home).pack_frame, Some(1));
    }

    #[test]
    fn manual_pack_tracks_distant_cursors_and_can_switch_back_to_classic() {
        let now = Instant::now();
        let mut pet = PetController::new(now);
        pet.configure_loaded(4, 2, PetFitMode::Cover, Duration::ZERO);
        pet.tap(now);
        let later = now + Duration::from_secs(600);
        for sign in [-1., 1.] {
            let input = PetInput {
                look_px: PointF::new(2400. * sign, -1800. * sign),
                ..Default::default()
            };
            for _ in 0..90 {
                pet.step(later, 0.016, input);
            }
            let face = pet.step(later, 0.016, input);
            assert_eq!(face.pack_frame, Some(1));
            assert_eq!(face.fit, PetFitMode::Cover);
            assert!(face.look.0 * sign > 0.7 && face.look.1 * sign < -0.4);
        }
        let mut cfg = Config::default();
        for pack in ["classic", "nonexistent_pack"] {
            cfg.set("island.pet_pack", json!(pack));
            pet.configure(&cfg);
            pet.tap(later);
            let face = pet.step(later, 0.016, PetInput::default());
            assert_eq!(face.pack_frame, None);
            assert_ne!(face.mood, PetMood::Idle);
        }
    }

    #[test]
    fn pet_tap_cycles_all_seven_moods_and_supports_press_and_compact_idle() {
        let now = Instant::now();
        let mut pet = PetController::new(now);
        let mut prev = PetMood::Idle;
        for round in 0..2 {
            let mut seen = Vec::new();
            for step in 1..=INTERACTIVE_MOODS.len() as u64 {
                let t = now + Duration::from_millis((round * 10 + step) * 100);
                pet.tap(t);
                let frame = pet.step(
                    t,
                    0.016,
                    PetInput {
                        near: true,
                        pressed: true,
                        ..Default::default()
                    },
                );
                assert_ne!(frame.mood, PetMood::Idle);
                assert_ne!(frame.mood, prev);
                assert!(frame.press > 0.0);
                if !seen.contains(&frame.mood) {
                    seen.push(frame.mood);
                }
                prev = frame.mood;
            }
            assert_eq!(seen.len(), INTERACTIVE_MOODS.len());
        }

        let mut compact_pet = PetController::new(now);
        let quiet_face = compact_pet.step(
            now + Duration::from_secs(4),
            0.016,
            PetInput {
                compact: true,
                quiet: true,
                ..Default::default()
            },
        );
        assert_eq!(quiet_face.mood, PetMood::Idle);
        let lively_face = compact_pet.step(
            now + Duration::from_secs(4),
            0.016,
            PetInput {
                compact: true,
                quiet: false,
                ..Default::default()
            },
        );
        assert_ne!(lively_face.mood, PetMood::Idle);
    }

    #[test]
    fn the_latest_playback_click_survives_stale_samples_until_confirmed() {
        let at = Instant::now();
        let mut request = Some(PlaybackRequest { at, playing: true });
        let earlier = at - Duration::from_millis(20);
        assert!(PlaybackRequest::reconcile(
            &mut request,
            true,
            earlier,
            true,
            true
        ));
        assert!(request.is_some());
        let later = at + Duration::from_secs(2);
        assert!(PlaybackRequest::reconcile(
            &mut request,
            true,
            later,
            false,
            true
        ));
        assert!(PlaybackRequest::reconcile(
            &mut request,
            true,
            later,
            true,
            true
        ));
        assert!(request.is_none());
    }

    #[test]
    fn a_track_change_or_timeout_ends_optimistic_playback() {
        let at = Instant::now();
        let mut request = Some(PlaybackRequest { at, playing: false });
        assert!(PlaybackRequest::reconcile(
            &mut request,
            false,
            at,
            true,
            true
        ));
        assert!(request.is_none());
        let mut request = Some(PlaybackRequest { at, playing: false });
        let late = at + Duration::from_secs(6);
        assert!(PlaybackRequest::reconcile(
            &mut request,
            true,
            late,
            true,
            true
        ));
        assert!(request.is_none());
    }

    #[test]
    fn late_duration_preserves_position_and_cannot_override_native_data() {
        let t = Instant::now();
        let mut clock = MediaTimeline::new(t);
        let mut m = MediaState {
            position_known: true,
            position_s: 13.,
            ..Default::default()
        };
        clock.update(&m, t, true);
        clock.supplement_duration(150.);
        assert_eq!(clock.duration(), 150.);
        assert_eq!(clock.current_position(t), Some(13.));
        assert!(!clock.can_seek());
        m.duration_s = 151.;
        clock.update(&m, t, false);
        clock.supplement_duration(150.);
        assert_eq!(clock.duration(), 151.);
    }

    #[test]
    fn caption_clock_survives_polls_pauses_and_yields_to_native_time() {
        let t = Instant::now();
        let at = |s| t + Duration::from_secs(s);
        let mut clock = MediaTimeline::new(t);
        let mut m = MediaState {
            playing: true,
            app_id: "audio:cloudmusic".into(),
            title: "网易云音乐".into(),
            ..Default::default()
        };
        clock.update(&m, t, true);
        assert_eq!(clock.current_position(at(1)), None);
        m.title = "歌名".into();
        m.artist = "歌手".into();
        clock.update(&m, at(1), true);
        m.duration_s = 180.;
        clock.update(&m, at(3), false);
        assert!(clock.estimated() && !clock.can_seek());
        assert_eq!(clock.current_position(at(5)), Some(4.));
        m.playing = false;
        clock.update(&m, at(6), false);
        assert_eq!(clock.current_position(at(9)), Some(5.));
        m.playing = true;
        clock.update(&m, at(10), true);
        assert_eq!(clock.current_position(at(11)), Some(1.));
        m.position_known = true;
        m.position_s = 42.;
        clock.update(&m, at(12), false);
        assert!(!clock.estimated());
        assert_eq!(clock.current_position(at(13)), Some(43.));
    }

    #[test]
    fn clicking_pause_freezes_the_timeline_before_the_next_media_poll() {
        let at = Instant::now();
        let mut clock = MediaTimeline::new(at);
        clock.update(
            &MediaState {
                playing: true,
                position_s: 10.,
                position_known: true,
                ..Default::default()
            },
            at,
            true,
        );
        clock.set_playing(false, at + Duration::from_millis(500));
        assert_eq!(
            clock.current_position(at + Duration::from_secs(2)),
            Some(10.5)
        );
        clock.set_playing(true, at + Duration::from_secs(2));
        assert_eq!(
            clock.current_position(at + Duration::from_secs(3)),
            Some(11.5)
        );
    }

    #[test]
    fn timeline_compensates_for_delivery_delay_and_tracks_seek_pause_and_unknown_time() {
        let t = Instant::now();
        let later = |ms| t + Duration::from_millis(ms);
        let mut clock = MediaTimeline::new(t);
        let mut m = MediaState {
            sampled_at: Some(t),
            position_known: true,
            playing: true,
            position_s: 10.,
            duration_s: 90.,
            ..Default::default()
        };
        clock.update(&m, later(350), true);
        assert_eq!(clock.current_position(later(500)), Some(10.5));
        m.sampled_at = Some(later(300));
        clock.update(&m, later(500), false);
        assert!(clock.current_position(later(500)).unwrap() > 10.4);
        clock.optimistic_seek(0.5, later(600));
        clock.update(&m, later(620), false);
        assert!(clock.current_position(later(620)).unwrap() >= 45.);
        m.playing = false;
        m.position_s = 45.2;
        m.sampled_at = Some(later(800));
        clock.update(&m, later(810), false);
        assert_eq!(clock.current_position(later(1600)), Some(45.2));
        clock.update(&MediaState::default(), later(2000), true);
        assert_eq!(clock.current_position(later(2100)), None);
    }

    #[test]
    fn launcher_add_rename_remove_roundtrip() {
        let mut cfg = Config::default();
        cfg.set("launcher", Value::Array(Vec::new()));
        assert!(add_launcher_item(&mut cfg, r"C:\Windows\notepad.exe"));
        assert!(!add_launcher_item(&mut cfg, "c:/windows/notepad.exe"));
        let tiles = extract_home_launchers(&cfg);
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].name, "notepad");
        assert!(rename_launcher_item(&mut cfg, 0, "记事本"));
        assert_eq!(extract_home_launchers(&cfg)[0].name, "记事本");
        assert!(remove_launcher_item(&mut cfg, 0));
        assert!(extract_home_launchers(&cfg).is_empty());
    }
}
