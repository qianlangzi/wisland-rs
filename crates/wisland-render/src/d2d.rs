mod resources;

use std::ffi::c_void;

use thiserror::Error;
use tracing::info;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2F, D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEBUG_LEVEL_NONE, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_LAYER_PARAMETERS1,
    D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Bitmap1,
    ID2D1BitmapBrush1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1PathGeometry,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
    D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectComposition::IDCompositionVisual;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
    DXGI_GPU_PREFERENCE_MINIMUM_POWER, DXGI_GPU_PREFERENCE_UNSPECIFIED, DXGI_PRESENT,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter1, IDXGIDevice, IDXGIFactory6, IDXGISurface,
    IDXGISwapChain1,
};
use windows::core::{IUnknown, Interface};
use wisland_core::shape::{Edge, RectF};
use wisland_core::state::{BREATH_STOPS, IslandPaths};
use wisland_core::theme::{Palette, Rgba};

use crate::brand::BrandIcons;
use crate::compact::{CompactRenderState, TextFormats, d2d_color, paint_compact};
use crate::expanded::{ExpandedRenderState, paint_expanded};
use crate::home_images::HomeImages;
use crate::layered::LayeredSurface;
use crate::popup::{PopupItem, paint_popup_card};

pub use resources::blur_backdrop;
pub(crate) use resources::{
    GradientCache, build_d2d_path, gradient_stops, make_linear_gradient, make_radial_gradient,
    solid_brush,
};
use resources::{build_contours, clear_solid_brush_for, damage_rect};

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("Windows graphics error: {0}")]
    Windows(#[from] windows::core::Error),
    #[error("no compatible DXGI adapter found")]
    NoAdapter,
    #[error("a GPU composition surface requires a GPU renderer")]
    NotGpu,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GpuPreference {
    /// Follow the desktop/DWM primary display adapter (and Windows Graphics Settings)
    /// so dual-GPU laptops avoid loading two GPU drivers and cross-adapter copies.
    Auto,
    /// Explicitly request the minimum-power integrated GPU.
    #[default]
    LowPower,
    HighPerformance,
    /// Software Direct3D through DirectComposition, without a vendor GPU driver.
    Software,
}

pub struct GlassFrame<'a> {
    pub viewport_logical: (f32, f32),
    pub dpi_scale: f32,
    pub body_rect: RectF,
    pub paths: &'a IslandPaths,
    pub palette: Palette,
    pub edge: Edge,
    pub breath_color: Rgba,
    pub breath_alpha: f32,
    pub breath_band_px: f32,
    pub use_backdrop: bool,
    pub compact: Option<&'a CompactRenderState>,
    pub compact_alpha: f32,
    pub mini_blend: f32,
    pub expanded: Option<&'a ExpandedRenderState>,
    pub expanded_alpha: f32,
}

enum Surface {
    Gpu {
        d3d: ID3D11Device,
        d2d: ID2D1Device,
        swap_chain: IDXGISwapChain1,
        target_bitmap: Option<ID2D1Bitmap1>,
    },
    Layered(LayeredSurface),
}

pub struct LiquidGlassRenderer {
    d2d_factory: ID2D1Factory1,
    d2d_ctx: ID2D1DeviceContext,
    _dwrite: IDWriteFactory,
    formats: TextFormats,
    brands: BrandIcons,
    home_images: HomeImages,
    surface: Surface,
    backdrop_bitmap: Option<ID2D1Bitmap1>,
    backdrop_brush: Option<ID2D1BitmapBrush1>,
    contours: Option<(IslandPaths, Vec<ID2D1PathGeometry>)>,
    adapter_name: String,
    phys_width: u32,
    phys_height: u32,
    partial_present: bool,
    composition_origin: Option<(u32, u32)>,
}

impl LiquidGlassRenderer {
    pub fn is_layered(&self) -> bool {
        matches!(self.surface, Surface::Layered(_))
    }

    fn present(&self, interval: u32) -> Result<(), RenderError> {
        match &self.surface {
            Surface::Layered(window) => window.present()?,
            Surface::Gpu { swap_chain, .. } => unsafe {
                swap_chain.Present(interval, DXGI_PRESENT(0)).ok()?;
            },
        }
        Ok(())
    }

    /// Create a software Direct2D surface for a WS_EX_LAYERED window.
    pub fn new_layered(
        hwnd: isize,
        width: u32,
        height: u32,
        font_family: &str,
    ) -> Result<Self, RenderError> {
        let factory = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let dwrite = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let formats = TextFormats::new(&dwrite, font_family)?;
        Self::layered(hwnd, width, height, factory, dwrite, formats)
    }

    pub fn layered_popup(&self, hwnd: isize, width: u32, height: u32) -> Result<Self, RenderError> {
        // The DC owns its bitmap/brush resources. Only share DirectWrite formats.
        let mut formats = self.formats.clone();
        formats.gradients = Default::default();
        Self::layered(
            hwnd,
            width,
            height,
            self.d2d_factory.clone(),
            self._dwrite.clone(),
            formats,
        )
    }

    fn layered(
        hwnd: isize,
        width: u32,
        height: u32,
        d2d_factory: ID2D1Factory1,
        dwrite: IDWriteFactory,
        formats: TextFormats,
    ) -> Result<Self, RenderError> {
        let (surface, d2d_ctx) = LayeredSurface::new(&d2d_factory, hwnd, width, height)?;
        unsafe {
            d2d_ctx.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            d2d_ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }
        let brands = BrandIcons::load(&d2d_ctx);
        Ok(Self {
            d2d_factory,
            d2d_ctx,
            _dwrite: dwrite,
            formats,
            brands,
            home_images: HomeImages::default(),
            surface: Surface::Layered(surface),
            backdrop_bitmap: None,
            backdrop_brush: None,
            contours: None,
            adapter_name: "Direct2D (software)".into(),
            phys_width: width,
            phys_height: height,
            partial_present: true,
            composition_origin: None,
        })
    }

    pub fn render_settings(
        &self,
        rect: RectF,
        dpi: f32,
        palette: &Palette,
        settings: &crate::SettingsViewState,
    ) -> Result<(), RenderError> {
        unsafe {
            self.d2d_ctx.SetDpi(96.0 * dpi, 96.0 * dpi);
            self.d2d_ctx.BeginDraw();
            self.d2d_ctx.Clear(Some(&D2D1_COLOR_F::default()));
            crate::settings_view::paint_settings_view(
                &self.d2d_ctx,
                &self.formats,
                &self.brands,
                rect,
                palette,
                settings,
            );
            self.d2d_ctx.EndDraw(None, None)?;
            self.present(0)?;
        }
        Ok(())
    }
    pub fn set_font_family(&mut self, family: &str) -> Result<(), RenderError> {
        self.formats = TextFormats::new(&self._dwrite, family)?;
        Ok(())
    }

