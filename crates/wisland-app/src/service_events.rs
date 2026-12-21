use std::time::{Duration, Instant};
use wisland_win32::{
    AudioEndpoint, AudioStatus, IslandWindow, audio::VolumeWatch, window::DesktopWatch,
};

/// Independent deadlines keep bursts from one service from polling the rest.
pub(crate) struct ServiceEvents<'a> {
    desktop: DesktopWatch<'a>,
    foreground_check: Instant,
    minute: Option<i64>,
    clipboard_check: Instant,
    retry_clipboard: Option<Instant>,
    volume: Option<VolumeWatch>,
    volume_check: Instant,
    retry_volume: Instant,
    hwnd: isize,
}

impl<'a> ServiceEvents<'a> {
    pub fn new(window: &'a IslandWindow) -> Self {
        let now = Instant::now();
        Self {
            desktop: DesktopWatch::new(window),
            foreground_check: now,
            minute: None,
            clipboard_check: now,
            retry_clipboard: None,
            volume: VolumeWatch::start(window.hwnd()),
            volume_check: now,
            retry_volume: now + Duration::from_secs(5),
            hwnd: window.hwnd(),
        }
    }

    pub fn invalidate(&mut self, now: Instant) {
        self.minute = None;
        self.foreground_check = now;
        self.volume_check = now;
        self.clipboard_check = now;
    }

    pub fn clock_due(&mut self) -> bool {
        let minute = chrono::Utc::now().timestamp().div_euclid(60);
        self.minute.replace(minute) != Some(minute)
    }

    pub fn foreground_due(&mut self, now: Instant, tick: bool, last: &mut isize) -> (bool, bool) {
        let event = self.desktop.take_focus_change();
        let watching = self.desktop.watches_focus();
        if !tick && !event && watching && now < self.foreground_check {
            return (false, false);
        }
        let hwnd = IslandWindow::foreground_window();
        let switched = std::mem::replace(last, hwnd) != hwnd;
        let geometry_changed = watching && self.desktop.geometry_changed(hwnd);
        let check = switched
            || event
            || now >= self.foreground_check
            || geometry_changed
            || (tick && !watching);
        if check {
            self.foreground_check = now + Duration::from_secs(1);
        }
        (check, switched)
    }

    pub fn clipboard_due(&mut self, now: Instant, tick: bool) -> bool {
        let event = self.desktop.take_clipboard_change();
        if !event
            && !self.retry_clipboard.is_some_and(|at| now >= at)
            && now < self.clipboard_check
            && (!tick || self.desktop.watches_clipboard())
        {
            return false;
        }
        self.retry_clipboard = None;
        self.clipboard_check = now + Duration::from_secs(2);
        true
    }

    pub fn clipboard_busy(&mut self, now: Instant) {
        self.retry_clipboard = Some(now + Duration::from_millis(250));
    }

    pub fn volume_update(
        &mut self,
        now: Instant,
        tick: bool,
        audio: &AudioEndpoint,
    ) -> Option<AudioStatus> {
        let verify = now >= self.volume_check;
        if let Some(watch) = &self.volume {
            if !verify && !watch.changed() {
                return None;
            }
            if verify {
                self.volume_check = now + Duration::from_secs(3);
            }
            if let Some(status) = watch.read(verify) {
                return Some(status);
            }
            // Output changed or the endpoint went away. Unregister on the UI
            // thread before connecting to the new default output.
            self.volume = None;
        } else if !tick {
            return None;
        } else if now < self.retry_volume {
            return audio.volume_status();
        }
        self.retry_volume = now + Duration::from_secs(5);
        self.volume_check = now + Duration::from_secs(3);
        self.volume = VolumeWatch::start(self.hwnd);
        self.volume
            .as_ref()
            .and_then(|v| v.read(true))
            .or_else(|| audio.volume_status())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_deadline_retries_busy_writers_and_recovers_after_resume() {
        let island = IslandWindow::new(120., 40., "clipboard schedule").unwrap();
        let mut events = ServiceEvents::new(&island);
        let start = Instant::now();
        assert!(events.clipboard_due(start, true));
        assert!(!events.clipboard_due(start + Duration::from_millis(250), true));
        assert!(events.clipboard_due(start + Duration::from_secs(2), false));
        let busy = start + Duration::from_secs(2);
        events.clipboard_busy(busy);
        assert!(!events.clipboard_due(busy + Duration::from_millis(20), false));
        assert!(events.clipboard_due(busy + Duration::from_millis(250), false));
        assert!(!events.clipboard_due(busy + Duration::from_millis(500), true));
        let resume = busy + Duration::from_secs(1);
        events.invalidate(resume);
        assert!(events.clipboard_due(resume, false));
        assert!(events.clock_due());
    }
}
