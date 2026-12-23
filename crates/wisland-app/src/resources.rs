use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use tracing::{debug, warn};
use wisland_knowledge::KnowledgeStore;
use wisland_render::PageKey;
use wisland_win32::expand_env_vars;

use crate::frame_loop::AppState;
use crate::home_state::launcher_icon_keys;
use crate::knowledge_capture::{CaptureRequest, run_capture_worker};
use crate::workers::{AsyncMsg, ControlCommand, run_controls_worker};

pub(crate) const IDLE_GRACE: Duration = Duration::from_secs(15);
pub(crate) const KNOWLEDGE_DIR: &str = "data/knowledge";

/// One action per idle interval. Uses the existing frame clock, no polling thread.
#[derive(Default)]
struct IdleTimer(Option<Instant>);

impl IdleTimer {
    fn expired(&mut self, now: Instant, active: bool, grace: Duration) -> bool {
        if active {
            self.0 = Some(now);
        } else if self.0.is_some_and(|last| now.duration_since(last) >= grace) {
            self.0 = None;
            return true;
        }
        false
    }
}

#[derive(Default)]
pub(crate) struct IdleResources {
    home: IdleTimer,
    controls: IdleTimer,
    knowledge: IdleTimer,
    meter: IdleTimer,
    lyrics: IdleTimer,
    pub launcher_generation: u64,
    pub knowledge_generation: u64,
    pub knowledge_retry_at: Option<Instant>,
}

impl AppState<'_> {
    pub(crate) fn update_page_resources(&mut self, now: Instant) {
        let visible = (!self.fs_hidden && self.geom.expanded).then_some(self.expanded.active_tab);
        let home = visible == Some(PageKey::Home);
        if home && self.launcher_icons_pending {
            self.launcher_icons_pending = false;
            self.resources.launcher_generation += 1;
            let generation = self.resources.launcher_generation;
            let keys = launcher_icon_keys(&self.expanded.home.launcher);
            let tx = self.tx.clone();
            self.rt.spawn_blocking(move || {
                let decoded = wisland_render::decode_launcher_icons(&keys);
                let _ = tx.send(AsyncMsg::LauncherIcons(generation, decoded));
            });
        }
        if self.resources.home.expired(now, home, IDLE_GRACE) {
            self.launcher_icons_pending = true;
            self.renderer.release_launcher_icons();
            debug!("released launcher bitmaps");
        }
        if self
            .resources
            .controls
            .expired(now, visible == Some(PageKey::Controls), IDLE_GRACE)
        {
            // Closing the channel drains outstanding actions before the worker exits.
            self.ctrl_tx = None;
        }

        let knowledge = visible == Some(PageKey::Knowledge);
        let should_open_knowledge = knowledge
            && (self.resources.knowledge.0.is_none()
                || (self.knowledge_store.is_none()
                    && self
                        .resources
                        .knowledge_retry_at
                        .is_some_and(|at| now >= at)));
        if should_open_knowledge {
            self.resources.knowledge_retry_at = None;
            // Opening SQLite can run migrations. Never block the expansion spring.
            let tx = self.tx.clone();
            let generation = self.resources.knowledge_generation;
            self.rt.spawn_blocking(move || {
                let store = match KnowledgeStore::open_queue(Path::new(KNOWLEDGE_DIR)) {
                    Ok(mut store) => {
                        if let Err(error) = store.reset_editing() {
                            warn!(%error, "could not clear stale knowledge editor state");
                        }
                        Some(Box::new(store))
                    }
                    Err(error) => {
                        warn!(%error, "could not open knowledge queue");
                        None
                    }
                };
                let _ = tx.send(AsyncMsg::KnowledgeReady(generation, store));
            });
        }
        if self.resources.knowledge.expired(now, knowledge, IDLE_GRACE) {
            self.resources.knowledge_generation += 1;
            self.resources.knowledge_retry_at = None;
            self.knowledge_store = None;
            self.expanded.knowledge_cards = Vec::new();
            debug!("released knowledge UI queue and cards");
        }
    }

    pub(crate) fn release_idle_audio(&mut self, now: Instant, need_peak: bool) {
        if self.resources.meter.expired(now, need_peak, IDLE_GRACE) {
            self.meter = None;
        }
        // The displayed track lives independently of the service's lookup cache.
        let busy = self.compact.media_playing || self.lyrics_job.is_some();
        if self
            .resources
            .lyrics
            .expired(now, busy, Duration::from_secs(60))
        {
            self.lyrics_service = None;
        }
    }

    pub(crate) fn send_control(&mut self, command: ControlCommand) {
        let sender = self.ctrl_tx.get_or_insert_with(|| {
            let dir = self
                .config
                .get_str("clash.config_dir")
                .map(|dir| PathBuf::from(expand_env_vars(dir)))
                .unwrap_or_default();
            let (sender, rx) = mpsc::channel();
            let tx = self.tx.clone();
            std::thread::spawn(move || run_controls_worker(dir, rx, &tx));
            sender
        });
        let _ = sender.send(command);
    }

    pub(crate) fn queue_capture(&mut self, request: CaptureRequest) {
        let (sender, _) = self.capture_worker.get_or_insert_with(|| {
            let (sender, rx) = mpsc::channel();
            let tx = self.tx.clone();
            let worker = std::thread::spawn(move || {
                run_capture_worker(PathBuf::from(KNOWLEDGE_DIR), rx, |summary, saved| {
                    let _ = tx.send(AsyncMsg::Captured(summary, saved));
                })
            });
            (sender, worker)
        });
        if sender.send(request).is_err() {
            warn!("knowledge capture worker stopped");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_expiry_only_fires_once_and_reopening_resets_the_deadline() {
        let mut timer = IdleTimer::default();
        let start = Instant::now();
        assert!(!timer.expired(start, false, IDLE_GRACE));
        assert!(!timer.expired(start, true, IDLE_GRACE));
        assert!(!timer.expired(start + IDLE_GRACE / 2, false, IDLE_GRACE));
        let reopen = start + IDLE_GRACE * 3 / 4;
        assert!(!timer.expired(reopen, true, IDLE_GRACE));
        assert!(!timer.expired(start + IDLE_GRACE, false, IDLE_GRACE));
        assert!(timer.expired(reopen + IDLE_GRACE, false, IDLE_GRACE));
        assert!(!timer.expired(reopen + IDLE_GRACE * 2, false, IDLE_GRACE));
    }
}