    pub fn set_media_cover(&mut self, bytes: Option<std::sync::Arc<[u8]>>) -> bool {
        self.home_images.set_cover(&self.d2d_ctx, bytes)
    }

    pub fn has_media_cover(&self) -> bool {
        self.home_images.cover.is_some()
    }

    pub fn media_accent(&self) -> Option<Rgba> {
        self.home_images
            .cover
            .as_ref()
            .map(|(_, color)| *color)
            .filter(|c| c.a > 0)
    }

    pub fn measure_media_text(&self, text: &str) -> f32 {
        use windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS;
        let wide: Vec<_> = text.encode_utf16().collect();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            if self
                ._dwrite
                .CreateTextLayout(&wide, &self.formats.media_line, 65536., 48.)
                .and_then(|l| l.GetMetrics(&mut metrics))
                .is_ok()
            {
                return metrics.width.ceil();
            }
        }
        text.chars().count() as f32 * 13.
    }

    pub fn set_launcher_icons(&mut self, keys: &[(String, String)]) {
        self.home_images.set_launchers(&self.d2d_ctx, keys);
    }

    pub fn release_launcher_icons(&mut self) {
        self.home_images.launchers = Default::default();
        self.trim_idle_driver_memory();
    }

    pub fn apply_launcher_icons(
        &mut self,
        decoded: Vec<((String, String), Option<crate::home_images::DecodedIcon>)>,
    ) {
        self.home_images.apply_launchers(&self.d2d_ctx, decoded);
    }

    pub fn set_clipboard_images(&mut self, paths: &[String]) {
        self.home_images.set_clipboard_images(&self.d2d_ctx, paths);
    }

    pub fn has_brand_icon(&self, kind: &str) -> bool {
        self.brands.get(kind).is_some()
    }
    /// Shares the island's GPU device with an independent popup swapchain.
    ///
    /// # Safety
    /// The visual must remain alive for the lifetime of the popup surface.
    pub unsafe fn popup_surface(
        &self,
        visual: *mut c_void,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        let Surface::Gpu { d3d, d2d, .. } = &self.surface else {
            return Err(RenderError::NotGpu);
        };
        let device: IDXGIDevice = d3d.cast()?;
        let factory: IDXGIFactory6 = unsafe { device.GetAdapter()?.GetParent()? };
        let swap_chain = create_swapchain(&factory, d3d, width, height)?;
        unsafe { attach_swapchain(visual, &swap_chain)? };
        let popup_ctx = unsafe {
            let ctx = d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            ctx.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            ctx
        };
        let mut surface = Self {
            d2d_factory: self.d2d_factory.clone(),
            d2d_ctx: popup_ctx,
            _dwrite: self._dwrite.clone(),
            formats: self.formats.clone(),
            brands: self.brands.clone(),
            home_images: HomeImages::default(),
            surface: Surface::Gpu {
                d3d: d3d.clone(),
                d2d: d2d.clone(),
                swap_chain,
                target_bitmap: None,
            },
            backdrop_bitmap: None,
            backdrop_brush: None,
            contours: None,
            adapter_name: self.adapter_name.clone(),
            phys_width: width.max(1),
            phys_height: height.max(1),
            partial_present: true,
            composition_origin: None,
        };
        surface.bind_swapchain_target(96.0)?;
        Ok(surface)
    }

    pub fn render_popup(
        &self,
        rect: RectF,
        dpi: f32,
        palette: &Palette,
        item: &PopupItem,
    ) -> Result<(), RenderError> {
        unsafe {
            self.d2d_ctx.SetDpi(96.0 * dpi, 96.0 * dpi);
            self.d2d_ctx.BeginDraw();
            self.d2d_ctx.Clear(Some(&D2D1_COLOR_F::default()));
            paint_popup_card(
                &self.d2d_ctx,
                &self.formats,
                &self.brands,
                rect,
                palette,
                item,
            );
            self.d2d_ctx.EndDraw(None, None)?;
            self.present(0)?;
        }
        Ok(())
    }
    /// Creates a Direct3D 11 + Direct2D 1.3 + DirectWrite renderer bound to an `IDCompositionVisual`.
    ///
    /// # Safety
    /// `visual_ptr` must be a valid `IDCompositionVisual` pointer whose owning `IDCompositionDevice`
    /// remains alive while this renderer exists.
    pub unsafe fn new_for_composition_visual(
        visual_ptr: *mut c_void,
        phys_width: u32,
        phys_height: u32,
        pref: GpuPreference,
        custom_font_family: &str,
    ) -> Result<Self, RenderError> {
        let renderer = Self::new_gpu(
            select_dxgi_adapter(pref)?,
            phys_width,
            phys_height,
            pref,
            custom_font_family,
        )?;
        if let Surface::Gpu { swap_chain, .. } = &renderer.surface {
            unsafe { attach_swapchain(visual_ptr, swap_chain)? };
        }
        Ok(renderer)
    }

    /// Re-evaluate Windows' automatic choice after a display change. The old
    /// visual stays attached until render_composed publishes a complete frame.
    pub fn replacement_for_auto(
        &self,
        custom_font_family: &str,
    ) -> Result<Option<Self>, RenderError> {
        let Surface::Gpu { d3d, .. } = &self.surface else {
            return Ok(None);
        };
        let selected = select_dxgi_adapter(GpuPreference::Auto)?;
        let device: IDXGIDevice = d3d.cast()?;
        let current = unsafe { device.GetAdapter()?.GetDesc()?.AdapterLuid };
        let next = unsafe { selected.1.GetDesc1()?.AdapterLuid };
        if current == next {
            return Ok(None);
        }

        let mut replacement = Self::new_gpu(
            selected,
            self.phys_width,
            self.phys_height,
            GpuPreference::Auto,
            custom_font_family,
        )?;
        replacement.set_media_cover(self.home_images.cover_source.clone());
        Ok(Some(replacement))
    }

    fn new_gpu(
        (dxgi_factory, adapter, adapter_name): (IDXGIFactory6, IDXGIAdapter1, String),
        phys_width: u32,
        phys_height: u32,
        pref: GpuPreference,
        custom_font_family: &str,
    ) -> Result<Self, RenderError> {
        info!(adapter = %adapter_name, "selected DXGI D3D11/Direct2D GPU adapter");

        let mut d3d_device: Option<ID3D11Device> = None;
        let feature_levels = [D3D_FEATURE_LEVEL_11_0];
        unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                if pref == GpuPreference::Software {
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT
                        | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS
                } else {
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT
                },
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                None,
            )?;
        }
        let d3d_device = d3d_device.ok_or(RenderError::NoAdapter)?;
        let dxgi_device: IDXGIDevice = d3d_device.cast()?;

        let d2d_factory: ID2D1Factory1 = unsafe {
            D2D1CreateFactory(
                D2D1_FACTORY_TYPE_SINGLE_THREADED,
                Some(&D2D1_FACTORY_OPTIONS {
                    debugLevel: D2D1_DEBUG_LEVEL_NONE,
                }),
            )?
        };
        let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device)? };
        // Bound Direct2D's reusable texture pool separately from live swap-chain
        // buffers. A temporary expanded view should not set the idle budget.
        unsafe { d2d_device.SetMaximumTextureMemory(8 * 1024 * 1024) };
        let d2d_ctx = unsafe { d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)? };
        unsafe {
            d2d_ctx.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            d2d_ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }

        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let formats = TextFormats::new(&dwrite, custom_font_family)?;
        let brands = BrandIcons::load(&d2d_ctx);

        let swap_chain = create_swapchain(&dxgi_factory, &d3d_device, phys_width, phys_height)?;

        let mut renderer = Self {
            d2d_factory,
            d2d_ctx,
            _dwrite: dwrite,
            formats,
            brands,
            home_images: HomeImages::default(),
            surface: Surface::Gpu {
                d3d: d3d_device,
                d2d: d2d_device,
                swap_chain,
                target_bitmap: None,
            },
            backdrop_bitmap: None,
            backdrop_brush: None,
            contours: None,
            adapter_name,
            phys_width: phys_width.max(1),
            phys_height: phys_height.max(1),
            partial_present: true,
            composition_origin: None,
        };
        renderer.bind_swapchain_target(96.0)?;
        Ok(renderer)
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// A failed handoff may have queued SetContent before Commit failed.
    /// Republish this chain even if its size and origin are unchanged.
    pub fn invalidate_composition_binding(&mut self) {
        self.composition_origin = None;
    }

    fn bind_swapchain_target(&mut self, dpi: f32) -> Result<(), RenderError> {
        let Surface::Gpu {
            swap_chain,
            target_bitmap,
            ..
        } = &mut self.surface
        else {
            return Err(RenderError::NotGpu);
        };
        unsafe {
            self.d2d_ctx.SetTarget(None);
            *target_bitmap = None;
            let surface: IDXGISurface = swap_chain.GetBuffer(0)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let bmp = self
                .d2d_ctx
                .CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.d2d_ctx.SetTarget(&bmp);
            self.d2d_ctx.SetDpi(dpi, dpi);
            *target_bitmap = Some(bmp);
        }
        Ok(())
    }

    pub fn resize(&mut self, phys_width: u32, phys_height: u32, dpi_scale: f32) {
        let w = phys_width.max(1);
        let h = phys_height.max(1);
        let same_size = self.phys_width == w && self.phys_height == h;
        let (swap_chain, target_bitmap) = match &mut self.surface {
            Surface::Layered(surface) => {
                if !same_size {
                    match surface.resize(w, h) {
                        Ok(()) => (self.phys_width, self.phys_height) = (w, h),
                        Err(error) => tracing::warn!(%error, "could not resize layered surface"),
                    }
                }
                return;
            }
            Surface::Gpu {
                swap_chain,
                target_bitmap,
                ..
            } => (swap_chain, target_bitmap),
        };
        if same_size && target_bitmap.is_some() {
            return;
        }
        unsafe {
            self.d2d_ctx.SetTarget(None);
            *target_bitmap = None;
            let previous_area = u64::from(self.phys_width) * u64::from(self.phys_height);
            if swap_chain
                .ResizeBuffers(2, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, Default::default())
                .is_ok()
            {
                self.phys_width = w;
                self.phys_height = h;
                self.contours = None;
            }
            if u64::from(w) * u64::from(h) <= previous_area / 2 {
                self.trim_unused_surfaces();
            }
            if let Err(err) = self.bind_swapchain_target(96.0 * dpi_scale.max(0.5)) {
                tracing::warn!(%err, "could not rebind resized render target");
            }
        }
    }

    pub fn trim_unused_surfaces(&self) {
        use windows::Win32::Graphics::Dxgi::IDXGIDevice3;
        let Surface::Gpu { d3d, d2d, .. } = &self.surface else {
            return;
        };
        unsafe { d2d.ClearResources(0) };
        if let Ok(device) = d3d.cast::<IDXGIDevice3>() {
            unsafe {
                device.Trim();
            }
        }
    }

    /// Reclaim stale D2D/DXGI driver pools when idle without evicting active glyph caches.
    pub fn trim_idle_driver_memory(&self) {
        use windows::Win32::Graphics::Dxgi::IDXGIDevice3;
        let Surface::Gpu { d3d, d2d, .. } = &self.surface else {
            return;
        };
        unsafe { d2d.ClearResources(3000) };
        if let Ok(device) = d3d.cast::<IDXGIDevice3>() {
            unsafe {
                device.Trim();
            }
        }
    }

    pub fn upload_backdrop(&mut self, width: u32, height: u32, rgba: &[u8]) {
        let Some(len) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
            return;
        };
        if len == 0 || rgba.len() < len as usize {
            return;
        }
        let (mut dx, mut dy) = (96.0_f32, 96.0_f32);
        unsafe {
            self.d2d_ctx.GetDpi(&mut dx, &mut dy);
        }
        let blurred =
            crate::layered::blur(&rgba[..len as usize], width as usize, height as usize, dx);
        self.upload_preblurred_backdrop(width, height, &blurred, (dx / 96.0).max(0.5));
    }

    pub fn upload_preblurred_backdrop(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        dpi_scale: f32,
    ) {
        let Some(len) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
            return;
        };
        if len == 0 || rgba.len() < len as usize {
            return;
        }
        let dpi = (96.0 * dpi_scale.max(0.5)).max(96.0);
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_R8G8B8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi,
            dpiY: dpi,
            ..Default::default()
        };
        let size = windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U { width, height };
        unsafe {
            if let Some(bmp) = &self.backdrop_bitmap
                && bmp.GetPixelSize() == size
                && bmp
                    .CopyFromMemory(None, rgba.as_ptr().cast(), width * 4)
                    .is_ok()
            {
                return;
            }
            if let Ok(bmp) =
                self.d2d_ctx
                    .CreateBitmap(size, Some(rgba.as_ptr().cast()), width * 4, &props)
            {
                self.backdrop_brush = self.d2d_ctx.CreateBitmapBrush(&bmp, None, None).ok();
                self.backdrop_bitmap = Some(bmp);
            }
        }
    }

    /// Draw a strip of the fixed host window. Keep the old chain visible until
    /// its replacement has a complete frame, including on bottom/right edges.
    pub fn render_composed(
        &mut self,
        frame: &GlassFrame<'_>,
        size: (u32, u32),
        origin: (u32, u32),
        publish: impl FnOnce(&IDXGISwapChain1, (u32, u32)) -> windows::core::Result<()>,
    ) -> Result<(), RenderError> {
        let old_size = (self.phys_width, self.phys_height);
        let old_origin = self.composition_origin;
        if size == old_size && Some(origin) == old_origin {
            return self.render_frame(frame);
        }
        let Surface::Gpu { d3d, d2d, .. } = &self.surface else {
            return Err(RenderError::NotGpu);
        };
        let previous = if size != old_size {
            let device: IDXGIDevice = d3d.cast()?;
            let factory = unsafe { device.GetAdapter()?.GetParent::<IDXGIFactory6>()? };
            let next = Surface::Gpu {
                d3d: d3d.clone(),
                d2d: d2d.clone(),
                swap_chain: create_swapchain(&factory, d3d, size.0, size.1)?,
                target_bitmap: None,
            };
            (self.phys_width, self.phys_height) = size;
            Some(std::mem::replace(&mut self.surface, next))
        } else {
            None
        };
        self.composition_origin = Some(origin);
        let result = (|| {
            if previous.is_some() {
                self.bind_swapchain_target(96. * frame.dpi_scale)?;
            }
            self.render_frame(frame)?;
            if let Surface::Gpu { swap_chain, .. } = &self.surface {
                publish(swap_chain, origin)?;
            }
            Ok(())
        })();
        if result.is_err() {
            self.composition_origin = old_origin;
            if let Some(old) = previous {
                self.surface = old;
                (self.phys_width, self.phys_height) = old_size;
                self.bind_swapchain_target(96. * frame.dpi_scale)?;
            }
        } else {
            drop(previous);
            if size.0 < old_size.0 || size.1 < old_size.1 {
                self.trim_unused_surfaces();
            }
        }
        result
    }

    pub fn render_frame(&mut self, frame: &GlassFrame<'_>) -> Result<(), RenderError> {
        self.render_update(frame, false, None)
    }

    /// A partial repaint must cover every changed pixel. A new buffer, new
    /// contour or resolution change always receives a complete first frame.
    pub fn render_update(
        &mut self,
        frame: &GlassFrame<'_>,
        moving: bool,
        damage: Option<RectF>,
    ) -> Result<(), RenderError> {
        use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED;
        // Window layout and hit testing use logical DIPs. Only the D2D
        // context converts those to pixels, including during spring motion.
        // The composition swap chain always presents the entire native buffer.
        let dx = frame.dpi_scale.max(0.5);
        let dy = dx;
        let (ox, oy) = self.composition_origin.unwrap_or_default();
        let (tx, ty) = (-(ox as f32) / dx, -(oy as f32) / dy);
        let region = damage
            .filter(|_| {
                self.partial_present
                    && (ox, oy) == (0, 0)
                    && !self.is_layered()
                    && !moving
                    && self
                        .contours
                        .as_ref()
                        .is_some_and(|(old, _)| old == frame.paths)
            })
            .and_then(|r| damage_rect(r, dx, dy, self.phys_width, self.phys_height));
        unsafe {
            self.d2d_ctx.SetDpi(96. * dx, 96. * dy);
            self.d2d_ctx.BeginDraw();
            if let Some(r) = region {
                self.d2d_ctx.PushAxisAlignedClip(
                    &D2D_RECT_F {
                        left: r.left as f32 / dx,
                        top: r.top as f32 / dy,
                        right: r.right as f32 / dx,
                        bottom: r.bottom as f32 / dy,
                    },
                    D2D1_ANTIALIAS_MODE_ALIASED,
                );
            }
            self.d2d_ctx.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
        }

        if self
            .contours
            .as_ref()
            .is_none_or(|(paths, _)| paths != frame.paths)
        {
            let geoms = build_contours(&self.d2d_factory, frame.paths);
            self.contours = Some((frame.paths.clone(), geoms));
        }
        let (_, geoms) = self.contours.as_ref().expect("frame contours");
        // Reuse the same unified path for the offset shadow and the glass.
        unsafe {
            self.d2d_ctx
                .SetTransform(&Matrix3x2::translation(tx, ty + 1.5));
        }
        for sg in geoms {
            for (width, alpha_u8) in [(14.0_f32, 5_u8), (8.0, 9), (4.0, 14)] {
                let col = D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: alpha_u8 as f32 / 255.0,
                };
                unsafe {
                    if let Some(b) = solid_brush(&self.d2d_ctx, &col) {
                        self.d2d_ctx.DrawGeometry(sg, &b, width, None);
                    }
                }
            }
        }

        unsafe {
            self.d2d_ctx.SetTransform(&Matrix3x2::translation(tx, ty));
        }

        // 2. Blurred backdrop + theme tint fill + vertical sheen + breathing glow clipped to liquid contour
        let bb = frame.body_rect;
        // Limit the transition mask to visible geometry.
        let bounds = frame.paths.bounds(bb);
        let mask_bounds = D2D_RECT_F {
            left: bounds.x - 2.0,
            top: bounds.y - 2.0,
            right: bounds.x + bounds.w + 2.0,
            bottom: bounds.y + bounds.h + 2.0,
        };
        for geom in geoms {
            // 2a. Blurred backdrop if active; otherwise neutral fallback matching island.py:1561
            if frame.use_backdrop
                && let (Some(brush), Some(bitmap)) = (&self.backdrop_brush, &self.backdrop_bitmap)
            {
                unsafe {
                    let size = bitmap.GetSize();
                    brush.SetTransform(&Matrix3x2 {
                        M11: frame.viewport_logical.0 / size.width,
                        M22: frame.viewport_logical.1 / size.height,
                        ..Default::default()
                    });
                    self.d2d_ctx.FillGeometry(geom, brush, None);
                }
            } else {
                unsafe {
                    let fallback = d2d_color(Rgba::new(128, 128, 128, 200), 1.0);
                    if let Some(b) = solid_brush(&self.d2d_ctx, &fallback) {
                        self.d2d_ctx.FillGeometry(geom, &b, None);
                    }
                }
            }

            // 2b. Theme tint (solid or angled gradient for "sky")
            unsafe {
                if let Some(tint2) = frame.palette.tint2 {
                    let stops = [
                        D2D1_GRADIENT_STOP {
                            position: 0.0,
                            color: d2d_color(frame.palette.tint, 1.0),
                        },
                        D2D1_GRADIENT_STOP {
                            position: 1.0,
                            color: d2d_color(tint2, 1.0),
                        },
                    ];
                    if let Some(gb) = make_linear_gradient(
                        &self.formats,
                        &self.d2d_ctx,
                        &stops,
                        D2D_POINT_2F { x: bb.x, y: bb.y },
                        D2D_POINT_2F {
                            x: bb.x + bb.w * 0.25,
                            y: bb.y + bb.h,
                        },
                    ) {
                        self.d2d_ctx.FillGeometry(geom, &gb, None);
                    }
                } else if let Some(b) =
                    solid_brush(&self.d2d_ctx, &d2d_color(frame.palette.tint, 1.0))
                {
                    self.d2d_ctx.FillGeometry(geom, &b, None);
                }

                // 2b+. Vertical glass sheen matching island.py:1565-1569
                let top_a = if frame.palette.dark { 14 } else { 26 };
                let sheen_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: d2d_color(Rgba::new(255, 255, 255, top_a), 1.0),
                    },
                    D2D1_GRADIENT_STOP {
                        position: 0.5,
                        color: d2d_color(Rgba::new(255, 255, 255, 0), 1.0),
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: d2d_color(Rgba::new(255, 255, 255, 10), 1.0),
                    },
                ];
                if let Some(sb) = make_linear_gradient(
                    &self.formats,
                    &self.d2d_ctx,
                    &sheen_stops,
                    D2D_POINT_2F { x: 0.0, y: bb.y },
                    D2D_POINT_2F {
                        x: 0.0,
                        y: bb.y + bb.h,
                    },
                ) {
                    self.d2d_ctx.FillGeometry(geom, &sb, None);
                }

                // 2b++. Ambient album cover color tint when music is playing
                let show_cover_tint = frame
                    .compact
                    .is_some_and(|c| c.media_playing && !c.media_title.is_empty())
                    || frame
                        .expanded
                        .is_some_and(|e| e.home.media_playing && !e.home.media_title.is_empty());
                if show_cover_tint
                    && let Some((_, tint)) = &self.home_images.cover
                    && tint.a > 0
                {
                    let strength = if frame.palette.dark { 0.16 } else { 0.11 };
                    let stops = [
                        D2D1_GRADIENT_STOP {
                            position: 0.0,
                            color: d2d_color(*tint, strength),
                        },
                        D2D1_GRADIENT_STOP {
                            position: 1.0,
                            color: d2d_color(*tint, 0.0),
                        },
                    ];
                    let origin = D2D_POINT_2F {
                        x: bb.x + bb.w * 0.18,
                        y: bb.y + bb.h * 0.42,
                    };
                    let rad = (bb.w.max(bb.h) * 0.55).max(80.0);
                    if let Some(gb) =
                        make_radial_gradient(&self.formats, &self.d2d_ctx, &stops, origin, rad)
                    {
                        self.d2d_ctx.FillGeometry(geom, &gb, None);
                    }
                }
            }

            // 2b-media. Diagonal cover-accent ambient wash while playing (island.py:1455-1466)
            if frame.expanded_alpha < 0.05
                && frame.compact_alpha > 0.01
                && let Some(c) = frame.compact
                && !c.quiet
                && c.mode == crate::compact::CompactViewMode::Media
                && c.media_playing
                && let Some(accent) = c.accent
            {
                let a1 =
                    (if frame.palette.dark { 44.0 } else { 32.0 } / 255.0) * frame.compact_alpha;
                let stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: d2d_color(accent, a1),
                    },
                    D2D1_GRADIENT_STOP {
                        position: 0.65,
                        color: d2d_color(accent, 0.0),
                    },
                ];
                unsafe {
                    if let Some(amb) = make_linear_gradient(
                        &self.formats,
                        &self.d2d_ctx,
                        &stops,
                        D2D_POINT_2F { x: bb.x, y: bb.y },
                        D2D_POINT_2F {
                            x: bb.x + bb.w,
                            y: bb.y + bb.h,
                        },
                    ) {
                        self.d2d_ctx.FillGeometry(geom, &amb, None);
                    }
                }
            }

            // 2c. Breathing glow band along anchored edge
            if frame.breath_alpha > 0.005 {
                let (p0, p1) = match frame.edge {
                    Edge::Top => (
                        D2D_POINT_2F { x: bb.x, y: bb.y },
                        D2D_POINT_2F {
                            x: bb.x,
                            y: bb.y + frame.breath_band_px,
                        },
                    ),
                    Edge::Bottom => (
                        D2D_POINT_2F {
                            x: bb.x,
                            y: bb.y + bb.h,
                        },
                        D2D_POINT_2F {
                            x: bb.x,
                            y: bb.y + bb.h - frame.breath_band_px,
                        },
                    ),
                    Edge::Left => (
                        D2D_POINT_2F { x: bb.x, y: bb.y },
                        D2D_POINT_2F {
                            x: bb.x + frame.breath_band_px,
                            y: bb.y,
                        },
                    ),
                    Edge::Right => (
                        D2D_POINT_2F {
                            x: bb.x + bb.w,
                            y: bb.y,
                        },
                        D2D_POINT_2F {
                            x: bb.x + bb.w - frame.breath_band_px,
                            y: bb.y,
                        },
                    ),
                };
                let stops: Vec<D2D1_GRADIENT_STOP> = BREATH_STOPS
                    .iter()
                    .map(|&(pos, a)| D2D1_GRADIENT_STOP {
                        position: pos,
                        color: d2d_color(frame.breath_color, a * frame.breath_alpha),
                    })
                    .collect();
                unsafe {
                    if let Some(gb) =
                        make_linear_gradient(&self.formats, &self.d2d_ctx, &stops, p0, p1)
                    {
                        self.d2d_ctx.FillGeometry(geom, &gb, None);
                    }
                }
            }

            // 3. Outer 1.6px outline + inner 1.0px rim highlight gradient
            unsafe {
                if let Some(ob) = solid_brush(&self.d2d_ctx, &d2d_color(frame.palette.outline, 1.0))
                {
                    self.d2d_ctx.DrawGeometry(geom, &ob, 1.6, None);
                }
                let rim_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: d2d_color(frame.palette.rim1, 1.0),
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: d2d_color(frame.palette.rim2, 1.0),
                    },
                ];
                if let Some(rb) = make_linear_gradient(
                    &self.formats,
                    &self.d2d_ctx,
                    &rim_stops,
                    D2D_POINT_2F { x: 0.0, y: bb.y },
                    D2D_POINT_2F {
                        x: 0.0,
                        y: bb.y + bb.h,
                    },
                ) {
                    self.d2d_ctx.DrawGeometry(geom, &rb, 1.0, None);
                }

                // 3b. Idle ambient rim shimmer gliding along far edge (island.py:1633-1644)
                let shimmer_vis = (1.0 - frame.mini_blend).clamp(0.0, 1.0);
                if frame.expanded_alpha < 0.05
                    && shimmer_vis > 0.01
                    && frame.compact.is_some_and(|c| !c.quiet)
                {
                    let t = frame.compact.map(|c| c.anim_time_s).unwrap_or(0.0);
                    let ph = (t * 0.55).sin() * 0.5 + 0.5;
                    let pt = match frame.edge {
                        Edge::Top => D2D_POINT_2F {
                            x: bb.x + bb.w * ph,
                            y: bb.y + bb.h,
                        },
                        Edge::Bottom => D2D_POINT_2F {
                            x: bb.x + bb.w * ph,
                            y: bb.y,
                        },
                        Edge::Left => D2D_POINT_2F {
                            x: bb.x + bb.w,
                            y: bb.y + bb.h * ph,
                        },
                        Edge::Right => D2D_POINT_2F {
                            x: bb.x,
                            y: bb.y + bb.h * ph,
                        },
                    };
                    let radius = (bb.w.max(bb.h) * 0.35).max(60.0);
                    if let Some(c) = frame.compact
                        && c.media_playing
                        && c.mode == crate::compact::CompactViewMode::Media
                    {
                        let accent = c.accent.unwrap_or(frame.palette.on);
                        let strength = if frame.palette.dark {
                            140. / 255.
                        } else {
                            120. / 255.
                        };
                        let stops = [
                            D2D1_GRADIENT_STOP {
                                position: 0.,
                                color: d2d_color(accent, strength * frame.compact_alpha),
                            },
                            D2D1_GRADIENT_STOP {
                                position: 1.,
                                color: d2d_color(accent, 0.),
                            },
                        ];
                        if let Some(brush) = make_radial_gradient(
                            &self.formats,
                            &self.d2d_ctx,
                            &stops,
                            pt,
                            (bb.w.max(bb.h) * 0.42).max(70.),
                        ) {
                            self.d2d_ctx.DrawGeometry(geom, &brush, 1.4, None);
                        }
                    }
                    let shimmer_a = ((if frame.palette.dark { 55.0 } else { 80.0 }) * shimmer_vis)
                        .round() as u8;
                    let shimmer_stops = [
                        D2D1_GRADIENT_STOP {
                            position: 0.0,
                            color: d2d_color(Rgba::new(255, 255, 255, shimmer_a), 1.0),
                        },
                        D2D1_GRADIENT_STOP {
                            position: 1.0,
                            color: d2d_color(Rgba::new(255, 255, 255, 0), 1.0),
                        },
                    ];
                    if let Some(rad) = make_radial_gradient(
                        &self.formats,
                        &self.d2d_ctx,
                        &shimmer_stops,
                        pt,
                        radius,
                    ) {
                        self.d2d_ctx.DrawGeometry(geom, &rad, 1.0, None);
                    }
                }
            }
        }

        // 4. CompactView / Expanded content layer clipped to unified contour.
        // Once fully expanded on an anchored body, nav_bar and content are inset
        // by PAD (12 DIP) and clipped inside the 18 DIP corners, so skipping the
        // full-size offscreen PushLayer keeps tab transitions fast and light on VRAM.
        let clip_geom = geoms.first().filter(|_| {
            (frame.expanded.is_some()
                && (frame.expanded_alpha < 0.99
                    || bb.w < 600.
                    || bb.h < 180.
                    || frame.paths.neck.is_some()
                    || frame.paths.drip.is_some()))
                || (frame.compact.is_some() && frame.compact_alpha > 0.01)
        });
        let mut pushed_clip = false;
        let mut mask_slot: Option<
            std::mem::ManuallyDrop<Option<windows::Win32::Graphics::Direct2D::ID2D1Geometry>>,
        > = None;
        if let Some(geom) = clip_geom {
            unsafe {
                let lp = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: mask_bounds,
                    geometricMask: std::mem::ManuallyDrop::new(Some(geom.clone().into())),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    ..Default::default()
                };
                self.d2d_ctx.PushLayer(&lp, None);
                mask_slot = Some(lp.geometricMask);
                pushed_clip = true;
            }
        }

        if frame.compact_alpha > 0.01
            && let Some(compact) = frame.compact
        {
            paint_compact(
                &self.d2d_ctx,
                &self.formats,
                &self.brands,
                self.home_images.cover.as_ref().map(|(bmp, _)| bmp),
                frame.body_rect,
                &frame.palette,
                compact,
                frame.edge,
                frame.compact_alpha,
            );
        }
        if let Some(expanded) = frame.expanded {
            paint_expanded(
                crate::paint::PaintContext {
                    ctx: &self.d2d_ctx,
                    formats: &self.formats,
                    palette: &frame.palette,
                    alpha: frame.expanded_alpha,
                },
                &self.brands,
                &mut self.home_images,
                frame.body_rect,
                expanded,
            );
        }

        let keeps_clips = frame.expanded.is_some_and(|exp| {
            matches!(
                exp.active_tab,
                crate::expanded::PageKey::Clipboard | crate::expanded::PageKey::Knowledge
            )
        });
        if !keeps_clips && !self.home_images.clips.is_empty() {
            self.home_images.clips.clear();
            self.home_images.clips.shrink_to_fit();
        }
        if pushed_clip {
            unsafe {
                self.d2d_ctx.PopLayer();
            }
            if let Some(m) = mask_slot {
                let _ = std::mem::ManuallyDrop::into_inner(m);
            }
        }

        // 5. Mini-mode pulsing breathing bar matching island.py:1664-1671
        if frame.mini_blend > 0.01 {
            let t = frame.compact.map(|c| c.anim_time_s).unwrap_or(0.0);
            let phase = 0.5 + 0.5 * (t * 2.0).sin();
            let length = 13.0 + 5.0 * phase;
            let (bw, bh) = if frame.edge.is_horizontal() {
                (length, 2.5)
            } else {
                (2.5, length)
            };
            let center = bb.center();
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: center.x - bw * 0.5,
                    top: center.y - bh * 0.5,
                    right: center.x + bw * 0.5,
                    bottom: center.y + bh * 0.5,
                },
                radiusX: 1.25,
                radiusY: 1.25,
            };
            let bar_col = d2d_color(
                frame.palette.text,
                (0.43 + 0.27 * phase) * frame.mini_blend.clamp(0.0, 1.0),
            );
            unsafe {
                if let Some(b) = solid_brush(&self.d2d_ctx, &bar_col) {
                    self.d2d_ctx.FillRoundedRectangle(&rr, &b);
                }
            }
        }

        unsafe {
            self.d2d_ctx.SetTransform(&Matrix3x2::identity());
            if region.is_some() {
                self.d2d_ctx.PopAxisAlignedClip();
            }
            self.d2d_ctx.EndDraw(None, None)?;
            if let Some(mut rect) = region
                && let Surface::Gpu { swap_chain, .. } = &self.surface
            {
                let parameters = windows::Win32::Graphics::Dxgi::DXGI_PRESENT_PARAMETERS {
                    DirtyRectsCount: 1,
                    pDirtyRects: &mut rect,
                    ..Default::default()
                };
                if swap_chain
                    .Present1(1, DXGI_PRESENT(0), &parameters)
                    .is_err()
                {
                    self.partial_present = false;
                    return self.render_frame(frame);
                }
            } else {
                self.present(1)?;
            }
        }
        Ok(())
    }
}

