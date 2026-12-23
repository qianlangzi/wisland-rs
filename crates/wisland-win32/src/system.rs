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

pub fn wait_for_process_exit(pid: u32, timeout_ms: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    if pid == 0 {
        return;
    }
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(handle, timeout_ms);
            let _ = CloseHandle(handle);
        }
    }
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
    pub is_non_topmost_app: bool,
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

fn classify_window_state(style: u32, rect: RECT, monitor: RECT, work: RECT) -> (bool, bool) {
    let has_maximize = style & WS_MAXIMIZE.0 != 0;
    let has_window_frame = (style & WS_CAPTION.0 == WS_CAPTION.0)
        || (style & (WS_THICKFRAME.0 | WS_MAXIMIZEBOX.0) != 0);
    let covers_monitor = rect.left <= monitor.left
        && rect.top <= monitor.top
        && rect.right >= monitor.right
        && rect.bottom >= monitor.bottom;
    let work_smaller_than_monitor = work.left > monitor.left
        || work.top > monitor.top
        || work.right < monitor.right
        || work.bottom < monitor.bottom;
    let covers_work = work_smaller_than_monitor
        && rect.left <= work.left + 2
        && rect.top <= work.top + 2
        && rect.right >= work.right - 2
        && rect.bottom >= work.bottom - 2;

    if has_maximize && (has_window_frame || !covers_monitor) {
        (true, false)
    } else if covers_monitor {
        (false, true)
    } else if covers_work {
        (true, false)
    } else {
        (false, false)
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
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut rect = RECT::default();
        if GetMonitorInfoW(monitor, &mut info).as_bool() && GetWindowRect(fg, &mut rect).is_ok() {
            let (is_maximized, is_fullscreen) =
                classify_window_state(style, rect, info.rcMonitor, info.rcWork);
            state.is_maximized = is_maximized;
            state.is_fullscreen = is_fullscreen;
        }
        state.is_non_topmost_app = !state.is_fullscreen && ex & WS_EX_TOPMOST.0 == 0;
        state
    }
}

// WS_EX_TOPMOST can remain set even when a regular app is above the island.
// Compare just these two windows, ignoring other islands and topmost overlays.
pub(crate) fn is_above(candidate: HWND, island: HWND) -> bool {
    struct Scan {
        candidate: HWND,
        island: HWND,
        above: bool,
    }

    unsafe extern "system" fn visit(hwnd: HWND, context: LPARAM) -> BOOL {
        let scan = unsafe { &mut *(context.0 as *mut Scan) };
        if hwnd == scan.island {
            return false.into();
        }
        if hwnd == scan.candidate {
            scan.above = true;
            return false.into();
        }
        true.into()
    }

    let mut scan = Scan {
        candidate,
        island,
        above: false,
    };
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM((&mut scan as *mut Scan) as isize));
    }
    scan.above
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
            if hwnd.0 as isize == scan.self_hwnd
                || !IsWindowVisible(hwnd).as_bool()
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
/// Queries display brightness (0..=100) via native in-process COM WMI (`ROOT\WMI`),
/// falling back to DDC/CI (`dxva2`) for external desktop monitors.
pub fn query_brightness() -> Option<u32> {
    query_brightness_wmi().or_else(query_brightness_ddcci)
}

/// Sets display brightness (0..=100) via native in-process COM WMI (`ROOT\WMI`),
/// falling back to DDC/CI (`dxva2`) for external desktop monitors.
pub fn set_brightness(pct: u32) -> bool {
    let pct = pct.min(100);
    set_brightness_wmi(pct) || set_brightness_ddcci(pct)
}

fn with_wmi_services<T>(
    f: impl FnOnce(&windows::Win32::System::Wmi::IWbemServices) -> Option<T>,
) -> Option<T> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
        RPC_C_IMP_LEVEL_IMPERSONATE,
    };
    use windows::Win32::System::Wmi::{IWbemLocator, WbemLocator};
    use windows::core::BSTR;
    const RPC_C_AUTHN_WINNT: u32 = 10;
    const RPC_C_AUTHZ_NONE: u32 = 0;

    unsafe {
        let com_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let needs_uninit = com_hr.is_ok();
        let res = (|| -> Option<T> {
            let locator: IWbemLocator =
                CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
            let services = locator
                .ConnectServer(
                    &BSTR::from("ROOT\\WMI"),
                    &BSTR::new(),
                    &BSTR::new(),
                    &BSTR::new(),
                    0,
                    &BSTR::new(),
                    None,
                )
                .ok()?;
            let _ = CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                None,
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            );
            f(&services)
        })();
        if needs_uninit {
            CoUninitialize();
        }
        res
    }
}

