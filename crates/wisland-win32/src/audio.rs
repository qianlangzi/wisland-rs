use std::cell::Cell;
use std::ptr::null;
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
    mpsc,
};
use std::time::Duration;
use std::time::Instant;

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};

mod watch;
pub use watch::VolumeWatch;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioStatus {
    pub volume: f32,
    pub muted: bool,
}

#[derive(Default)]
pub struct AudioEndpoint {
    last_peak: Cell<Option<(Instant, f32)>>,
}

impl AudioEndpoint {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn volume_status(&self) -> Option<AudioStatus> {
        with_default_endpoint(|device| unsafe {
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            read_status(&volume)
        })
    }

    pub fn set_volume(&self, volume: f32) -> bool {
        volume.is_finite()
            && with_default_endpoint(|device| unsafe {
                let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
                endpoint.SetMasterVolumeLevelScalar(unit_level(volume), null())
            })
            .is_some()
    }

    pub fn set_muted(&self, muted: bool) -> bool {
        with_default_endpoint(|device| unsafe {
            let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            endpoint.SetMute(muted, null())
        })
        .is_some()
    }

    pub fn peak(&self) -> f32 {
        let Some(raw) = with_default_endpoint(|device| unsafe {
            let meter: IAudioMeterInformation = device.Activate(CLSCTX_ALL, None)?;
            meter.GetPeakValue()
        })
        .filter(|value| value.is_finite()) else {
            self.last_peak.set(None);
            return 0.0;
        };
        let raw = unit_level(raw);
        let now = Instant::now();
        let peak = self.last_peak.get().map_or(raw, |(stamp, previous)| {
            let decay = (-now.duration_since(stamp).as_secs_f32() / 0.12).exp();
            raw.max(raw + (previous - raw) * decay)
        });
        self.last_peak.set(Some((now, peak)));
        peak
    }
}

fn unit_level(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

// Some players have an audible WASAPI stream but no Windows media controls.
// Ignore silent browser renderers, muted sessions and system notifications.
pub(crate) fn audible_process() -> Option<String> {
    use windows::Win32::Media::Audio::{
        AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, ISimpleAudioVolume,
    };
    use windows::core::Interface;
    with_default_endpoint(|device| unsafe {
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        let mut loudest = 0.001;
        let mut process = None;
        for i in 0..sessions.GetCount()? {
            let Ok(control) = sessions
                .GetSession(i)
                .and_then(|s| s.cast::<IAudioSessionControl2>())
            else {
                continue;
            };
            if control.GetState() != Ok(AudioSessionStateActive)
                || control.IsSystemSoundsSession() == windows::Win32::Foundation::S_OK
            {
                continue;
            }
            let Ok(pid) = control.GetProcessId() else {
                continue;
            };
            if pid == 0 || pid == std::process::id() {
                continue;
            }
            let Ok(meter) = control.cast::<IAudioMeterInformation>() else {
                continue;
            };
            let Ok(peak) = meter.GetPeakValue() else {
                continue;
            };
            if peak <= loudest || !peak.is_finite() {
                continue;
            }
            if let Ok(volume) = control.cast::<ISimpleAudioVolume>()
                && (volume.GetMute().is_ok_and(|v| v.as_bool())
                    || volume.GetMasterVolume() == Ok(0.))
            {
                continue;
            }
            if let Some(path) = crate::notify::exe_path_of_pid(pid)
                && let Some(name) = std::path::Path::new(&path)
                    .file_stem()
                    .and_then(|name| name.to_str())
            {
                loudest = peak;
                process = Some(name.to_owned());
            }
        }
        Ok(process)
    })
    .flatten()
}

/// A single player's own stream. Keep these interfaces on the media worker's MTA.
pub(crate) struct PlayerMeter {
    meter: IAudioMeterInformation,
    volume: windows::Win32::Media::Audio::ISimpleAudioVolume,
    session: windows::Win32::Media::Audio::IAudioSessionControl2,
}

impl PlayerMeter {
    pub(crate) fn open(exe: &str) -> Option<Self> {
        use windows::Win32::Media::Audio::{
            AudioSessionStateActive, AudioSessionStateExpired, IAudioSessionControl2,
            IAudioSessionManager2,
        };
        use windows::core::Interface;
        with_default_endpoint(|device| unsafe {
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            let mut active = None;
            let mut active_count = 0usize;
            let mut inactive = None;
            let mut inactive_count = 0usize;
            for i in 0..sessions.GetCount()? {
                let Ok(session) = sessions
                    .GetSession(i)
                    .and_then(|s| s.cast::<IAudioSessionControl2>())
                else {
                    continue;
                };
                let Ok(state) = session.GetState() else {
                    continue;
                };
                if state == AudioSessionStateExpired {
                    continue;
                }
                let Ok(pid) = session.GetProcessId() else {
                    continue;
                };
                let Some(path) = crate::notify::exe_path_of_pid(pid) else {
                    continue;
                };
                if !std::path::Path::new(&path)
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case(exe))
                {
                    continue;
                }
                let meter = Self {
                    meter: session.cast()?,
                    volume: session.cast()?,
                    session,
                };
                if state == AudioSessionStateActive {
                    active_count += 1;
                    if active_count > 1 {
                        // Multiple active streams are ambiguous. Fall back to SMTC.
                        return Ok(None);
                    }
                    active = Some(meter);
                } else {
                    inactive_count += 1;
                    if inactive_count == 1 {
                        inactive = Some(meter);
                    }
                }
            }
            if active_count == 1 {
                Ok(active)
            } else if inactive_count == 1 {
                Ok(inactive)
            } else {
                Ok(None)
            }
        })
        .flatten()
    }

    pub(crate) fn is_live(&self) -> bool {
        use windows::Win32::Media::Audio::AudioSessionStateExpired;
        unsafe {
            self.session
                .GetState()
                .is_ok_and(|state| state != AudioSessionStateExpired)
        }
    }

    pub(crate) fn audible(&self) -> Option<bool> {
        use windows::Win32::Media::Audio::{AudioSessionStateActive, AudioSessionStateInactive};
        unsafe {
            if self.volume.GetMute().ok()?.as_bool() || self.volume.GetMasterVolume().ok()? <= 0.0 {
                return None;
            }
            match self.session.GetState().ok()? {
                state if state == AudioSessionStateInactive => Some(false),
                state if state == AudioSessionStateActive => {
                    let peak = self.meter.GetPeakValue().ok()?;
                    peak.is_finite().then_some(peak > 0.00001)
                }
                _ => None,
            }
        }
    }
}

