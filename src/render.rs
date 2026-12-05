use anyhow::{Context, Result, anyhow};
use bytemuck::{Pod, Zeroable};
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use std::ffi::c_void;
use std::ptr::NonNull;
use wgpu::util::DeviceExt;

use crate::config::{Backend, Config, GpuPreference, Mode};
use crate::sim::{CircleInstance, InstanceBuffers, LinkInstance};

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct GlobalsUniform {
    viewport_size: [f32; 2],
    scale: f32,
    link_half_width: f32,
    global_alpha: f32,
    _pad: [f32; 3],
}

pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: Option<wgpu::Adapter>,
    pub device: Option<wgpu::Device>,
    pub queue: Option<wgpu::Queue>,
    pub pipelines: Option<Pipelines>,
    pub backend_choice: Backend,
    pub gpu_preference: GpuPreference,
}

pub struct Pipelines {
    pub format: wgpu::TextureFormat,
    pub bind_group_layout: wgpu::BindGroupLayout,
    pub link_pipeline: wgpu::RenderPipeline,
    pub glow_pipeline: wgpu::RenderPipeline,
    pub dot_pipeline: wgpu::RenderPipeline,
}

pub struct SurfaceRenderer {
    pub surface: wgpu::Surface<'static>,
    pub config: wgpu::SurfaceConfiguration,
    globals_buf: wgpu::Buffer,
    globals_bg: wgpu::BindGroup,
    link_buf: DynamicBuffer<LinkInstance>,
    glow_buf: DynamicBuffer<CircleInstance>,
    dot_buf: DynamicBuffer<CircleInstance>,
    pub configured: bool,
}

struct DynamicBuffer<T: Pod> {
    buffer: wgpu::Buffer,
    capacity: usize,
    label: &'static str,
    _marker: std::marker::PhantomData<T>,
}

impl<T: Pod> DynamicBuffer<T> {
    fn new(device: &wgpu::Device, initial_capacity: usize, label: &'static str) -> Self {
        let cap = initial_capacity.max(1);
        let size = (cap * std::mem::size_of::<T>()) as u64;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            buffer,
            capacity: cap,
            label,
            _marker: std::marker::PhantomData,
        }
    }

    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[T]) {
        if data.is_empty() {
            return;
        }
        if data.len() > self.capacity {
            let new_cap = data.len().next_power_of_two().max(self.capacity * 2);
            let size = (new_cap * std::mem::size_of::<T>()) as u64;
            self.buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.capacity = new_cap;
        }
        queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(data));
    }
}

pub struct FrameParams<'a> {
    pub logical_w: f32,
    pub logical_h: f32,
    pub scale: f32,
    pub global_alpha: f32,
    pub cfg: &'a Config,
    pub instances: &'a InstanceBuffers,
}

impl Gpu {
    pub fn new(backend: Backend, gpu_preference: GpuPreference) -> Self {
        let backends = match backend {
            Backend::Auto => wgpu::Backends::VULKAN | wgpu::Backends::GL,
            Backend::Vulkan => wgpu::Backends::VULKAN,
            Backend::Gl => wgpu::Backends::GL,
        };
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        Self {
            instance,
            adapter: None,
            device: None,
            queue: None,
            pipelines: None,
            backend_choice: backend,
            gpu_preference,
        }
    }

