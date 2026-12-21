use super::{
    Apartment, AudioStatus, CLSCTX_ALL, CoCreateInstance, IAudioEndpointVolume,
    IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender, enter_apartment, read_status,
};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
use windows::{
    Win32::{
        Media::Audio::{
            AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, EDataFlow, ERole,
            Endpoints::{IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl},
            IMMNotificationClient, IMMNotificationClient_Impl,
        },
        System::Com::CoTaskMemFree,
        UI::Shell::PropertiesSystem::PROPERTYKEY,
    },
    core::{Interface, PCWSTR, Result, implement},
};

const LEVEL: u8 = 1;
const OUTPUT: u8 = 2;

// COM can deliver callbacks on other threads. Do not query, unregister or
// touch UI state there. One wake is enough for a burst of volume changes.
#[implement(IAudioEndpointVolumeCallback, IMMNotificationClient)]
struct Notifications {
    hwnd: isize,
    pending: Arc<AtomicU8>,
}

impl Notifications {
    fn signal(&self, change: u8) {
        if self.pending.fetch_or(change, Ordering::Release) == 0 {
            crate::IslandWindow::wake_for_redraw(self.hwnd);
        }
    }
}

impl IAudioEndpointVolumeCallback_Impl for Notifications_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        self.signal(LEVEL);
        Ok(())
    }
}

impl IMMNotificationClient_Impl for Notifications_Impl {
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eConsole {
            self.signal(OUTPUT);
        }
        Ok(())
    }
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

pub struct VolumeWatch {
    devices: IMMDeviceEnumerator,
    device_events: IMMNotificationClient,
    levels: IAudioEndpointVolumeCallback,
    endpoint: IAudioEndpointVolume,
    id: Vec<u16>,
    pending: Arc<AtomicU8>,
    // Keep COM initialized until after the last interface has been released.
    _apartment: Apartment,
}

impl VolumeWatch {
    pub fn start(hwnd: isize) -> Option<Self> {
        let apartment = enter_apartment()?;
        let pending = Arc::new(AtomicU8::new(0));
        let levels: IAudioEndpointVolumeCallback = Notifications {
            hwnd,
            pending: pending.clone(),
        }
        .into();
        let device_events: IMMNotificationClient = levels.cast().ok()?;
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let id = device_id(&device)?;
            let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
            devices
                .RegisterEndpointNotificationCallback(&device_events)
                .ok()?;
            if endpoint.RegisterControlChangeNotify(&levels).is_err() {
                let _ = devices.UnregisterEndpointNotificationCallback(&device_events);
                return None;
            }
            Some(Self {
                devices,
                device_events,
                levels,
                endpoint,
                id,
                pending,
                _apartment: apartment,
            })
        }
    }

    pub fn changed(&self) -> bool {
        self.pending.load(Ordering::Acquire) != 0
    }

    /// None asks the UI thread to rebind, including after an audio service restart.
    pub fn read(&self, verify_default: bool) -> Option<AudioStatus> {
        if self.pending.swap(0, Ordering::AcqRel) & OUTPUT != 0 {
            return None;
        }
        if verify_default {
            let device = unsafe { self.devices.GetDefaultAudioEndpoint(eRender, eConsole) }.ok()?;
            if device_id(&device)? != self.id {
                return None;
            }
        }
        read_status(&self.endpoint).ok()
    }
}

fn device_id(device: &super::IMMDevice) -> Option<Vec<u16>> {
    unsafe {
        let id = device.GetId().ok()?;
        let value = id.as_wide().to_vec();
        CoTaskMemFree(Some(id.as_ptr().cast()));
        Some(value)
    }
}

impl Drop for VolumeWatch {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .devices
                .UnregisterEndpointNotificationCallback(&self.device_events);
            let _ = self.endpoint.UnregisterControlChangeNotify(&self.levels);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_switch_survives_coalesced_volume_events() {
        let pending = Arc::new(AtomicU8::new(0));
        let levels: IAudioEndpointVolumeCallback = Notifications {
            hwnd: 0,
            pending: pending.clone(),
        }
        .into();
        let devices: IMMNotificationClient = levels.cast().unwrap();
        unsafe {
            devices
                .OnDefaultDeviceChanged(
                    windows::Win32::Media::Audio::eCapture,
                    eConsole,
                    PCWSTR::null(),
                )
                .unwrap();
            assert_eq!(pending.load(Ordering::Acquire), 0);
            let mut sample = AUDIO_VOLUME_NOTIFICATION_DATA::default();
            levels.OnNotify(&mut sample).unwrap();
            devices
                .OnDefaultDeviceChanged(eRender, eConsole, PCWSTR::null())
                .unwrap();
            levels.OnNotify(&mut sample).unwrap();
        }
        assert_eq!(pending.load(Ordering::Acquire), LEVEL | OUTPUT);
    }
}
