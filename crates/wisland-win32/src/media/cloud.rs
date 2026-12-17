//! Some CloudMusic builds report a playback transition to SMTC seconds late.
//! Use only an observed edge in this player's stream to bridge that delay.
use crate::audio::PlayerMeter;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct CloudPlayback {
    meter: Option<PlayerMeter>,
    reconnect: Option<Instant>,
    hint: StreamHint,
    reported: bool,
}

impl CloudPlayback {
    pub fn sync(&mut self, reported: bool, now: Instant) -> bool {
        self.reported = reported;
        if self.reconnect.is_none_or(|next| now >= next) {
            self.meter = PlayerMeter::open("cloudmusic.exe");
            self.reconnect = Some(now + Duration::from_secs(5));
        }
        self.sample(now)
    }

    pub fn sample(&mut self, now: Instant) -> bool {
        let audible = self.meter.as_ref().and_then(PlayerMeter::audible);
        self.hint.observe(self.reported, audible, now)
    }

    pub fn monitoring(&self) -> bool {
        self.meter.is_some()
    }
}

#[derive(Default)]
struct StreamHint {
    last: Option<bool>,
    since: Option<Instant>,
    edge: Option<(bool, Instant)>,
    reported: Option<bool>,
}

impl StreamHint {
    fn observe(&mut self, reported: bool, signal: Option<bool>, now: Instant) -> bool {
        let Some(audible) = signal else {
            *self = Self::default();
            return reported;
        };
        if self.reported.replace(reported) != Some(reported) {
            // A fresh SMTC change wins even if the output buffer is still draining.
            self.edge = None;
            self.last = Some(audible);
            self.since = None;
        }
        if self.last == Some(audible) {
            self.since = None;
        } else {
            let debounce = if audible { 80 } else { 600 };
            if now.duration_since(*self.since.get_or_insert(now)) >= Duration::from_millis(debounce)
            {
                self.last = Some(audible);
                self.since = None;
                self.edge = (audible != reported).then_some((audible, now));
            }
        }
        // Don't turn a long quiet passage into a permanent pause.
        self.edge
            .filter(|(_, t)| now.duration_since(*t) < Duration::from_secs(15))
            .map_or(reported, |(playing, _)| playing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_start_short_gap_or_muted_stream_does_not_pause_playback() {
        let mut hint = StreamHint::default();
        let start = Instant::now();
        let mut at = |ms, signal| hint.observe(true, signal, start + Duration::from_millis(ms));
        assert!(at(0, Some(false)));
        assert!(at(2000, Some(false)));
        assert!(at(2100, Some(true)));
        assert!(at(2200, Some(true)));
        assert!(at(2300, Some(false)));
        assert!(at(2800, Some(false)));
        assert!(at(2850, Some(true)));
        assert!(at(3000, None));
        assert!(at(5000, Some(false)));
    }

    #[test]
    fn stream_edges_bridge_delayed_pause_and_resume_until_smtc_confirms() {
        let mut hint = StreamHint::default();
        let start = Instant::now();
        let mut at = |ms, playing, signal| {
            hint.observe(playing, Some(signal), start + Duration::from_millis(ms))
        };
        assert!(at(0, true, true));
        assert!(at(100, true, false));
        assert!(!at(700, true, false));
        assert!(!at(9900, true, false));
        assert!(!at(10000, false, false));
        assert!(!at(11000, false, true));
        assert!(at(11100, false, true));
        assert!(at(20000, true, true));
        assert!(!at(20200, false, true));
    }

    #[test]
    fn stale_hint_expires_without_retriggering_on_continued_silence() {
        let mut hint = StreamHint::default();
        let start = Instant::now();
        assert!(hint.observe(true, Some(true), start));
        assert!(hint.observe(true, Some(false), start + Duration::from_secs(1)));
        assert!(!hint.observe(true, Some(false), start + Duration::from_secs(2)));
        assert!(hint.observe(true, Some(false), start + Duration::from_secs(18)));
        assert!(hint.observe(true, Some(false), start + Duration::from_secs(19)));
    }
}
