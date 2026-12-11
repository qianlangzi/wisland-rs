use std::ffi::c_void;

use bytemuck::{Pod, Zeroable};
use thiserror::Error;
use tracing::info;
use wgpu::util::DeviceExt;
use wisland_core::shape::{Edge, RectF};
use wisland_core::state::IslandPaths;
use wisland_core::theme::{Palette, Rgba};

use crate::tessellate::{GlassVertex, MeshBuffers, tessellate_fill, tessellate_shadow, tessellate_stroke};

const MSAA_SAMPLES: u32 = 4;

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("failed to create wgpu surface: {0}")]
    CreateSurface(#[from] wgpu::CreateSurfaceError),
    #[error("no compatible DX12 GPU adapter found")]
    NoAdapter,
    #[error("failed to request GPU device: {0}")]
    RequestDevice(#[from] wgpu::RequestDeviceError),
    #[error("surface acquisition failed: {0}")]
    Surface(#[from] wgpu::SurfaceError),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GpuPreference {
    /// Defaults to integrated GPU (Intel Arc Graphics) so dGPU stays asleep.
    #[default]
    LowPower,
    HighPerformance,
}

impl From<GpuPreference> for wgpu::PowerPreference {
    fn from(pref: GpuPreference) -> Self {
        match pref {
            GpuPreference::LowPower => wgpu::PowerPreference::LowPower,
            GpuPreference::HighPerformance => wgpu::PowerPreference::HighPerformance,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GlassUniforms {
    viewport_size: [f32; 2],
    _pad0: [f32; 2],
    body_rect: [f32; 4],
    tint1: [f32; 4],
    tint2: [f32; 4],
    rim_top: [f32; 4],
    rim_bottom: [f32; 4],
    outline: [f32; 4],
    breath_color: [f32; 4],
    flags: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct BlurParams {
    texel_size: [f32; 2],
    offset: f32,
    _pad: f32,
}

pub struct GlassFrame<'a> {
    pub viewport_logical: (f32, f32),
    pub body_rect: RectF,
    pub paths: &'a IslandPaths,
    pub palette: Palette,
    pub edge: Edge,
    pub breath_color: Rgba,
    pub breath_alpha: f32,
    pub breath_band_px: f32,
    pub use_backdrop: bool,
}

struct BackdropTargets {
    width: u32,
    height: u32,
    src_tex: wgpu::Texture,
    src_view: wgpu::TextureView,
    ping_view: wgpu::TextureView,
    pong_view: wgpu::TextureView,
}

pub struct LiquidGlassRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    adapter_name: String,

    msaa_view: wgpu::TextureView,

    glass_uniform_buf: wgpu::Buffer,
    glass_bind_group_layout: wgpu::BindGroupLayout,
    glass_bind_group: wgpu::BindGroup,
    linear_sampler: wgpu::Sampler,

    solid_pipeline: wgpu::RenderPipeline,
    fill_pipeline: wgpu::RenderPipeline,
    rim_pipeline: wgpu::RenderPipeline,

    blur_bgl: wgpu::BindGroupLayout,
    blur_down_pipeline: wgpu::RenderPipeline,
    blur_up_pipeline: wgpu::RenderPipeline,
    blur_param_buf: wgpu::Buffer,
    backdrop: BackdropTargets,
    has_backdrop_data: bool,
}

impl LiquidGlassRenderer {
    /// Creates a DirectComposition-backed DX12 `wgpu` renderer bound to an `IDCompositionVisual`.
    ///
    /// # Safety
    /// `visual_ptr` must be a valid `IDCompositionVisual` pointer whose owning `IDCompositionDevice`
    /// remains alive while this renderer exists.
    pub unsafe fn new_for_composition_visual(
        visual_ptr: *mut c_void,
        phys_width: u32,
        phys_height: u32,
        pref: GpuPreference,
    ) -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            ..Default::default()
        });

        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CompositionVisual(visual_ptr))
        }?;

        let adapter = pollster_block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: pref.into(),
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .ok_or(RenderError::NoAdapter)?;

        let info = adapter.get_info();
        let adapter_name = info.name.clone();
        info!(adapter = %adapter_name, backend = ?info.backend, "selected GPU adapter");

        let (device, queue) = pollster_block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("wisland-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_defaults()
                    .using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
            },
            None,
        ))?;

        let caps = surface.get_capabilities(&adapter);
        let format = if caps.formats.contains(&wgpu::TextureFormat::Bgra8Unorm) {
            wgpu::TextureFormat::Bgra8Unorm
        } else {
            caps.formats[0]
        };
        let alpha_mode = if caps
            .alpha_modes
            .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
        {
            wgpu::CompositeAlphaMode::PreMultiplied
        } else {
            caps.alpha_modes[0]
        };

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: phys_width.max(1),
            height: phys_height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let msaa_view = create_msaa_view(&device, config.width, config.height, format);

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("wisland-linear-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let glass_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("wisland-glass-uniforms"),
            size: std::mem::size_of::<GlassUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let glass_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("wisland-glass-bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let backdrop = create_backdrop_targets(&device, 64, 64);
        let glass_bind_group = create_glass_bind_group(
            &device,
            &glass_bind_group_layout,
            &glass_uniform_buf,
            &backdrop.pong_view,
            &linear_sampler,
        );

        let glass_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("wisland-liquid-glass-wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/liquid_glass.wgsl").into()),
        });

        let glass_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("wisland-glass-pl"),
                bind_group_layouts: &[&glass_bind_group_layout],
                push_constant_ranges: &[],
            });

        let solid_pipeline = create_glass_pipeline(
            &device,
            &glass_pipeline_layout,
            &glass_shader,
            "fs_solid",
            format,
            "wisland-solid-pipeline",
        );
        let fill_pipeline = create_glass_pipeline(
            &device,
            &glass_pipeline_layout,
            &glass_shader,
            "fs_glass_fill",
            format,
            "wisland-fill-pipeline",
        );
        let rim_pipeline = create_glass_pipeline(
            &device,
            &glass_pipeline_layout,
            &glass_shader,
            "fs_rim_stroke",
            format,
            "wisland-rim-pipeline",
        );

        // Kawase blur pipelines
        let blur_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("wisland-kawase-blur-wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/kawase_blur.wgsl").into()),
        });
        let blur_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("wisland-blur-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let blur_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("wisland-blur-pl"),
            bind_group_layouts: &[&blur_bgl],
            push_constant_ranges: &[],
        });
        let blur_down_pipeline = create_blur_pipeline(
            &device,
            &blur_pl,
            &blur_shader,
            "fs_kawase_down",
            "wisland-blur-down",
        );
        let blur_up_pipeline = create_blur_pipeline(
            &device,
            &blur_pl,
            &blur_shader,
            "fs_kawase_up",
            "wisland-blur-up",
        );
        let blur_param_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("wisland-blur-params"),
            size: std::mem::size_of::<BlurParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            surface,
            device,
            queue,
            config,
            adapter_name,
            msaa_view,
            glass_uniform_buf,
            glass_bind_group_layout,
            glass_bind_group,
            linear_sampler,
            solid_pipeline,
            fill_pipeline,
            rim_pipeline,
            blur_bgl,
            blur_down_pipeline,
            blur_up_pipeline,
            blur_param_buf,
            backdrop,
            has_backdrop_data: false,
        })
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    pub fn resize(&mut self, phys_width: u32, phys_height: u32) {
        let w = phys_width.max(1);
        let h = phys_height.max(1);
        if self.config.width == w && self.config.height == h {
            return;
        }
        self.config.width = w;
        self.config.height = h;
        self.surface.configure(&self.device, &self.config);
        self.msaa_view = create_msaa_view(&self.device, w, h, self.config.format);
    }

    /// Uploads a captured downscaled RGBA8 screen region and executes GPU Dual-Pass Kawase Blur.
    pub fn upload_backdrop(&mut self, width: u32, height: u32, rgba: &[u8]) {
        if width == 0 || height == 0 || rgba.len() < (width * height * 4) as usize {
            return;
        }
        if self.backdrop.width != width || self.backdrop.height != height {
            self.backdrop = create_backdrop_targets(&self.device, width, height);
            self.glass_bind_group = create_glass_bind_group(
                &self.device,
                &self.glass_bind_group_layout,
                &self.glass_uniform_buf,
                &self.backdrop.pong_view,
                &self.linear_sampler,
            );
        }

        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.backdrop.src_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        let texel = [1.0 / width as f32, 1.0 / height as f32];
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("wisland-kawase-encoder"),
            });

        // Pass 1: Downsample src -> ping
        self.queue.write_buffer(
            &self.blur_param_buf,
            0,
            bytemuck::bytes_of(&BlurParams {
                texel_size: texel,
                offset: 1.5,
                _pad: 0.0,
            }),
        );
        let bg_down = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("wisland-blur-bg-down"),
            layout: &self.blur_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&self.backdrop.src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.blur_param_buf.as_entire_binding(),
                },
            ],
        });
        {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("wisland-kawase-down"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.backdrop.ping_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            rp.set_pipeline(&self.blur_down_pipeline);
            rp.set_bind_group(0, &bg_down, &[]);
            rp.draw(0..3, 0..1);
        }

        // Pass 2: Upsample ping -> pong
        let bg_up = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("wisland-blur-bg-up"),
            layout: &self.blur_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&self.backdrop.ping_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.blur_param_buf.as_entire_binding(),
                },
            ],
        });
        {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("wisland-kawase-up"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.backdrop.pong_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            rp.set_pipeline(&self.blur_up_pipeline);
            rp.set_bind_group(0, &bg_up, &[]);
            rp.draw(0..3, 0..1);
        }

        self.queue.submit(Some(encoder.finish()));
        self.has_backdrop_data = true;
    }

    pub fn render_frame(&mut self, frame: &GlassFrame<'_>) -> Result<(), RenderError> {
        let surface_tex = self.surface.get_current_texture()?;
        let resolve_view = surface_tex
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut path_slices: Vec<&[wisland_core::shape::PathCmd]> = Vec::with_capacity(3);
        if !frame.paths.body.is_empty() {
            path_slices.push(&frame.paths.body);
        }
        if let Some(neck) = &frame.paths.neck {
            if !neck.is_empty() {
                path_slices.push(neck);
            }
        }
        if let Some(drip) = &frame.paths.drip {
            if !drip.is_empty() {
                path_slices.push(drip);
            }
        }

        let edge_idx = match frame.edge {
            Edge::Top => 0.0,
            Edge::Bottom => 1.0,
            Edge::Left => 2.0,
            Edge::Right => 3.0,
        };
        let uniforms = GlassUniforms {
            viewport_size: [frame.viewport_logical.0, frame.viewport_logical.1],
            _pad0: [0.0, 0.0],
            body_rect: [
                frame.body_rect.x,
                frame.body_rect.y,
                frame.body_rect.w,
                frame.body_rect.h,
            ],
            tint1: frame.palette.tint.to_f32_array(),
            tint2: frame
                .palette
                .tint2
                .map(Rgba::to_f32_array)
                .unwrap_or([0.0, 0.0, 0.0, 0.0]),
            rim_top: frame.palette.rim1.to_f32_array(),
            rim_bottom: frame.palette.rim2.to_f32_array(),
            outline: frame.palette.outline.to_f32_array(),
            breath_color: {
                let mut c = frame.breath_color.to_f32_array();
                c[3] = frame.breath_alpha.clamp(0.0, 1.0);
                c
            },
            flags: [
                edge_idx,
                frame.breath_band_px,
                if frame.use_backdrop && self.has_backdrop_data {
                    1.0
                } else {
                    0.0
                },
                1.0,
            ],
        };
        self.queue
            .write_buffer(&self.glass_uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        let shadow_mesh = tessellate_shadow(&path_slices);
        let fill_mesh = tessellate_fill(&path_slices, [1.0, 1.0, 1.0, 1.0]);
        let outline_mesh = tessellate_stroke(
            &path_slices,
            1.6,
            frame.palette.outline.to_f32_array(),
            (0.0, 0.0),
        );
        let rim_mesh = tessellate_stroke(&path_slices, 1.0, [1.0, 1.0, 1.0, 1.0], (0.0, 0.0));

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("wisland-frame-encoder"),
            });

        let draw_shadow = upload_mesh(&self.device, &shadow_mesh);
        let draw_fill = upload_mesh(&self.device, &fill_mesh);
        let draw_outline = upload_mesh(&self.device, &outline_mesh);
        let draw_rim = upload_mesh(&self.device, &rim_mesh);

        {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("wisland-main-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.msaa_view,
                    resolve_target: Some(&resolve_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            rp.set_bind_group(0, &self.glass_bind_group, &[]);

            if let Some((vb, ib, count)) = &draw_shadow {
                rp.set_pipeline(&self.solid_pipeline);
                rp.set_vertex_buffer(0, vb.slice(..));
                rp.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                rp.draw_indexed(0..*count, 0, 0..1);
            }
            if let Some((vb, ib, count)) = &draw_fill {
                rp.set_pipeline(&self.fill_pipeline);
                rp.set_vertex_buffer(0, vb.slice(..));
                rp.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                rp.draw_indexed(0..*count, 0, 0..1);
            }
            if let Some((vb, ib, count)) = &draw_outline {
                rp.set_pipeline(&self.solid_pipeline);
                rp.set_vertex_buffer(0, vb.slice(..));
                rp.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                rp.draw_indexed(0..*count, 0, 0..1);
            }
            if let Some((vb, ib, count)) = &draw_rim {
                rp.set_pipeline(&self.rim_pipeline);
                rp.set_vertex_buffer(0, vb.slice(..));
                rp.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                rp.draw_indexed(0..*count, 0, 0..1);
            }
        }

        self.queue.submit(Some(encoder.finish()));
        surface_tex.present();
        Ok(())
    }
}

