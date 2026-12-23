//! Immutable references for a single Direct2D painting pass. Fades copy the
//! opacity value without retaining or cloning COM objects.
use crate::compact::{TextFormats, d2d_color};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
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
    pub fn text(self) -> D2D1_COLOR_F {
        d2d_color(self.palette.text, self.alpha)
    }

    pub fn secondary_text(self) -> D2D1_COLOR_F {
        d2d_color(self.palette.text, self.palette.t2 * self.alpha)
    }

    pub fn muted_text(self) -> D2D1_COLOR_F {
        d2d_color(self.palette.text, self.palette.t3 * self.alpha)
    }

    pub fn faded(self, factor: f32) -> Self {
        Self {
            alpha: self.alpha * factor,
            ..self
        }
    }
}
