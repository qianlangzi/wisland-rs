//! One output stream, independent UI and plugin voices. No device or file I/O on the UI thread.
use rodio::{Decoder, OutputStream, Sink, Source, buffer::SamplesBuffer};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};
use wisland_core::config::Config;
use wisland_sdk::AudioRequest;

const RATE: u32 = 48_000;
type Clip = SamplesBuffer<f32>;
type Owner = &'static str;
enum Command {
    Click(f32),
    Play(u64, Owner, AudioRequest, f32),
    Volume(u64, f32),
}

pub(crate) struct AudioService {
    tx: mpsc::SyncSender<Command>,
    done: mpsc::Receiver<(u64, bool)>,
    generation: Arc<AtomicU64>,
    owner: Option<Owner>,
    gains: HashMap<Owner, f32>,
    failed: bool,
}

fn gain(config: &Config, key: &str, default: u64) -> f32 {
    config.get_u64(key).unwrap_or(default).min(100) as f32 / 100.
}

impl AudioService {
    pub(crate) fn new() -> Self {
        let (tx, rx) = mpsc::sync_channel(16);
        let (out, done) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let token = generation.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("wisland-audio".into())
            .spawn(move || worker(rx, out, token))
        {
            tracing::warn!(%e, "audio worker unavailable");
        }
        Self {
            tx,
            done,
            generation,
            owner: None,
            gains: HashMap::new(),
            failed: false,
        }
    }
    pub(crate) fn click(&self, config: &Config) {
        let volume = gain(config, "audio.click_volume", 25);
        if volume > 0. && config.get_bool("audio.click_enabled").unwrap_or(true) {
            let _ = self.tx.try_send(Command::Click(volume));
        }
    }
    pub(crate) fn cancel(&mut self, id: Owner) {
        if self.owner == Some(id) {
            self.generation.fetch_add(1, Ordering::SeqCst);
            self.owner = None;
            self.failed = false;
        }
    }
    pub(crate) fn forget(&mut self, id: Owner) {
        self.cancel(id);
        self.gains.remove(id);
    }
    pub(crate) fn request(&mut self, id: Owner, request: AudioRequest, config: &Config) {
        let cap = gain(config, "audio.plugin_volume", 65);
        match request {
            AudioRequest::Stop => self.cancel(id),
            AudioRequest::Volume(v) => {
                if !v.is_finite() {
                    return;
                }
                let level = v.clamp(0., 1.);
                self.gains.insert(id, level);
                if self.owner == Some(id) {
                    let _ = self.tx.try_send(Command::Volume(
                        self.generation.load(Ordering::SeqCst),
                        cap * level,
                    ));
                }
            }
            clip => {
                let token = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
                self.owner = Some(id);
                let volume = cap * self.gains.get(id).copied().unwrap_or(1.);
                self.failed = self
                    .tx
                    .try_send(Command::Play(token, id, clip, volume))
                    .is_err();
            }
        }
    }
    pub(crate) fn poll(&mut self) -> Option<(Owner, bool)> {
        if std::mem::take(&mut self.failed) {
            return self.owner.take().map(|id| (id, false));
        }
        while let Ok((token, ok)) = self.done.try_recv() {
            if token == self.generation.load(Ordering::SeqCst) {
                return self.owner.take().map(|id| (id, ok));
            }
        }
        None
    }
}