fn query_brightness_wmi() -> Option<u32> {
    use windows::Win32::System::Wmi::{
        IWbemClassObject, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE,
    };
    use windows::core::{BSTR, VARIANT, w};

    with_wmi_services(|services| unsafe {
        let enumerator = services
            .CreateInstanceEnum(
                &BSTR::from("WmiMonitorBrightness"),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
            .ok()?;
        let mut objs: [Option<IWbemClassObject>; 1] = [None];
        let mut returned = 0u32;
        if enumerator
            .Next(WBEM_INFINITE, &mut objs, &mut returned)
            .is_err()
            || returned == 0
        {
            return None;
        }
        let obj = objs[0].as_ref()?;
        let mut val = VARIANT::default();
        obj.Get(w!("CurrentBrightness"), 0, &mut val, None, None)
            .ok()?;
        let raw = u32::try_from(&val)
            .or_else(|_| i32::try_from(&val).map(|v| v.max(0) as u32))
            .ok()
            .or_else(|| val.to_string().trim().parse::<u32>().ok())?;
        Some(raw.min(100))
    })
}

fn set_brightness_wmi(pct: u32) -> bool {
    set_brightness_wmi_result(pct).is_ok()
}

fn set_brightness_wmi_result(pct: u32) -> Result<(), String> {
    use windows::Win32::System::Wmi::{
        IWbemClassObject, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE,
    };
    use windows::core::{BSTR, VARIANT, w};

    with_wmi_services(|services| unsafe {
        let class_name = BSTR::from("WmiMonitorBrightnessMethods");
        let enumerator = match services.CreateInstanceEnum(
            &class_name,
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        ) {
            Ok(e) => e,
            Err(e) => return Some(Err(format!("CreateInstanceEnum: {e}"))),
        };

        let mut class_obj: Option<IWbemClassObject> = None;
        if let Err(e) = services.GetObject(
            &class_name,
            Default::default(),
            None,
            Some(&mut class_obj),
            None,
        ) {
            return Some(Err(format!("GetObject: {e}")));
        }
        let Some(class_obj) = class_obj else {
            return Some(Err("GetObject returned None".into()));
        };

        let mut in_params_def: Option<IWbemClassObject> = None;
        if let Err(e) = class_obj.GetMethod(
            w!("WmiSetBrightness"),
            0,
            &mut in_params_def,
            std::ptr::null_mut(),
        ) {
            return Some(Err(format!("GetMethod: {e}")));
        }
        let Some(in_params_def) = in_params_def else {
            return Some(Err("GetMethod returned None".into()));
        };

        let mut succeeded = false;
        let mut last_err = String::from("no WmiMonitorBrightnessMethods instances");
        loop {
            let mut objs: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0u32;
            if enumerator
                .Next(WBEM_INFINITE, &mut objs, &mut returned)
                .is_err()
                || returned == 0
            {
                break;
            }
            let Some(instance) = objs[0].as_ref() else {
                continue;
            };
            let mut path_var = VARIANT::default();
            if let Err(e) = instance.Get(w!("__RELPATH"), 0, &mut path_var, None, None) {
                last_err = format!("Get(__RELPATH): {e}");
                continue;
            }
            let Ok(rel_path) = BSTR::try_from(&path_var) else {
                last_err = "BSTR::try_from(__RELPATH) failed".into();
                continue;
            };
            let in_params = match in_params_def.SpawnInstance(0) {
                Ok(p) => p,
                Err(e) => {
                    last_err = format!("SpawnInstance: {e}");
                    continue;
                }
            };
            // WMI COM Automation requires VT_I4 (i32) for uint32 properties and VT_UI1 (u8) for uint8.
            let timeout_var = VARIANT::from(0i32);
            let brightness_var = VARIANT::from(pct.min(100) as u8);
            if let Err(e) = in_params.Put(w!("Timeout"), 0, &timeout_var, 0) {
                last_err = format!("Put(Timeout): {e}");
                continue;
            }
            if let Err(e) = in_params.Put(w!("Brightness"), 0, &brightness_var, 0) {
                last_err = format!("Put(Brightness): {e}");
                continue;
            }
            match services.ExecMethod(
                &rel_path,
                &BSTR::from("WmiSetBrightness"),
                Default::default(),
                None,
                &in_params,
                None,
                None,
            ) {
                Ok(()) => succeeded = true,
                Err(e) => last_err = format!("ExecMethod: {e}"),
            }
        }
        Some(if succeeded { Ok(()) } else { Err(last_err) })
    })
    .unwrap_or_else(|| Err("with_wmi_services failed".into()))
}

fn with_primary_physical_monitor<T>(
    f: impl FnOnce(windows::Win32::Foundation::HANDLE) -> Option<T>,
) -> Option<T> {
    use windows::Win32::Devices::Display::{
        DestroyPhysicalMonitors, GetNumberOfPhysicalMonitorsFromHMONITOR,
        GetPhysicalMonitorsFromHMONITOR, PHYSICAL_MONITOR,
    };
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};

    unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        if hmon.is_invalid() {
            return None;
        }
        let mut count = 0u32;
        if GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count).is_err() || count == 0 {
            return None;
        }
        let mut monitors = vec![PHYSICAL_MONITOR::default(); count as usize];
        if GetPhysicalMonitorsFromHMONITOR(hmon, &mut monitors).is_err() {
            return None;
        }
        let result = f(monitors[0].hPhysicalMonitor);
        let _ = DestroyPhysicalMonitors(&monitors);
        result
    }
}

