use windows::Devices::Radios::{Radio, RadioKind, RadioState as NativeRadioState};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::*;
use wisland_core::shape::RectF;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PowerStatus {
    pub ac_online: bool,
    pub charging: bool,
    pub percent: Option<u8>,
}

pub fn query_power_status() -> Option<PowerStatus> {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s).ok()? };
    if s.ACLineStatus == 255 && s.BatteryLifePercent == 255 {
        return None;
    }
    let ac_online = s.ACLineStatus == 1;
    let charging = (s.BatteryFlag & 8) != 0 || (ac_online && s.BatteryLifePercent < 100);
    let percent = (s.BatteryLifePercent <= 100).then_some(s.BatteryLifePercent);
    Some(PowerStatus {
        ac_online,
        charging,
        percent,
    })
}

pub fn caps_lock_on() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL};
    unsafe { (GetKeyState(VK_CAPITAL.0 as i32) & 1) != 0 }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RadioState {
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ForegroundWindowState {
    pub hwnd: isize,
    pub is_fullscreen: bool,
    pub is_maximized: bool,
    pub is_own_process: bool,
}

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

fn shell_class(hwnd: HWND) -> bool {
    let mut class = [0; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut class) };
    matches!(
        String::from_utf16_lossy(&class[..len as usize])
            .to_ascii_lowercase()
            .as_str(),
        "progman"
            | "workerw"
            | "shell_traywnd"
            | "shell_secondarytraywnd"
            | "shelldll_defview"
            | "syslistview32"
            | "windows.ui.core.corewindow"
            | "xamlexplorerhostislandwindow"
            | "toplevelwindowforoverflowxamlisland"
            | "systemtray_main"
            | "thumbnaildevicehelperwnd"
            | "shellhandwritingcanvas"
            | "foregroundstaging"
            | "tasklistthumbnailwnd"
            | "tooltips_class32"
            | "#32768"
            | "sysshadow"
    )
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
    }
}

pub fn query_foreground_state(self_hwnd: isize) -> ForegroundWindowState {
    unsafe {
        let fg = GetForegroundWindow();
        let mut state = ForegroundWindowState {
            hwnd: fg.0 as isize,
            ..Default::default()
        };
        let shell = GetShellWindow();
        if fg.is_invalid() || fg == shell || shell_class(fg) || is_cloaked(fg) {
            return state;
        }
        if state.hwnd == self_hwnd || window_pid(fg) == GetCurrentProcessId() {
            state.is_own_process = true;
            return state;
        }
        let ex = GetWindowLongPtrW(fg, GWL_EXSTYLE) as u32;
        if ex & WS_EX_TOOLWINDOW.0 != 0 && ex & WS_EX_APPWINDOW.0 == 0 {
            return state;
        }
        let owner = GetWindow(fg, GW_OWNER).unwrap_or_default();
        let root_owner = GetAncestor(fg, GA_ROOTOWNER);
        if [owner, root_owner]
            .into_iter()
            .any(|hwnd| !hwnd.is_invalid() && (hwnd == shell || shell_class(hwnd)))
        {
            return state;
        }
        let monitor = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        if monitor.is_invalid()
            || (self_hwnd != 0
                && MonitorFromWindow(HWND(self_hwnd as *mut _), MONITOR_DEFAULTTONEAREST)
                    != monitor)
        {
            return state;
        }
        let style = GetWindowLongPtrW(fg, GWL_STYLE) as u32;
        let has_maximize = style & WS_MAXIMIZE.0 != 0;
        let has_caption = style & WS_CAPTION.0 == WS_CAPTION.0;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut rect = RECT::default();
        let covers_monitor = GetMonitorInfoW(monitor, &mut info).as_bool()
            && GetWindowRect(fg, &mut rect).is_ok()
            && rect.left <= info.rcMonitor.left
            && rect.top <= info.rcMonitor.top
            && rect.right >= info.rcMonitor.right
            && rect.bottom >= info.rcMonitor.bottom;
        if has_maximize && (has_caption || !covers_monitor) {
            state.is_maximized = true;
        } else if covers_monitor {
            state.is_fullscreen = true;
        }
        state
    }
}