fn worker(rx: mpsc::Receiver<Command>, out: mpsc::Sender<(u64, bool)>, current: Arc<AtomicU64>) {
    let mut stream = None;
    let mut voice: Option<(u64, Sink, Instant)> = None;
    let mut last = Instant::now();
    let click = effect("click").unwrap();
    loop {
        if let Some((token, sink, deadline)) = &voice {
            let valid = *token == current.load(Ordering::SeqCst);
            let ended = sink.empty();
            if !valid || ended || Instant::now() > *deadline {
                if valid {
                    let _ = out.send((*token, ended));
                }
                if valid && !ended {
                    stream = None;
                }
                voice = None;
                last = Instant::now();
            }
        }
        let wait = if voice.is_some() { 10 } else { 1000 };
        let cmd = match rx.recv_timeout(Duration::from_millis(wait)) {
            Ok(cmd) => cmd,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if voice.is_none() && last.elapsed() > Duration::from_secs(12) {
                    stream = None;
                }
                continue;
            }
            Err(_) => break,
        };
        last = Instant::now();
        match cmd {
            Command::Click(v) => {
                if stream.is_none() {
                    stream = OutputStream::try_default().ok();
                }
                if let Some((_, handle)) = &stream {
                    let _ = handle.play_raw(click.clone().amplify(v));
                }
            }
            Command::Volume(token, v) => {
                if let Some((n, sink, _)) = &voice
                    && *n == token
                {
                    sink.set_volume(v);
                }
            }
            Command::Play(token, id, request, v) => {
                if token != current.load(Ordering::SeqCst) {
                    continue;
                }
                voice = None;
                let clip = std::panic::catch_unwind(|| load_clip(id, request))
                    .ok()
                    .flatten();
                if token != current.load(Ordering::SeqCst) {
                    continue;
                }
                if stream.is_none() {
                    stream = OutputStream::try_default().ok();
                }
                if let (Some(clip), Some((_, handle))) = (clip, &stream)
                    && let Ok(sink) = Sink::try_new(handle)
                {
                    let timeout = clip.total_duration().unwrap_or(Duration::from_secs(30))
                        + Duration::from_secs(2);
                    if token != current.load(Ordering::SeqCst) {
                        continue;
                    }
                    sink.set_volume(v);
                    sink.append(clip);
                    voice = Some((token, sink, Instant::now() + timeout));
                } else {
                    let _ = out.send((token, false));
                }
            }
        }
    }
}

fn load_clip(id: &str, request: AudioRequest) -> Option<Clip> {
    match request {
        AudioRequest::Sound(name) => effect(&name),
        AudioRequest::File(name) => decode(&crate::plugin_runtime::plugins_dir(), id, &name),
        AudioRequest::Sequence {
            steps,
            duration_ms,
            gap_ms,
            timbre,
        } => synthesize(&steps, duration_ms, gap_ms, &timbre),
        _ => None,
    }
}

