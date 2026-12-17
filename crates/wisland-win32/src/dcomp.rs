use std::ffi::c_void;

use windows::Win32::{
    Foundation::HWND,
    Graphics::{
        DirectComposition::{
            DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
        },
        Dxgi::{IDXGIDevice, IDXGISwapChain1},
    },
};
use windows::core::Interface;

use crate::Win32Error;

pub struct DirectCompositionHost {
    visual: IDCompositionVisual,
    _target: IDCompositionTarget,
    device: IDCompositionDevice,
}

impl DirectCompositionHost {
    pub fn new(hwnd: isize) -> Result<Self, Win32Error> {
        unsafe {
            let device: IDCompositionDevice = DCompositionCreateDevice(None::<&IDXGIDevice>)?;
            let target = device.CreateTargetForHwnd(HWND(hwnd as *mut _), true)?;
            let visual = device.CreateVisual()?;
            target.SetRoot(&visual)?;
            device.Commit()?;
            Ok(Self {
                visual,
                _target: target,
                device,
            })
        }
    }

    /// Borrows the root visual's COM pointer without incrementing its reference count.
    pub fn visual_ptr(&self) -> *mut c_void {
        self.visual.as_raw()
    }

    pub fn commit(&self) -> Result<(), Win32Error> {
        unsafe { self.device.Commit() }.map_err(Into::into)
    }

    /// Publish the first completed frame and its pixel offset in one DComp transaction.
    pub fn present_at(
        &self,
        chain: &IDXGISwapChain1,
        (x, y): (u32, u32),
    ) -> windows::core::Result<()> {
        unsafe {
            self.visual.SetOffsetX2(x as f32)?;
            self.visual.SetOffsetY2(y as f32)?;
            self.visual.SetContent(chain)?;
            self.device.Commit()
        }
    }
}
