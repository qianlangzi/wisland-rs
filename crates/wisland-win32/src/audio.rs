use std::cell::Cell;
use std::ptr::null;
use std::time::Instant;

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};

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
            Ok(AudioStatus {
                volume: unit_level(volume.GetMasterVolumeLevelScalar()?),
                muted: volume.GetMute()?.as_bool(),
            })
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

fn with_default_endpoint<T>(read: impl FnOnce(IMMDevice) -> windows::core::Result<T>) -> Option<T> {
    struct Apartment(bool);
    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    unsafe {
        let result = CoInitializeEx(None, COINIT_MULTITHREADED);
        if result.is_err() && result != RPC_E_CHANGED_MODE {
            return None;
        }
        let _apartment = Apartment(result.is_ok());
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        read(enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?).ok()
    }
}