    /// Create a `wgpu::Surface` for a Wayland `wl_surface` + `wl_display` pointer pair.
    ///
    /// # Safety
    /// Both `display` and `surface` must remain valid for as long as the returned
    /// `SurfaceRenderer` (and its `wgpu::Surface`) is alive.
    pub unsafe fn create_surface_renderer(
        &mut self,
        display: *mut c_void,
        wl_surface: *mut c_void,
        width: u32,
        height: u32,
        mode: Mode,
    ) -> Result<SurfaceRenderer> {
        let raw_display = RawDisplayHandle::Wayland(WaylandDisplayHandle::new(
            NonNull::new(display).ok_or_else(|| anyhow!("null wl_display"))?,
        ));
        let raw_window = RawWindowHandle::Wayland(WaylandWindowHandle::new(
            NonNull::new(wl_surface).ok_or_else(|| anyhow!("null wl_surface"))?,
        ));

        let surface = unsafe {
            self.instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(raw_display),
                    raw_window_handle: raw_window,
                })
        }
        .context("failed to create wgpu surface for wl_surface")?;

        self.ensure_device(&surface)?;

        let adapter = self.adapter.as_ref().unwrap();
        let device = self.device.as_ref().unwrap();
        let caps = surface.get_capabilities(adapter);

        let format = pick_format(&caps.formats);
        let present_mode = pick_present_mode(&caps.present_modes);
        let alpha_mode = pick_alpha_mode(&caps.alpha_modes, mode);

        log::info!(
            "Surface config: format={format:?}, present={present_mode:?}, alpha={alpha_mode:?}, size={}x{}",
            width.max(1),
            height.max(1)
        );

        if self.pipelines.is_none() || self.pipelines.as_ref().unwrap().format != format {
            self.pipelines = Some(Pipelines::new(device, format));
        }

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            present_mode,
            desired_maximum_frame_latency: 1,
            alpha_mode,
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Srgb,
        };

        let configured = if width > 0 && height > 0 {
            surface.configure(device, &config);
            true
        } else {
            false
        };

        let pipelines = self.pipelines.as_ref().unwrap();
        let initial_globals = GlobalsUniform {
            viewport_size: [width.max(1) as f32, height.max(1) as f32],
            scale: 1.0,
            link_half_width: 0.5,
            global_alpha: 1.0,
            _pad: [0.0; 3],
        };
        let globals_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("globals"),
            contents: bytemuck::bytes_of(&initial_globals),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals_bg"),
            layout: &pipelines.bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buf.as_entire_binding(),
            }],
        });

        Ok(SurfaceRenderer {
            surface,
            config,
            globals_buf,
            globals_bg,
            link_buf: DynamicBuffer::new(device, 2048, "link_instances"),
            glow_buf: DynamicBuffer::new(device, 512, "glow_instances"),
            dot_buf: DynamicBuffer::new(device, 1024, "dot_instances"),
            configured,
        })
    }

    fn ensure_device(&mut self, compatible_surface: &wgpu::Surface<'static>) -> Result<()> {
        if self.device.is_some() {
            return Ok(());
        }
        let primary_pref = match self.gpu_preference {
            GpuPreference::Auto | GpuPreference::HighPerformance => {
                wgpu::PowerPreference::HighPerformance
            }
            GpuPreference::LowPower => wgpu::PowerPreference::LowPower,
        };
        let adapter = pollster::block_on(self.instance.request_adapter(
            &wgpu::RequestAdapterOptions {
                power_preference: primary_pref,
                compatible_surface: Some(compatible_surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            },
        ))
        .or_else(|_| {
            pollster::block_on(self.instance.request_adapter(
                &wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::None,
                    compatible_surface: Some(compatible_surface),
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                },
            ))
        })
        .map_err(|e| anyhow!("no suitable GPU adapter found (backend={:?}): {e}", self.backend_choice))?;

        let info = adapter.get_info();
        log::info!(
            "Using GPU adapter: {} ({:?}, {:?})",
            info.name,
            info.device_type,
            info.backend
        );

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("omarchy-particles"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                .using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        }))
        .context("failed to request wgpu device")?;

        self.adapter = Some(adapter);
        self.device = Some(device);
        self.queue = Some(queue);
        Ok(())
    }

    pub fn reconfigure(&self, renderer: &mut SurfaceRenderer, phys_w: u32, phys_h: u32) {
        if phys_w == 0 || phys_h == 0 {
            return;
        }
        if renderer.configured && renderer.config.width == phys_w && renderer.config.height == phys_h
        {
            return;
        }
        if let Some(device) = &self.device {
            renderer.config.width = phys_w;
            renderer.config.height = phys_h;
            renderer.surface.configure(device, &renderer.config);
            renderer.configured = true;
        }
    }

    /// Render a frame. Calls `before_present` right before `frame.present()` so the caller can
    /// request the next `wl_surface.frame` callback on the same commit!
    pub fn render<F>(
        &self,
        renderer: &mut SurfaceRenderer,
        params: FrameParams<'_>,
        before_present: F,
    ) -> Result<()>
    where
        F: FnOnce(),
    {
        let FrameParams {
            logical_w,
            logical_h,
            scale,
            global_alpha,
            cfg,
            instances,
        } = params;
        if !renderer.configured {
            return Ok(());
        }
        let device = self.device.as_ref().ok_or_else(|| anyhow!("no device"))?;
        let queue = self.queue.as_ref().ok_or_else(|| anyhow!("no queue"))?;
        let pipelines = self.pipelines.as_ref().ok_or_else(|| anyhow!("no pipelines"))?;

        let frame = match renderer.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                renderer.surface.configure(device, &renderer.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(anyhow!("surface validation error"));
            }
        };

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let globals = GlobalsUniform {
            viewport_size: [logical_w.max(1.0), logical_h.max(1.0)],
            scale: scale.max(0.5),
            link_half_width: cfg.link_width * 0.5,
            global_alpha: global_alpha.clamp(0.0, 1.0),
            _pad: [0.0; 3],
        };
        queue.write_buffer(&renderer.globals_buf, 0, bytemuck::bytes_of(&globals));

        renderer.link_buf.upload(device, queue, &instances.links);
        renderer.glow_buf.upload(device, queue, &instances.glows);
        renderer.dot_buf.upload(device, queue, &instances.dots);

        let bg = cfg.background.0;
        let ga = f64::from(globals.global_alpha);
        let clear = wgpu::Color {
            r: f64::from(bg[0]) * ga,
            g: f64::from(bg[1]) * ga,
            b: f64::from(bg[2]) * ga,
            a: ga,
        };

        log::trace!(
            "render {}x{} scale={} alpha={:.2} links={} glows={} dots={}",
            logical_w,
            logical_h,
            scale,
            globals.global_alpha,
            instances.links.len(),
            instances.glows.len(),
            instances.dots.len()
        );

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("frame_encoder"),
        });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("particles_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });

            pass.set_bind_group(0, &renderer.globals_bg, &[]);

            if !instances.links.is_empty() {
                pass.set_pipeline(&pipelines.link_pipeline);
                pass.set_vertex_buffer(0, renderer.link_buf.buffer.slice(..));
                pass.draw(0..6, 0..instances.links.len() as u32);
            }
            if !instances.glows.is_empty() {
                pass.set_pipeline(&pipelines.glow_pipeline);
                pass.set_vertex_buffer(0, renderer.glow_buf.buffer.slice(..));
                pass.draw(0..6, 0..instances.glows.len() as u32);
            }
            if !instances.dots.is_empty() {
                pass.set_pipeline(&pipelines.dot_pipeline);
                pass.set_vertex_buffer(0, renderer.dot_buf.buffer.slice(..));
                pass.draw(0..6, 0..instances.dots.len() as u32);
            }
        }

        queue.submit(std::iter::once(encoder.finish()));
        before_present();
        queue.present(frame);
        Ok(())
    }
}