pub fn foreign_topmost_blockers(self_hwnd: isize, dpi_scale: f32) -> Vec<RectF> {
    struct Scan {
        self_hwnd: isize,
        own_pid: u32,
        shell_pid: u32,
        scale: f32,
        rects: Vec<RectF>,
    }

    unsafe extern "system" fn visit(hwnd: HWND, context: LPARAM) -> BOOL {
        unsafe {
            let scan = &mut *(context.0 as *mut Scan);
            if hwnd.0 as isize == scan.self_hwnd || !IsWindowVisible(hwnd).as_bool()
                || IsIconic(hwnd).as_bool()
            {
                return true.into();
            }
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if style & WS_EX_TOPMOST.0 == 0 || style & WS_EX_TRANSPARENT.0 != 0 {
                return true.into();
            }
            let pid = window_pid(hwnd);
            if pid == 0
                || pid == scan.own_pid
                || pid == scan.shell_pid
                || shell_class(hwnd)
                || is_cloaked(hwnd)
            {
                return true.into();
            }
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_ok() {
                let width = rect.right.saturating_sub(rect.left);
                let height = rect.bottom.saturating_sub(rect.top);
                if width > 8 && height > 8 {
                    scan.rects.push(RectF {
                        x: rect.left as f32 / scan.scale,
                        y: rect.top as f32 / scan.scale,
                        w: width as f32 / scan.scale,
                        h: height as f32 / scan.scale,
                    });
                }
            }
            true.into()
        }
    }

    unsafe {
        let mut scan = Scan {
            self_hwnd,
            own_pid: GetCurrentProcessId(),
            shell_pid: window_pid(GetShellWindow()),
            scale: if dpi_scale.is_finite() && dpi_scale > 0.0 {
                dpi_scale
            } else {
                1.0
            },
            rects: Vec::new(),
        };
        let _ = EnumWindows(Some(visit), LPARAM((&mut scan as *mut Scan) as isize));
        scan.rects
    }
}

/// Projects the preferred center onto the nearest free span, padding each blocker by `gap`.
/// Equidistant spans favor the lower coordinate.
pub fn nearest_free_center(
    current_center: f32,
    half_len: f32,
    min_bound: f32,
    max_bound: f32,
    blockers: &[(f32, f32)],
    gap: f32,
) -> Option<f32> {
    if ![current_center, half_len, min_bound, max_bound, gap]
        .into_iter()
        .all(f32::is_finite)
    {
        return None;
    }
    let half = half_len.max(0.0);
    let need = half * 2.0;
    if max_bound < min_bound || max_bound - min_bound < need {
        return None;
    }
    if need == 0.0 {
        return Some(current_center.clamp(min_bound, max_bound));
    }
    let gap = gap.max(0.0);
    let mut spans: Vec<_> = blockers
        .iter()
        .copied()
        .filter_map(|(first, second)| {
            if first.is_nan() || second.is_nan() {
                return None;
            }
            let start = first.min(second) - gap;
            let end = first.max(second) + gap;
            (end > min_bound && start < max_bound)
                .then(|| (start.max(min_bound), end.min(max_bound)))
        })
        .collect();
    spans.sort_unstable_by(|first, second| first.0.total_cmp(&second.0));

    let mut cursor = min_bound;
    let mut best = None;
    let mut distance = f32::INFINITY;
    for (start, end) in spans.into_iter().chain([(max_bound, max_bound)]) {
        if start - cursor >= need {
            let center = current_center.max(cursor + half).min(start - half);
            let delta = (center - current_center).abs();
            if best.is_none() || delta < distance {
                best = Some(center);
                distance = delta;
            }
        }
        cursor = cursor.max(end);
    }
    best
}

/// Waits for Windows radio enumeration; call from a service worker.
pub fn query_radios() -> RadioState {
    crate::on_winrt(|| {
        let mut result = RadioState::default();
        if let Ok(radios) = Radio::GetRadiosAsync().and_then(|operation| operation.get()) {
            for index in 0..radios.Size().unwrap_or(0) {
                let Ok(radio) = radios.GetAt(index) else {
                    continue;
                };
                let field = match radio.Kind() {
                    Ok(RadioKind::WiFi) => &mut result.wifi,
                    Ok(RadioKind::Bluetooth) => &mut result.bluetooth,
                    _ => continue,
                };
                if let Ok(state) = radio.State() {
                    *field = Some(field.unwrap_or(false) || state == NativeRadioState::On);
                }
            }
        }
        result
    })
    .unwrap_or_default()
}

