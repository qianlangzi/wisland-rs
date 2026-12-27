//! The island's original HWND owns input, focus and capture. Its owned popup
//! draws the entire antialiased surface and always passes pointer events through.
use super::{IslandWindow, PhysicalDpiContext, WINDOW_CLASS};
use crate::Win32Error;
use windows::{
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, POINT},
        Graphics::Gdi::{
            CombineRgn, CreatePolygonRgn, CreateRectRgn, HRGN, RGN_ERROR, RGN_OR, SetWindowRgn,
            WINDING,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::Owned,
};
use wisland_core::{
    shape::{PathCmd, flatten_path},
    state::IslandPaths,
};

impl IslandWindow {
    pub fn new_island(
        width: f32,
        height: f32,
        title: &str,
        composition: bool,
    ) -> Result<Self, Win32Error> {
        let _dpi = PhysicalDpiContext::enter();
        let window = Self::new(width, height, title)?;
        let (w, h) = window.physical_size();
        // Ownership keeps the popup above the input window and destroys both
        // together. Only the owner has WindowState, OLE and shell registrations.
        let mut style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        if composition {
            style |= WS_EX_NOREDIRECTIONBITMAP;
        }
        unsafe {
            let visual = CreateWindowExW(
                style,
                WINDOW_CLASS,
                None,
                WS_POPUP,
                0,
                0,
                w as i32,
                h as i32,
                window.state.hwnd.get(),
                None,
                HINSTANCE(GetModuleHandleW(None)?.0),
                None,
            )?;
            if composition {
                // The software renderer supplies alpha via UpdateLayeredWindow,
                // which cannot be mixed with SetLayeredWindowAttributes.
                SetLayeredWindowAttributes(visual, COLORREF(0), 255, LWA_ALPHA)?;
            }
            window.state.visual.set(visual);
        }
        Ok(window)
    }

    pub(super) fn visual_handle(&self) -> HWND {
        let visual = self.state.visual.get();
        if visual.is_invalid() {
            self.state.hwnd.get()
        } else {
            visual
        }
    }

    pub fn visual_hwnd(&self) -> isize {
        self.visual_handle().0 as isize
    }

    pub fn set_input_region(&self, paths: IslandPaths) -> Result<(), Win32Error> {
        let dpi = self.dpi_scale();
        let mut input = self.input.borrow_mut();
        if input.dpi == dpi && input.paths == paths {
            return Ok(());
        }
        if !self.state.passthrough.get() {
            apply_region(self.state.hwnd.get(), Some(&paths), dpi)?;
        }
        input.paths = paths;
        input.dpi = dpi;
        Ok(())
    }

    pub fn set_passthrough(&self, on: bool) {
        if self.state.passthrough.get() == on {
            return;
        }
        let input = self.input.borrow();
        let paths = (!on && input.dpi > 0.).then_some(&input.paths);
        if let Err(error) = apply_region(self.state.hwnd.get(), paths, self.dpi_scale()) {
            tracing::warn!(%error, "failed to toggle island pass-through");
            return;
        }
        self.state.passthrough.set(on);
    }
}

pub(super) fn sync_bounds(visual: HWND, pos: &WINDOWPOS) {
    let flags = pos.flags & (SWP_NOMOVE | SWP_NOSIZE);
    unsafe {
        let _ = SetWindowPos(
            visual,
            None,
            pos.x,
            pos.y,
            pos.cx,
            pos.cy,
            flags | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOCOPYBITS,
        );
    }
}

#[derive(Default)]
pub(super) struct InputRegion {
    paths: IslandPaths,
    dpi: f32,
}

fn polygon(path: &[PathCmd], dpi: f32) -> Result<Owned<HRGN>, Win32Error> {
    let points: Vec<_> = flatten_path(path, 0.25 / dpi)
        .into_iter()
        .map(|p| POINT {
            x: (p.x * dpi).round() as i32,
            y: (p.y * dpi).round() as i32,
        })
        .collect();
    if points.len() < 3 {
        return Err(Win32Error::InputRegion);
    }
    let region = unsafe { CreatePolygonRgn(&points, WINDING) };
    if region.is_invalid() {
        return Err(Win32Error::InputRegion);
    }
    Ok(unsafe { Owned::new(region) })
}

