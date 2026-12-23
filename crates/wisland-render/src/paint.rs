//! Immutable references for a single Direct2D painting pass. Fades copy the
//! opacity value without retaining or cloning COM objects.
use crate::compact::TextFormats;
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use wisland_core::theme::Palette;

#[derive(Clone, Copy)]
pub(crate) struct PaintContext<'a> {
    pub ctx: &'a ID2D1DeviceContext,
    pub formats: &'a TextFormats,
    pub palette: &'a Palette,
    pub alpha: f32,
}

impl PaintContext<'_> {
    pub fn faded(self, factor: f32) -> Self {
        Self {
            alpha: self.alpha * factor,
            ..self
        }
    }
}