/// Sample on a dedicated COM apartment. The UI never waits for the endpoint,
/// and a capacity-one channel stops polling when no frame needs audio.
pub struct PeakMonitor {
    demand: mpsc::SyncSender<()>,
    latest: Arc<AtomicU32>,
}

impl PeakMonitor {
    pub fn start() -> Self {
        let (demand, requests) = mpsc::sync_channel(1);
        let latest = Arc::new(AtomicU32::new(0));
        let output = latest.clone();
        std::thread::spawn(move || {
            while requests.recv().is_ok() {
                let connected = with_default_endpoint(|device| unsafe {
                    let meter: IAudioMeterInformation = device.Activate(CLSCTX_ALL, None)?;
                    let opened = Instant::now();
                    let mut last_request = opened;
                    let mut level = 0f32;
                    // Rebind periodically to follow a change of default output.
                    while opened.elapsed() < Duration::from_secs(3)
                        && last_request.elapsed() < Duration::from_millis(350)
                    {
                        let raw = unit_level(meter.GetPeakValue()?);
                        level = raw.max(level * 0.87);
                        output.store(level.to_bits(), Ordering::Relaxed);
                        std::thread::sleep(Duration::from_millis(15));
                        match requests.try_recv() {
                            Ok(()) => last_request = Instant::now(),
                            Err(mpsc::TryRecvError::Disconnected) => break,
                            Err(mpsc::TryRecvError::Empty) => {}
                        }
                    }
                    Ok(())
                });
                if connected.is_none() {
                    output.store(0, Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        });
        Self { demand, latest }
    }
    pub fn sample(&self) -> f32 {
        let _ = self.demand.try_send(());
        f32::from_bits(self.latest.load(Ordering::Relaxed))
    }
}

fn read_status(volume: &IAudioEndpointVolume) -> windows::core::Result<AudioStatus> {
    unsafe {
        Ok(AudioStatus {
            volume: unit_level(volume.GetMasterVolumeLevelScalar()?),
            muted: volume.GetMute()?.as_bool(),
        })
    }
}

struct Apartment(bool);
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn enter_apartment() -> Option<Apartment> {
    let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    (result.is_ok() || result == RPC_E_CHANGED_MODE).then(|| Apartment(result.is_ok()))
}

fn with_default_endpoint<T>(read: impl FnOnce(IMMDevice) -> windows::core::Result<T>) -> Option<T> {
    let _apartment = enter_apartment()?;
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        read(enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?).ok()
    }
}