impl Drop for LiquidGlassRenderer {
    fn drop(&mut self) {
        clear_solid_brush_for(self.d2d_ctx.as_raw() as usize);
        crate::pet_pack::clear_for(self.d2d_ctx.as_raw() as usize);
    }
}

unsafe fn attach_swapchain(
    visual: *mut c_void,
    swap_chain: &IDXGISwapChain1,
) -> Result<(), RenderError> {
    unsafe {
        let visual: IDCompositionVisual = IUnknown::from_raw_borrowed(&visual)
            .ok_or(RenderError::NoAdapter)?
            .cast()?;
        visual.SetContent(swap_chain)?;
    }
    Ok(())
}

fn create_swapchain(
    factory: &IDXGIFactory6,
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<IDXGISwapChain1, RenderError> {
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: width.max(1),
        Height: height.max(1),
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        Stereo: false.into(),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        Flags: 0,
    };
    Ok(unsafe { factory.CreateSwapChainForComposition(device, &desc, None)? })
}

pub fn probe_adapter_name(pref: GpuPreference) -> Option<String> {
    select_dxgi_adapter(pref).ok().map(|(_, _, name)| name)
}

fn select_dxgi_adapter(
    pref: GpuPreference,
) -> Result<(IDXGIFactory6, IDXGIAdapter1, String), RenderError> {
    let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))? };
    let dxgi_pref = match pref {
        GpuPreference::Software => {
            let adapter = unsafe { factory.EnumWarpAdapter()? };
            return Ok((factory, adapter, "DirectComposition WARP".into()));
        }
        GpuPreference::Auto => DXGI_GPU_PREFERENCE_UNSPECIFIED,
        GpuPreference::LowPower => DXGI_GPU_PREFERENCE_MINIMUM_POWER,
        GpuPreference::HighPerformance => DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
    };
    let adapter: IDXGIAdapter1 = unsafe { factory.EnumAdapterByGpuPreference(0, dxgi_pref)? };
    let desc = unsafe { adapter.GetDesc1()? };
    let len = desc
        .Description
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(desc.Description.len());
    let name = String::from_utf16_lossy(&desc.Description[..len]);
    Ok((factory, adapter, name))
}