// Only regular audio files immediately inside the calling plugin's own directory.
fn decode(root: &Path, id: &str, name: &str) -> Option<Clip> {
    if name.len() > 160
        || name.contains(['/', '\\', ':', '\0'])
        || !matches!(
            Path::new(name)
                .extension()?
                .to_str()?
                .to_ascii_lowercase()
                .as_str(),
            "wav" | "mp3"
        )
    {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let dir = root.join(id);
    let path = dir.join(name);
    if dir.canonicalize().ok()? != dir || path.canonicalize().ok()? != path || !path.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    const LIMIT: u64 = 8 * 1024 * 1024;
    File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    let source = Decoder::new(Cursor::new(bytes)).ok()?;
    let (channels, rate) = (source.channels(), source.sample_rate());
    if !(1..=2).contains(&channels) || !(8000..=96000).contains(&rate) {
        return None;
    }
    let limit = rate as usize * channels as usize * 30;
    let samples: Vec<f32> = source.convert_samples().take(limit + 1).collect();
    if samples.is_empty() || samples.len() > limit {
        return None;
    }
    Some(Clip::new(channels, rate, samples))
}

fn effect(name: &str) -> Option<Clip> {
    let (hz, ms) = match name {
        "click" => (1350., 32),
        "expand" => (720., 75),
        "success" => (1040., 110),
        _ => return None,
    };
    let frames = ms * 48;
    let data = (0..frames)
        .map(|i| {
            let t = i as f32 / frames as f32;
            let phase = std::f32::consts::TAU * hz * ms as f32 * 0.001 * t;
            let attack = (t * 32.).min(1.);
            (phase * (1. - 0.18 * t)).sin() * attack * (1. - t).powi(4) * 0.36
        })
        .collect::<Vec<_>>();
    Some(Clip::new(1, RATE, data))
}

fn synthesize(steps: &[Vec<u8>], duration: u32, gap: u32, timbre: &str) -> Option<Clip> {
    if !(1..=32).contains(&steps.len())
        || !(30..=5000).contains(&duration)
        || gap > 3000
        || !matches!(timbre, "pure" | "soft")
        || steps
            .iter()
            .any(|s| s.is_empty() || s.len() > 8 || s.iter().any(|n| *n > 127))
    {
        return None;
    }
    let ms = (duration + gap) * steps.len() as u32 - gap;
    if ms > 30000 {
        return None;
    }
    let frames = duration as usize * 48;
    let mut samples = vec![0.; ms as usize * 48];
    for (step, chord) in steps.iter().enumerate() {
        let start = step * (duration + gap) as usize * 48;
        let gain = 0.48 / chord.len() as f32;
        for &note in chord {
            let hz = 440. * 2f32.powf((note as f32 - 69.) / 12.);
            let omega = std::f32::consts::TAU * hz / RATE as f32;
            for i in 0..frames {
                let phase = omega * i as f32;
                let mut wave = phase.sin();
                if timbre == "soft" {
                    if hz < 7600. {
                        wave += 0.24 * (phase * 2.).sin() + 0.10 * (phase * 3.).sin();
                    }
                    wave *= (-2.4 * i as f32 / RATE as f32).exp();
                }
                let env = (i as f32 / 240.)
                    .min(1.)
                    .min((frames - i - 1) as f32 / 960.);
                samples[start + i] += wave * gain * env;
            }
        }
    }
    Some(Clip::new(1, RATE, samples))
}

pub(crate) fn register(
    engine: &mut rhai::Engine,
    emit: impl Fn(AudioRequest) + Send + Sync + Clone + 'static,
) {
    let send = emit.clone();
    engine.register_fn("play_sound", move |name: &str| {
        send(AudioRequest::Sound(name.into()))
    });
    let send = emit.clone();
    engine.register_fn("play_audio", move |name: &str| {
        send(AudioRequest::File(name.into()))
    });
    let send = emit.clone();
    engine.register_fn("stop_audio", move || send(AudioRequest::Stop));
    let send = emit.clone();
    engine.register_fn("set_volume", move |v: f64| {
        send(AudioRequest::Volume(v as f32))
    });
    let send = emit.clone();
    engine.register_fn("play_note", move |note: i64, ms: i64| {
        send(sequence(vec![vec![midi(note)]], ms, 0, "pure"));
    });
    let send = emit.clone();
    engine.register_fn("play_chord", move |notes: rhai::Array, ms: i64| {
        send(sequence(vec![chord(&notes)], ms, 0, "pure"));
    });
    engine.register_fn(
        "play_sequence",
        move |steps: rhai::Array, ms: i64, gap: i64, timbre: &str| {
            let notes = if steps.len() > 32 {
                vec![]
            } else {
                steps
                    .iter()
                    .map(|v| {
                        if let Some(arr) = v.read_lock::<rhai::Array>() {
                            chord(&arr)
                        } else {
                            vec![midi(v.as_int().unwrap_or(-1))]
                        }
                    })
                    .collect()
            };
            emit(sequence(notes, ms, gap, timbre));
        },
    );
}

fn midi(note: i64) -> u8 {
    u8::try_from(note).unwrap_or(255)
}
fn chord(arr: &rhai::Array) -> Vec<u8> {
    if arr.len() > 8 {
        return vec![];
    }
    arr.iter().map(|v| midi(v.as_int().unwrap_or(-1))).collect()
}
fn sequence(steps: Vec<Vec<u8>>, duration: i64, gap: i64, timbre: &str) -> AudioRequest {
    AudioRequest::Sequence {
        steps,
        duration_ms: u32::try_from(duration).unwrap_or(0),
        gap_ms: u32::try_from(gap).unwrap_or(u32::MAX),
        timbre: timbre.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn synthesis_timing_pitch_and_limits() {
        let data: Vec<_> = synthesize(&[vec![69], vec![60, 64, 67]], 100, 40, "pure")
            .unwrap()
            .collect();
        assert_eq!(data.len(), 240 * 48);
        let crossings = data[..4800]
            .windows(2)
            .filter(|w| w[0] <= 0. && w[1] > 0.)
            .count();
        assert_eq!(crossings, 44);
        assert!(data[4800..6720].iter().all(|&s| s == 0.));
        assert!(data[6720..].iter().any(|&s| s.abs() > 0.2));
        assert!(data.iter().all(|&s| s.is_finite() && s.abs() <= 1.));
        for invalid in [
            vec![],
            vec![vec![]],
            vec![vec![60; 9]],
            vec![vec![128]],
            vec![vec![60]; 33],
        ] {
            assert!(synthesize(&invalid, 100, 0, "pure").is_none());
        }
        assert!(synthesize(&[vec![60]], u32::MAX, 0, "pure").is_none());
        assert!(synthesize(&vec![vec![60]; 8], 5000, 0, "pure").is_none());
        assert!(synthesize(&[vec![60]], 30, 0, "soft").is_some());
        assert_eq!(effect("click").unwrap().count(), 32 * 48);
    }

    #[test]
    fn file_playback_stays_in_plugin_folder() {
        let root = std::env::temp_dir().join(format!("wisland-sound-{}", uuid::Uuid::new_v4()));
        let dir = root.join("test");
        std::fs::create_dir_all(&dir).unwrap();
        let mut wav = b"RIFF".to_vec();
        wav.extend(40u32.to_le_bytes());
        wav.extend(b"WAVEfmt ");
        for n in [16u32, 65537, 48000, 96000, 1048578] {
            wav.extend(n.to_le_bytes());
        }
        wav.extend(b"data");
        wav.extend(4u32.to_le_bytes());
        wav.extend([0, 0, 12, 0]);
        std::fs::write(dir.join("ok.wav"), &wav).unwrap();
        std::fs::write(root.join("other.wav"), &wav).unwrap();
        assert_eq!(decode(&root, "test", "ok.wav").unwrap().count(), 2);
        for name in [
            "../other.wav",
            r"..\other.wav",
            "ok.wav:stream",
            "unknown.wav",
            "file.txt",
        ] {
            assert!(decode(&root, "test", name).is_none());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn muted_clicks_cancelled_voices_and_late_completions() {
        let (tx, rx) = mpsc::sync_channel(8);
        let (out, done) = mpsc::channel();
        let mut audio = AudioService {
            tx,
            done,
            generation: Arc::new(AtomicU64::new(0)),
            owner: None,
            gains: HashMap::new(),
            failed: false,
        };
        let mut cfg = Config::default();
        cfg.set("audio.click_enabled", json!(false));
        audio.click(&cfg);
        assert!(rx.try_recv().is_err());
        cfg.set("audio.click_enabled", json!(true));
        cfg.set("audio.plugin_volume", json!(50));
        audio.request("a", AudioRequest::Volume(0.5), &cfg);
        audio.request("a", AudioRequest::Sound("success".into()), &cfg);
        audio.click(&cfg);
        assert!(matches!(rx.try_recv(), Ok(Command::Play(1, "a", _, 0.25))));
        assert!(matches!(rx.try_recv(), Ok(Command::Click(_))));
        audio.cancel("b");
        assert_eq!(audio.owner, Some("a"));
        audio.cancel("a");
        audio.request("b", AudioRequest::Sound("click".into()), &cfg);
        out.send((1, true)).unwrap();
        assert_eq!(audio.poll(), None);
        out.send((3, true)).unwrap();
        assert_eq!(audio.poll(), Some(("b", true)));
    }
}
