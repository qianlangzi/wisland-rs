use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationRangeValuePattern, TreeScope_Descendants,
    UIA_ControlTypePropertyId, UIA_NamePropertyId, UIA_RangeValuePatternId,
    UIA_SliderControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, IsIconic, IsWindowVisible};
use windows::core::{BSTR, PCWSTR, VARIANT, w};

pub fn matches(app: &str) -> bool {
    app.to_ascii_lowercase().contains("kugou")
}

// Finding a control in every hidden tool window can block the media worker
// for hundreds of milliseconds. Prefer the visible main window (including when
// minimized to taskbar, where IsWindowVisible is still true) before scanning
// hidden helper windows.
fn visible_player() -> Option<HWND> {
    let mut child = HWND::default();
    let mut minimized = None;
    unsafe {
        loop {
            let Ok(next) = FindWindowExW(HWND::default(), child, w!("kugou_ui"), PCWSTR::null())
            else {
                return minimized;
            };
            child = next;
            if IsWindowVisible(child).as_bool()
                && crate::notify::exe_name_of_hwnd(child.0 as isize)
                    .eq_ignore_ascii_case("kugou.exe")
            {
                if !IsIconic(child).as_bool() {
                    return Some(child);
                }
                minimized.get_or_insert(child);
            }
        }
    }
}

fn slider(preferred: Option<HWND>) -> windows::core::Result<IUIAutomationRangeValuePattern> {
    unsafe {
        let automation: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        // Initial UIA descendant walk on KuGou's main window takes ~400-800ms
        // when minimized; 300ms timed out every attempt before caching the slider.
        automation.SetConnectionTimeout(1500)?;
        automation.SetTransactionTimeout(1500)?;
        let kind = automation.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_SliderControlTypeId.0),
        )?;
        let name = automation
            .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(BSTR::from("进度")))?;
        let condition = automation.CreateAndCondition(&kind, &name)?;
        let find = |child| {
            automation
                .ElementFromHandle(child)
                .and_then(|root| root.FindFirst(TreeScope_Descendants, &condition))
                .and_then(|element| element.GetCurrentPatternAs(UIA_RangeValuePatternId))
        };
        if let Some(hwnd) = preferred
            && let Ok(pattern) = find(hwnd)
        {
            return Ok(pattern);
        }
        let mut child = HWND::default();
        loop {
            child = FindWindowExW(HWND::default(), child, w!("kugou_ui"), PCWSTR::null())?;
            if Some(child) == preferred
                || !crate::notify::exe_name_of_hwnd(child.0 as isize)
                    .eq_ignore_ascii_case("kugou.exe")
            {
                continue;
            }
            if let Ok(pattern) = find(child) {
                return Ok(pattern);
            }
        }
    }
}

#[derive(Default)]
pub struct Timeline {
    cached: Option<IUIAutomationRangeValuePattern>,
    search: Search,
}

#[derive(Default)]
struct Search {
    last: Option<Instant>,
    playing: bool,
    window: Option<HWND>,
    failures: u8,
}

impl Search {
    fn due(&mut self, now: Instant, playing: bool, window: Option<HWND>) -> bool {
        if playing != self.playing || self.window != window {
            *self = Self {
                playing,
                window,
                ..Default::default()
            };
        }
        // Hidden KuGou helpers can number in the dozens. A failed full tree
        // walk takes up to a second and blocks transport commands. Keep a
        // working slider across minimization, but back off after a failed
        // probe. Restoring the window or resuming playback resets the delay.
        if window.is_none() {
            return playing
                && self
                    .last
                    .is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_secs(60));
        }
        let seconds = (1u64 << self.failures.saturating_sub(1).min(5)).min(30);
        self.last
            .is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_secs(seconds))
    }
}
impl Timeline {
    pub fn seek(&mut self, ratio: f64) -> bool {
        if !ratio.is_finite() { return false; }
        let ratio = ratio.clamp(0., 1.);
        // Use the exact UIA control sampled on this apartment. It can remain
        // valid after the main window has been hidden in the tray.
        if let Some(pattern) = self.cached.as_ref()
            && write_slider(pattern, ratio)
        {
            return true;
        }
        self.cached = None;
        self.search = Search::default();
        if let Ok(pattern) = slider(visible_player())
            && write_slider(&pattern, ratio)
        {
            self.cached = Some(pattern);
            return true;
        }
        false
    }