#[cfg(test)]
mod layered_tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_LAYERED, WS_POPUP,
    };
    use windows::core::w;
    use wisland_core::shape::anchored_path;
    use wisland_core::theme::{ThemeMode, ThemeState};

    #[test]
    fn opening_and_collapsing_keep_native_source_and_identity_transform() {
        use windows::Win32::Graphics::DirectComposition::{
            DCompositionCreateDevice, IDCompositionDevice,
        };
        use windows::Win32::Graphics::Dxgi::{DXGI_MATRIX_3X2_F, IDXGISwapChain2};
        let device: IDCompositionDevice =
            unsafe { DCompositionCreateDevice(None::<&IDXGIDevice>) }.unwrap();
        let visual = unsafe { device.CreateVisual() }.unwrap();
        let mut renderer = unsafe {
            LiquidGlassRenderer::new_for_composition_visual(
                visual.as_raw(),
                1524,
                256,
                GpuPreference::Software,
                "",
            )
        }
        .unwrap();
        unsafe { device.Commit().unwrap() };
        let palette = *ThemeState::new(ThemeMode::Dark).palette();
        let expanded = ExpandedRenderState {
            active_tab: crate::PageKey::Stocks,
            ..Default::default()
        };
        let compact = CompactRenderState {
            mode: crate::CompactViewMode::Media,
            media_title: "Test".into(),
            ..Default::default()
        };
        // A collapsing pill is still drawn in the tall buffer for several frames.
        for (height, width, moving) in [
            (256, 334., false),
            (1140, 420., true),
            (1140, 640., true),
            (1140, 640., false),
            (1140, 360., true),
            (1140, 334., true),
            (256, 334., false),
        ] {
            renderer.resize(1524, height, 2.);
            let open = width >= 600.;
            let body = RectF {
                x: (762. - width) / 2.,
                y: 0.,
                w: width,
                h: if open { 396. } else { 36. },
            };
            let paths = IslandPaths {
                body: anchored_path(body, Edge::Top, 13., 18.),
                ..Default::default()
            };
            let frame = GlassFrame {
                viewport_logical: (762., height as f32 / 2.),
                dpi_scale: 2.,
                body_rect: body,
                paths: &paths,
                palette,
                edge: Edge::Top,
                breath_color: palette.text,
                breath_alpha: 0.,
                breath_band_px: 0.,
                use_backdrop: false,
                compact: (!open).then_some(&compact),
                compact_alpha: if open { 0. } else { 1. },
                mini_blend: 0.,
                expanded: open.then_some(&expanded),
                expanded_alpha: if open { 1. } else { 0. },
            };
            renderer.render_update(&frame, moving, None).unwrap();
            let Surface::Gpu { swap_chain, .. } = &renderer.surface else {
                unreachable!()
            };
            let chain: IDXGISwapChain2 = swap_chain.cast().unwrap();
            let (mut w, mut h) = (0, 0);
            let (mut dx, mut dy) = (0., 0.);
            let mut matrix = DXGI_MATRIX_3X2_F::default();
            unsafe {
                chain.GetSourceSize(&mut w, &mut h).unwrap();
                chain.GetMatrixTransform(&mut matrix).unwrap();
                renderer.d2d_ctx.GetDpi(&mut dx, &mut dy);
            }
            assert_eq!((w, h), (1524, height));
            assert_eq!(
                (matrix._11, matrix._22, matrix._31, matrix._32),
                (1., 1., 0., 0.)
            );
            assert_eq!((dx, dy), (192., 192.));
        }
    }

    #[test]
    fn composed_strip_reuses_chain_and_recovers_from_failed_publish() {
        use windows::Win32::Graphics::DirectComposition::{
            DCompositionCreateDevice, IDCompositionDevice,
        };
        let device: IDCompositionDevice =
            unsafe { DCompositionCreateDevice(None::<&IDXGIDevice>) }.unwrap();
        let visual = unsafe { device.CreateVisual() }.unwrap();
        let mut renderer = unsafe {
            LiquidGlassRenderer::new_for_composition_visual(
                visual.as_raw(),
                480,
                128,
                GpuPreference::Software,
                "",
            )
        }
        .unwrap();
        let body = RectF {
            x: 120.,
            y: 284.,
            w: 240.,
            h: 36.,
        };
        let paths = IslandPaths {
            body: anchored_path(body, Edge::Bottom, 13., 18.),
            ..Default::default()
        };
        let palette = *ThemeState::new(ThemeMode::Dark).palette();
        let frame = GlassFrame {
            viewport_logical: (480., 320.),
            dpi_scale: 1.,
            body_rect: body,
            paths: &paths,
            palette,
            edge: Edge::Bottom,
            breath_color: palette.text,
            breath_alpha: 0.,
            breath_band_px: 0.,
            use_backdrop: false,
            compact: None,
            compact_alpha: 0.,
            mini_blend: 0.,
            expanded: None,
            expanded_alpha: 0.,
        };
        let publish = |chain: &IDXGISwapChain1, (_, y): (u32, u32)| unsafe {
            visual.SetOffsetY2(y as f32)?;
            visual.SetContent(chain)?;
            device.Commit()
        };
        renderer
            .render_composed(&frame, (480, 128), (0, 192), publish)
            .unwrap();
        let failed = renderer.render_composed(&frame, (480, 320), (0, 0), |_, _| {
            Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::E_FAIL,
            ))
        });
        assert!(failed.is_err());
        assert_eq!(renderer.phys_height, 128);
        assert_eq!(renderer.composition_origin, Some((0, 192)));
        for height in [128, 320, 128, 320, 128] {
            let offset = (0, 320 - height);
            renderer
                .render_composed(&frame, (480, height), offset, publish)
                .unwrap();
            renderer
                .render_composed(&frame, (480, height), offset, |_, _| {
                    panic!("unchanged strip was republished")
                })
                .unwrap();
            let Surface::Gpu { swap_chain, .. } = &renderer.surface else {
                unreachable!()
            };
            let desc = unsafe { swap_chain.GetDesc1() }.unwrap();
            assert_eq!((desc.Width, desc.Height), (480, height));
        }
    }

    #[test]
    fn adapter_handoff_preserves_old_chain_on_failure_and_skips_same_device() {
        use windows::Win32::Graphics::DirectComposition::{
            DCompositionCreateDevice, IDCompositionDevice,
        };
        let device: IDCompositionDevice =
            unsafe { DCompositionCreateDevice(None::<&IDXGIDevice>) }.unwrap();
        let visual = unsafe { device.CreateVisual() }.unwrap();
        // WARP stands in for the previous device on single-GPU test machines.
        let mut old = unsafe {
            LiquidGlassRenderer::new_for_composition_visual(
                visual.as_raw(),
                320,
                128,
                GpuPreference::Software,
                "",
            )
        }
        .unwrap();
        let body = RectF {
            x: 30.,
            y: 0.,
            w: 260.,
            h: 36.,
        };
        let paths = IslandPaths {
            body: anchored_path(body, Edge::Top, 12., 18.),
            ..Default::default()
        };
        let palette = *ThemeState::new(ThemeMode::Dark).palette();
        let frame = GlassFrame {
            viewport_logical: (320., 128.),
            dpi_scale: 1.,
            body_rect: body,
            paths: &paths,
            palette,
            edge: Edge::Top,
            breath_color: palette.text,
            breath_alpha: 0.,
            breath_band_px: 0.,
            use_backdrop: false,
            compact: None,
            compact_alpha: 0.,
            mini_blend: 0.,
            expanded: None,
            expanded_alpha: 0.,
        };
        let publish = |chain: &IDXGISwapChain1, _| unsafe {
            visual.SetContent(chain)?;
            device.Commit()
        };
        let size = (320, 128);
        old.render_composed(&frame, size, (0, 0), publish).unwrap();
        let Some(mut next) = old.replacement_for_auto("").unwrap() else {
            // The OS may already have selected the software adapter.
            return;
        };
        assert!(next.replacement_for_auto("").unwrap().is_none());
        let result = next.render_composed(&frame, size, (0, 0), |chain, _| unsafe {
            visual.SetContent(chain)?;
            Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::E_FAIL,
            ))
        });
        assert!(result.is_err());
        old.invalidate_composition_binding();
        let mut restored = false;
        old.render_composed(&frame, size, (0, 0), |chain, origin| {
            restored = true;
            publish(chain, origin)
        })
        .unwrap();
        assert!(restored);
        next.render_composed(&frame, size, (0, 0), publish).unwrap();
        drop(old);
        next.render_composed(&frame, size, (0, 0), |_, _| panic!("already bound"))
            .unwrap();
    }

    #[test]
    fn damage_stays_inside_the_surface() {
        let r = RectF {
            x: -3.,
            y: 30.4,
            w: 99.,
            h: 25.,
        };
        let damage = damage_rect(r, 2., 2., 140, 100).unwrap();
        assert_eq!(
            (damage.left, damage.top, damage.right, damage.bottom),
            (0, 60, 140, 100)
        );
        assert!(damage_rect(r, 2., 2., 140, 30).is_none());
    }

    #[test]
    fn software_surface_preserves_transparency_blur_and_color_channels() {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED,
                w!("STATIC"),
                w!("Wisland test"),
                WS_POPUP,
                0,
                0,
                240,
                96,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let mut renderer = LiquidGlassRenderer::new_layered(hwnd.0 as isize, 240, 96, "").unwrap();
        assert!(renderer.has_brand_icon("mail"));
        let body = RectF {
            x: 20.,
            y: 0.,
            w: 200.,
            h: 52.,
        };
        let paths = IslandPaths {
            body: anchored_path(body, Edge::Top, 10., 16.),
            ..Default::default()
        };
        let palette = *ThemeState::new(ThemeMode::Dark).palette();
        let frame = GlassFrame {
            viewport_logical: (240., 96.),
            dpi_scale: 1.,
            body_rect: body,
            paths: &paths,
            palette,
            edge: Edge::Top,
            breath_color: palette.text,
            breath_alpha: 0.,
            breath_band_px: 0.,
            use_backdrop: true,
            compact: None,
            compact_alpha: 0.,
            mini_blend: 0.,
            expanded: None,
            expanded_alpha: 0.,
        };
        for (fill, channel) in [([255, 0, 0, 255], 2), ([0, 0, 255, 255], 0)] {
            renderer.upload_backdrop(30, 12, &fill.repeat(360));
            assert!(renderer.backdrop_brush.is_some());
            renderer.render_frame(&frame).unwrap();
            let Surface::Layered(surface) = &renderer.surface else {
                unreachable!()
            };
            assert_eq!(surface.pixel(5, 90), [0; 4]);
            let center = surface.pixel(120, 26);
            assert!(center[3] > 240 && center[channel] > center[1], "{center:?}");
        }
        let mut compact = CompactRenderState {
            time_text: "12:00".into(),
            ..Default::default()
        };
        let mut edge = |time| {
            compact.anim_time_s = time;
            let glass = GlassFrame {
                compact: Some(&compact),
                compact_alpha: 1.,
                ..frame
            };
            renderer.render_frame(&glass).unwrap();
            let Surface::Layered(surface) = &renderer.surface else {
                unreachable!()
            };
            surface.pixel(120, 52)
        };
        let bright = edge(0.);
        let dim = edge(std::f32::consts::FRAC_PI_2 / 0.55);
        assert!(bright[1] > dim[1] + 10, "bright {bright:?}, dim {dim:?}");
        drop(renderer);
        unsafe { DestroyWindow(hwnd).unwrap() };
    }
}
