use super::{WinEvent, WindowState, dropped_paths};

#[test]
fn island_accepts_ole_drops_without_clipboard_access() {
    let island = super::IslandWindow::new(240.0, 36.0, "Wisland OLE test").unwrap();
    assert!(island.ole_drop);
}
use std::{
    cell::Cell,
    rc::{Rc, Weak},
};
use windows::{
    Win32::{
        Foundation::{HWND, POINTL},
        System::{
            Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL},
            DataExchange::RegisterClipboardFormatW,
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Ole::*,
            SystemServices::MODIFIERKEYS_FLAGS,
        },
        UI::Shell::HDROP,
    },
    core::{Result, implement, w},
};

#[implement(IDropTarget)]
struct Target {
    owner: Weak<WindowState>,
    eligible: Cell<bool>,
    url: u16,
}

pub(super) fn register(state: &Rc<WindowState>) -> bool {
    unsafe {
        if OleInitialize(None).is_err() {
            return false;
        }
        let target: IDropTarget = Target {
            owner: Rc::downgrade(state),
            eligible: Cell::new(false),
            url: RegisterClipboardFormatW(w!("UniformResourceLocatorW")) as u16,
        }
        .into();
        if RegisterDragDrop(state.hwnd.get(), &target).is_ok() {
            return true;
        }
        OleUninitialize();
        false
    }
}

pub(super) fn unregister(hwnd: HWND) {
    unsafe {
        let _ = RevokeDragDrop(hwnd);
        OleUninitialize();
    }
}

fn format(id: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: id,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    }
}

fn data_event(data: &IDataObject, id: u16) -> Option<WinEvent> {
    unsafe {
        let mut stg = data.GetData(&format(id)).ok()?;
        let mem = stg.u.hGlobal;
        let event = if stg.tymed != TYMED_HGLOBAL.0 as u32 || mem.is_invalid() {
            None
        } else if id == CF_HDROP.0 {
            let paths = dropped_paths(HDROP(mem.0));
            (!paths.is_empty()).then_some(WinEvent::FilesDropped(paths))
        } else {
            let len = GlobalSize(mem) / 2;
            if len == 0 || len > 8 * 1024 * 1024 {
                None
            } else {
                let ptr = GlobalLock(mem).cast::<u16>();
                if ptr.is_null() {
                    None
                } else {
                    let buf = std::slice::from_raw_parts(ptr, len);
                    let end = buf.iter().position(|c| *c == 0).unwrap_or(len);
                    let value = String::from_utf16_lossy(&buf[..end]);
                    let _ = GlobalUnlock(mem);
                    (!value.trim().is_empty()).then_some(WinEvent::TextDropped(value))
                }
            }
        };
        ReleaseStgMedium(&mut stg);
        event
    }
}

impl Target_Impl {
    fn formats(&self) -> impl Iterator<Item = u16> {
        [CF_HDROP.0, self.url, CF_UNICODETEXT.0]
            .into_iter()
            .filter(|id| *id != 0)
    }
    fn accept(&self, effect: *mut DROPEFFECT) -> bool {
        let Some(effect) = (unsafe { effect.as_mut() }) else {
            return false;
        };
        let allowed = self.eligible.get()
            && effect.0 & DROPEFFECT_COPY.0 != 0
            && self.owner.upgrade().is_some_and(|s| !s.passthrough.get());
        *effect = if allowed {
            DROPEFFECT_COPY
        } else {
            DROPEFFECT_NONE
        };
        allowed
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Option<&IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        _: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.eligible.set(data.is_some_and(|d| {
            self.formats()
                .any(|id| unsafe { d.QueryGetData(&format(id)).is_ok() })
        }));
        self.accept(effect);
        Ok(())
    }
    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.accept(effect);
        Ok(())
    }
    fn DragLeave(&self) -> Result<()> {
        self.eligible.set(false);
        Ok(())
    }
    fn Drop(
        &self,
        data: Option<&IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        _: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        if self.accept(effect) {
            if let Some(owner) = self.owner.upgrade()
                && let Some(event) =
                    data.and_then(|d| self.formats().find_map(|id| data_event(d, id)))
            {
                owner.events.borrow_mut().push(event);
            } else {
                unsafe { *effect = DROPEFFECT_NONE }
            }
        }
        self.eligible.set(false);
        Ok(())
    }
}
