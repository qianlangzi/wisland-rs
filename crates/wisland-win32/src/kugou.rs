use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationRangeValuePattern, TreeScope_Descendants,
    UIA_ControlTypePropertyId, UIA_NamePropertyId, UIA_RangeValuePatternId, UIA_SliderControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;
use windows::core::{BSTR, PCWSTR, VARIANT, w};

pub fn matches(app: &str) -> bool {
    app.to_ascii_lowercase().contains("kugou")
}

fn slider() -> windows::core::Result<IUIAutomationRangeValuePattern> {
    unsafe {
        let automation: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        automation.SetConnectionTimeout(300)?;
        automation.SetTransactionTimeout(300)?;
        let kind = automation.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_SliderControlTypeId.0),
        )?;
        let name = automation.CreatePropertyCondition(
            UIA_NamePropertyId,
            &VARIANT::from(BSTR::from("进度")),
        )?;
        let condition = automation.CreateAndCondition(&kind, &name)?;
        let mut child = HWND::default();
        loop {
            child = FindWindowExW(HWND::default(), child, w!("kugou_ui"), PCWSTR::null())?;
            if !crate::notify::exe_name_of_hwnd(child.0 as isize).eq_ignore_ascii_case("kugou.exe")
            {
                continue;
            }
            if let Ok(pattern) = automation
                .ElementFromHandle(child)
                .and_then(|root| root.FindFirst(TreeScope_Descendants, &condition))
                .and_then(|element| element.GetCurrentPatternAs(UIA_RangeValuePatternId))
            {
                return Ok(pattern);
            }
        }
    }
}

#[derive(Default)]
pub struct Timeline {
    cached: Option<IUIAutomationRangeValuePattern>,
    retry_at: Option<Instant>,
}
impl Timeline {
    pub fn sample(&mut self) -> Option<(f64, f64, bool)> {
        if self.cached.is_none() && self.retry_at.is_none_or(|at| Instant::now() >= at) {
            self.cached = slider().ok();
            self.retry_at = Some(Instant::now() + Duration::from_secs(1));
        }
        let sample = read_slider(self.cached.as_ref()?);
        if sample.is_none() {
            self.cached = None;
        }
        sample
    }
}
fn read_slider(slider: &IUIAutomationRangeValuePattern) -> Option<(f64, f64, bool)> {
    unsafe {
        let duration = slider.CurrentMaximum().ok()? / 100.0;
        let position = slider.CurrentValue().ok()? / 100.0;
        (duration.is_finite() && duration > 0.0 && position.is_finite()).then(|| {
            (position.clamp(0.0, duration), duration, slider.CurrentIsReadOnly().is_ok_and(|v| !v.as_bool()))
        })
    }
}

pub fn seek(ratio: f64) -> bool {
    slider().is_ok_and(|slider| unsafe {
        slider.CurrentIsReadOnly().is_ok_and(|value| !value.as_bool())
            && slider.CurrentMaximum().is_ok_and(|max| max > 0.0 && slider.SetValue(max * ratio).is_ok())
    })
}