/// Queries the adapter name that would be selected for the given `GpuPreference` (headless check).
pub fn probe_adapter_name(pref: GpuPreference) -> Option<String> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        ..Default::default()
    });
    let adapter = pollster_block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: pref.into(),
        compatible_surface: None,
        force_fallback_adapter: false,
    }))?;
    Some(adapter.get_info().name)
}

fn upload_mesh(device: &wgpu::Device, mesh: &MeshBuffers) -> Option<(wgpu::Buffer, wgpu::Buffer, u32)> {
    if mesh.is_empty() {
        return None;
    }
    let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("wisland-vb"),
        contents: bytemuck::cast_slice(&mesh.vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("wisland-ib"),
        contents: bytemuck::cast_slice(&mesh.indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    Some((vb, ib, mesh.indices.len() as u32))
}

fn create_msaa_view(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("wisland-msaa"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: MSAA_SAMPLES,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn create_backdrop_targets(device: &wgpu::Device, width: u32, height: u32) -> BackdropTargets {
    let make = |label: &str, usage: wgpu::TextureUsages| {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        (tex, view)
    };
    let (src_tex, src_view) = make(
        "wisland-bd-src",
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    let (_ping_tex, ping_view) = make(
        "wisland-bd-ping",
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let (_pong_tex, pong_view) = make(
        "wisland-bd-pong",
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    BackdropTargets {
        width,
        height,
        src_tex,
        src_view,
        ping_view,
        pong_view,
    }
}

fn create_glass_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform_buf: &wgpu::Buffer,
    backdrop_view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("wisland-glass-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(backdrop_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn create_glass_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fs_entry: &str,
    format: wgpu::TextureFormat,
    label: &str,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<GlassVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs_entry),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: MSAA_SAMPLES,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview: None,
        cache: None,
    })
}

fn create_blur_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fs_entry: &str,
    label: &str,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_fullscreen"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs_entry),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

/// Minimal single-future executor so `wisland-render` doesn't need an extra `pollster` dependency.
fn pollster_block_on<F: std::future::Future>(fut: F) -> F::Output {
    use std::task::{Context, Poll, Wake, Waker};
    struct NoopWake;
    impl Wake for NoopWake {
        fn wake(self: std::sync::Arc<Self>) {}
    }
    let waker = Waker::from(std::sync::Arc::new(NoopWake));
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}