    pub fn sample(&mut self, playing: bool) -> Option<(f64, f64, bool)> {
        if let Some(cached) = &self.cached {
            if let Some(sample) = read_slider(cached) {
                return Some(sample);
            }
            self.cached = None;
            self.search = Search::default();
        }
        let window = visible_player();
        if !self.search.due(Instant::now(), playing, window) {
            return None;
        }
        if let Ok(pattern) = slider(window)
            && let Some(sample) = read_slider(&pattern)
        {
            self.cached = Some(pattern);
            return Some(sample);
        }
        self.search.last = Some(Instant::now());
        self.search.failures = self.search.failures.saturating_add(1);
        None
    }
}
fn read_slider(slider: &IUIAutomationRangeValuePattern) -> Option<(f64, f64, bool)> {
    unsafe {
        let duration = slider.CurrentMaximum().ok()? / 100.0;
        let position = slider.CurrentValue().ok()? / 100.0;
        (duration.is_finite() && duration > 0.0 && position.is_finite()).then(|| {
            (
                position.clamp(0.0, duration),
                duration,
                slider.CurrentIsReadOnly().is_ok_and(|v| !v.as_bool()),
            )
        })
    }
}

fn write_slider(slider: &IUIAutomationRangeValuePattern, ratio: f64) -> bool {
    unsafe {
        slider
            .CurrentIsReadOnly()
            .is_ok_and(|value| !value.as_bool())
            && slider
                .CurrentMaximum()
                .is_ok_and(|max| max.is_finite() && max > 0.0 && slider.SetValue(max * ratio).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::BOOL;
    use windows::Win32::UI::Accessibility::IUIAutomationRangeValuePattern_Impl;
    use windows::core::{Result, implement};

    // No player HWND is required. Exercise the same COM calls as a slider
    // cached before the player was hidden, without seeking the user's song.
    #[implement(IUIAutomationRangeValuePattern)]
    struct TestSlider {
        value: std::cell::Cell<f64>,
    }

    impl IUIAutomationRangeValuePattern_Impl for TestSlider_Impl {
        fn SetValue(&self, value: f64) -> Result<()> {
            self.value.set(value);
            Ok(())
        }
        fn CurrentValue(&self) -> Result<f64> { Ok(self.value.get()) }
        fn CurrentIsReadOnly(&self) -> Result<BOOL> { Ok(false.into()) }
        fn CurrentMaximum(&self) -> Result<f64> { Ok(24000.) }
        fn CurrentMinimum(&self) -> Result<f64> { Ok(0.) }
        fn CurrentLargeChange(&self) -> Result<f64> { Ok(100.) }
        fn CurrentSmallChange(&self) -> Result<f64> { Ok(1.) }
        fn CachedValue(&self) -> Result<f64> { self.CurrentValue() }
        fn CachedIsReadOnly(&self) -> Result<BOOL> { self.CurrentIsReadOnly() }
        fn CachedMaximum(&self) -> Result<f64> { self.CurrentMaximum() }
        fn CachedMinimum(&self) -> Result<f64> { self.CurrentMinimum() }
        fn CachedLargeChange(&self) -> Result<f64> { self.CurrentLargeChange() }
        fn CachedSmallChange(&self) -> Result<f64> { self.CurrentSmallChange() }
    }

    #[test]
    fn hidden_player_uses_the_sampled_com_slider_for_seeks() {
        let slider: IUIAutomationRangeValuePattern = TestSlider { value: 1200.0.into() }.into();
        let mut timeline = Timeline { cached: Some(slider.clone()), ..Default::default() };
        assert_eq!(timeline.sample(true), Some((12., 240., true)));
        for (ratio, seconds) in [(0.75, 180.), (-0.05, 0.), (1.5, 240.)] {
            assert!(timeline.seek(ratio));
            assert_eq!(read_slider(&slider), Some((seconds, 240., true)));
        }
        assert!(!timeline.seek(f64::NAN));
        assert_eq!(read_slider(&slider), Some((240., 240., true)));
    }

    #[test]
    fn failed_hidden_search_sleeps_until_resume_or_window_restore() {
        let now = Instant::now();
        let mut s = Search::default();
        assert!(!s.due(now, false, None));
        s.last = Some(now);
        s.failures = 1;
        assert!(!s.due(now + Duration::from_secs(90), false, None));
        assert!(s.due(now, true, None));
        s.last = Some(now);
        s.failures = 5;
        assert!(!s.due(now + Duration::from_secs(3), true, None));
        assert!(!s.due(now + Duration::from_secs(59), true, None));
        assert!(s.due(now + Duration::from_secs(60), true, None));
        let visible = Some(HWND::default());
        assert!(s.due(now, true, visible));
        s.last = Some(now);
        s.failures = 5;
        assert!(!s.due(now + Duration::from_secs(4), true, visible));
        assert!(s.due(now + Duration::from_secs(16), true, visible));
    }
}