fn query_brightness_ddcci() -> Option<u32> {
    use windows::Win32::Devices::Display::GetMonitorBrightness;
    with_primary_physical_monitor(|handle| unsafe {
        let (mut min_b, mut cur_b, mut max_b) = (0u32, 0u32, 0u32);
        if GetMonitorBrightness(handle, &mut min_b, &mut cur_b, &mut max_b) == 0 || max_b <= min_b {
            return None;
        }
        let pct =
            ((cur_b.saturating_sub(min_b)) as f32 / (max_b - min_b) as f32 * 100.0).round() as u32;
        Some(pct.min(100))
    })
}

fn set_brightness_ddcci(pct: u32) -> bool {
    use windows::Win32::Devices::Display::{GetMonitorBrightness, SetMonitorBrightness};
    with_primary_physical_monitor(|handle| unsafe {
        let (mut min_b, mut cur_b, mut max_b) = (0u32, 0u32, 0u32);
        if GetMonitorBrightness(handle, &mut min_b, &mut cur_b, &mut max_b) == 0 || max_b <= min_b {
            return None;
        }
        let target =
            min_b + ((max_b - min_b) as f32 * (pct.min(100) as f32 / 100.0)).round() as u32;
        Some(SetMonitorBrightness(handle, target.clamp(min_b, max_b)) != 0)
    })
    .unwrap_or(false)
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
    fn wmi_brightness_roundtrip_preserves_current_level() {
        if let Some(cur) = query_brightness_wmi() {
            let t0 = std::time::Instant::now();
            set_brightness_wmi_result(cur).expect("WmiSetBrightness should succeed");
            eprintln!("WMI brightness={cur} set in {:?}", t0.elapsed());
        }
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

    #[test]
    fn frameless_maximized_client_with_autohide_taskbar_is_maximized_not_fullscreen() {
        let mon = RECT {
            left: 0,
            top: 0,
            right: 1536,
            bottom: 960,
        };
        let rect = RECT {
            left: -7,
            top: -7,
            right: 1542,
            bottom: 966,
        };
        // DingTalk / custom-titlebar clients: WS_MAXIMIZE | WS_THICKFRAME | WS_MAXIMIZEBOX, no WS_CAPTION.
        let style =
            WS_VISIBLE.0 | WS_MAXIMIZE.0 | WS_THICKFRAME.0 | WS_MAXIMIZEBOX.0 | WS_SYSMENU.0;
        assert_eq!(classify_window_state(style, rect, mon, mon), (true, false));

        // True borderless fullscreen (games / F11): WS_POPUP without frame/maximizebox.
        let fs_style = WS_VISIBLE.0 | WS_POPUP.0;
        assert_eq!(
            classify_window_state(fs_style, mon, mon, mon),
            (false, true)
        );

        // Simulated maximize filling rcWork without WS_MAXIMIZE when taskbar is visible.
        let work = RECT {
            left: 0,
            top: 0,
            right: 1536,
            bottom: 912,
        };
        assert_eq!(
            classify_window_state(WS_VISIBLE.0 | WS_POPUP.0, work, mon, work),
            (true, false)
        );
    }
}