impl Pipelines {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("particles_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("particles_layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        // Preserves dst.a = global_alpha while compositing premultiplied RGB over the scene.
        let blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };

        let link_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<LinkInstance>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 8,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let circle_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<CircleInstance>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 8,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let make_pipeline = |label, vs, fs, vb_layout| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(vb_layout)],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        let link_pipeline = make_pipeline("link_pipeline", "vs_link", "fs_link", link_layout);
        let glow_pipeline =
            make_pipeline("glow_pipeline", "vs_circle", "fs_glow", circle_layout.clone());
        let dot_pipeline = make_pipeline("dot_pipeline", "vs_circle", "fs_dot", circle_layout);

        Self {
            format,
            bind_group_layout,
            link_pipeline,
            glow_pipeline,
            dot_pipeline,
        }
    }
}

fn pick_format(formats: &[wgpu::TextureFormat]) -> wgpu::TextureFormat {
    // Prefer non-sRGB formats so alpha blending happens in gamma space, matching HTML5/QML Canvas.
    for preferred in [
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Rgba8Unorm,
    ] {
        if formats.contains(&preferred) {
            return preferred;
        }
    }
    formats
        .iter()
        .copied()
        .find(|f| f.remove_srgb_suffix() == *f)
        .unwrap_or(formats[0])
}

fn pick_present_mode(modes: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    // Non-blocking modes keep the Wayland event loop responsive; wl_surface.frame drives pacing.
    for preferred in [
        wgpu::PresentMode::Mailbox,
        wgpu::PresentMode::Immediate,
        wgpu::PresentMode::Fifo,
    ] {
        if modes.contains(&preferred) {
            return preferred;
        }
    }
    modes[0]
}

fn pick_alpha_mode(modes: &[wgpu::CompositeAlphaMode], mode: Mode) -> wgpu::CompositeAlphaMode {
    let prefs: &[wgpu::CompositeAlphaMode] = match mode {
        Mode::Background => &[
            wgpu::CompositeAlphaMode::Opaque,
            wgpu::CompositeAlphaMode::PreMultiplied,
            wgpu::CompositeAlphaMode::Auto,
        ],
        Mode::Screensaver => &[
            wgpu::CompositeAlphaMode::PreMultiplied,
            wgpu::CompositeAlphaMode::Auto,
            wgpu::CompositeAlphaMode::Opaque,
        ],
    };
    for &p in prefs {
        if modes.contains(&p) {
            return p;
        }
    }
    modes[0]
}