fn apply_region(hwnd: HWND, paths: Option<&IslandPaths>, dpi: f32) -> Result<(), Win32Error> {
    unsafe {
        let region = if let Some(paths) = paths {
            let body = polygon(&paths.body, dpi)?;
            for path in paths.neck.iter().chain(&paths.drip) {
                let part = polygon(path, dpi)?;
                if CombineRgn(*body, *body, *part, RGN_OR) == RGN_ERROR {
                    return Err(Win32Error::InputRegion);
                }
            }
            body
        } else {
            // A null HRGN restores the entire rectangle. An empty one hits nothing.
            Owned::new(CreateRectRgn(0, 0, 0, 0))
        };
        if region.is_invalid() || SetWindowRgn(hwnd, *region, false) == 0 {
            return Err(Win32Error::InputRegion);
        }
        std::mem::forget(region); // SetWindowRgn took ownership.
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::RECT;
    use wisland_core::shape::{RectF, body_path};

    fn square(x: f32, size: f32) -> Vec<PathCmd> {
        body_path(
            RectF {
                x,
                y: 0.,
                w: size,
                h: size,
            },
            [0.; 4],
        )
    }

    #[test]
    fn island_popup_tracks_position_size_and_lifetime() {
        let _dpi = PhysicalDpiContext::enter();
        for composition in [false, true] {
            let window = IslandWindow::new_island(100., 40., "sync", composition).unwrap();
            let input = window.state.hwnd.get();
            let visual = window.visual_handle();
            let bounds = |hwnd| unsafe {
                let mut rect = RECT::default();
                GetWindowRect(hwnd, &mut rect).unwrap();
                rect
            };
            assert_ne!(input, visual);
            assert_eq!(unsafe { GetWindow(visual, GW_OWNER) }.unwrap(), input);
            window.set_position(42, 87);
            assert_eq!(bounds(visual), bounds(input));
            assert!(window.place_viewport((65, 54), 180., 72.));
            assert_eq!(bounds(visual), bounds(input));
            for on in [false, true] {
                window.set_keep_on_top(on);
                let style = unsafe { GetWindowLongPtrW(visual, GWL_EXSTYLE) } as u32;
                assert_eq!(style & WS_EX_TOPMOST.0 != 0, on);
                assert_ne!(style & WS_EX_TRANSPARENT.0, 0);
                assert_ne!(style & WS_EX_LAYERED.0, 0);
            }
            drop(window);
            assert!(!unsafe { IsWindow(visual) }.as_bool());
        }
    }

    #[test]
    fn cross_thread_hits_follow_the_drawn_paths_and_passthrough() {
        let _guard = crate::NATIVE_WINDOW_TEST.lock().unwrap();
        let _dpi = PhysicalDpiContext::enter();
        let back = IslandWindow::new(96., 48., "underneath").unwrap();
        let island = IslandWindow::new_island(96., 48., "input", true).unwrap();
        let (x, y) = (80, 160);
        back.set_position(x, y);
        island.set_position(x, y);
        let dpi = island.dpi_scale();
        // Query from another thread so HTTRANSPARENT cannot fake success.
        let hit = |at: f32| {
            std::thread::spawn(move || {
                let _dpi = PhysicalDpiContext::enter();
                unsafe {
                    WindowFromPoint(POINT {
                        x: x + (at * dpi).round() as i32,
                        y: y + (5. * dpi).round() as i32,
                    })
                    .0 as isize
                }
            })
            .join()
            .unwrap()
        };
        island
            .set_input_region(IslandPaths {
                body: square(0., 36.),
                neck: Some(square(32., 16.)),
                drip: Some(square(60., 12.)),
            })
            .unwrap();
        back.show();
        island.show();
        for at in [5., 34., 42., 66.] {
            assert_eq!(hit(at), island.hwnd());
        }
        assert_eq!(hit(50.), back.hwnd());
        assert_eq!(hit(74.), back.hwnd());
        island.set_passthrough(true);
        island
            .set_input_region(IslandPaths {
                body: square(0., 12.),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(hit(5.), back.hwnd());
        island.set_passthrough(false);
        assert_eq!(hit(5.), island.hwnd());
        assert_eq!(hit(14.), back.hwnd());
        island.hide();
        assert_eq!(hit(5.), back.hwnd());
        assert!(!unsafe { IsWindowVisible(island.visual_handle()) }.as_bool());
    }
}