pub fn set_wifi_enabled(on: bool) -> bool {
    set_radio_kind(RadioKind::WiFi, on)
}

pub fn set_bluetooth_enabled(on: bool) -> bool {
    set_radio_kind(RadioKind::Bluetooth, on)
}

fn set_radio_kind(kind: RadioKind, on: bool) -> bool {
    crate::on_winrt(move || {
        let _ = Radio::RequestAccessAsync().and_then(|op| op.get());
        let Ok(radios) = Radio::GetRadiosAsync().and_then(|op| op.get()) else {
            return false;
        };
        let target = if on {
            NativeRadioState::On
        } else {
            NativeRadioState::Off
        };
        let mut changed = false;
        for index in 0..radios.Size().unwrap_or(0) {
            let Ok(radio) = radios.GetAt(index) else {
                continue;
            };
            if radio.Kind() == Ok(kind)
                && radio.SetStateAsync(target).and_then(|op| op.get()).is_ok()
            {
                changed = true;
            }
        }
        changed
    })
    .unwrap_or(false)
}

/// Reads laptop internal display brightness (0..=100) via WMI `WmiMonitorBrightness`.
pub fn query_brightness() -> Option<u32> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightness | Select-Object -First 1).CurrentBrightness",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.trim().parse::<u32>().ok().map(|v| v.min(100))
}

/// Sets laptop internal display brightness (0..=100) via WMI `WmiMonitorBrightnessMethods`.
pub fn set_brightness(pct: u32) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let pct = pct.min(100);
    let script = format!(
        "(Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightnessMethods | Select-Object -First 1) | Invoke-CimMethod -MethodName WmiSetBrightness -Arguments @{{Timeout=0;Brightness={pct}}} | Out-Null"
    );
    std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_band_keeps_or_clamps_preferred_center() {
        assert_eq!(
            nearest_free_center(40.0, 10.0, 0.0, 100.0, &[], 0.0),
            Some(40.0)
        );
        assert_eq!(
            nearest_free_center(5.0, 10.0, 0.0, 100.0, &[], 0.0),
            Some(10.0)
        );
        assert_eq!(
            nearest_free_center(5.0, 0.0, 0.0, 100.0, &[(0.0, 100.0)], 3.0),
            Some(5.0)
        );
    }

    #[test]
    fn blocker_on_either_side_applies_gap() {
        assert_eq!(
            nearest_free_center(50.0, 10.0, 0.0, 100.0, &[(-5.0, 45.0)], 3.0),
            Some(58.0)
        );
        assert_eq!(
            nearest_free_center(50.0, 10.0, 0.0, 100.0, &[(55.0, 120.0)], 3.0),
            Some(42.0)
        );
    }

    #[test]
    fn repeated_winrt_radio_queries_do_not_crash() {
        let _ = query_radios();
        let _ = query_radios();
    }

    #[test]
    fn merges_touching_spans_and_prefers_lower_center_on_ties() {
        assert_eq!(
            nearest_free_center(50.0, 10.0, 0.0, 100.0, &[(60.0, 50.0), (40.0, 50.0)], 0.0),
            Some(30.0)
        );
        assert_eq!(
            nearest_free_center(50.0, 10.0, 0.0, 100.0, &[(0.0, 30.0), (25.0, 80.0)], 0.0),
            Some(90.0)
        );
    }

    #[test]
    fn returns_none_without_a_large_enough_span() {
        assert_eq!(
            nearest_free_center(50.0, 10.0, 0.0, 100.0, &[(10.0, 90.0)], 0.0),
            None
        );
        assert_eq!(
            nearest_free_center(50.0, 10.0, 0.0, 100.0, &[(0.0, 100.0)], 0.0),
            None
        );
        assert_eq!(nearest_free_center(50.0, 51.0, 0.0, 100.0, &[], 0.0), None);
    }
}
