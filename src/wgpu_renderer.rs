use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use winit::window::Window;

use crate::{Fault, OVERLAY, Renderer};
use crate::load::LoadController;
use crate::options::{Api, Options, Present};

const LOAD_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

pub struct WgpuRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    load_pipeline: wgpu::RenderPipeline,
    present_pipeline: wgpu::RenderPipeline,
    overlay_pipeline: wgpu::RenderPipeline,
    offscreen: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    readback_mapped: Arc<AtomicBool>,
    readback_busy: bool,
    options: Options,
    info: String,
}

impl WgpuRenderer {
    pub fn new(window: Arc<Window>, options: &Options) -> Result<Self, String> {
        let backends = if options.api == Api::WgpuDx12 { wgpu::Backends::DX12 } else { wgpu::Backends::VULKAN };
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            flags: wgpu::InstanceFlags::default(),
            memory_budget_thresholds: Default::default(),
            backend_options: Default::default(),
            display: None,
        });
        let surface = instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
        let mut adapters: Vec<_> = pollster::block_on(instance.enumerate_adapters(backends))
            .into_iter()
            .filter(|a| a.is_surface_supported(&surface) && a.get_info().name.to_lowercase().contains(&options.adapter))
            .collect();
        adapters.sort_by_key(|a| match a.get_info().device_type {
            wgpu::DeviceType::DiscreteGpu => 0,
            wgpu::DeviceType::IntegratedGpu => 1,
            _ => 2,
        });
        let adapter = adapters.into_iter().next().ok_or("no matching GPU")?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: wgpu::Features::TIMESTAMP_QUERY,
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;

        let caps = surface.get_capabilities(&adapter);
        let present_mode = match options.present {
            Present::Fifo => wgpu::PresentMode::Fifo,
            Present::Mailbox => wgpu::PresentMode::Mailbox,
            Present::Immediate => wgpu::PresentMode::Immediate,
        };
        if !caps.present_modes.contains(&present_mode) {
            return Err(format!("{present_mode:?} is not supported (available: {:?})", caps.present_modes));
        }
        let format = caps.formats.iter().copied().find(|f| f.is_srgb()).unwrap_or(caps.formats[0]);
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width,
            height: size.height,
            present_mode,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(include_str!("scene.wgsl").into()),
        });
        let pipeline = |entry: &str, format| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let load_pipeline = pipeline("fs_load", LOAD_FORMAT);
        let present_pipeline = pipeline("fs_present", format);
        let overlay_pipeline = pipeline("fs_overlay", format);
        let (offscreen, bind_group) = create_offscreen(&device, &present_pipeline, size.width, size.height);
        let buffer = |usage| device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 16, usage, mapped_at_creation: false });
        let info = adapter.get_info();
        Ok(Self {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor { label: None, ty: wgpu::QueryType::Timestamp, count: 2 }),
            resolve: buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
            readback: buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST),
            readback_mapped: Arc::new(AtomicBool::new(false)),
            readback_busy: false,
            info: format!("{} / {} {}", info.name, info.driver, info.driver_info),
            surface,
            device,
            queue,
            config,
            load_pipeline,
            present_pipeline,
            overlay_pipeline,
            offscreen,
            bind_group,
            options: options.clone(),
        })
    }
}

fn create_offscreen(
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    width: u32,
    height: u32,
) -> (wgpu::TextureView, wgpu::BindGroup) {
    let view = device
        .create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: LOAD_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }],
    });
    (view, bind_group)
}

impl Renderer for WgpuRenderer {
    fn info(&self) -> &str {
        &self.info
    }

    fn resize(&mut self, width: u32, height: u32) {
        if (width, height) == (self.config.width, self.config.height) {
            return;
        }
        (self.config.width, self.config.height) = (width, height);
        self.surface.configure(&self.device, &self.config);
        (self.offscreen, self.bind_group) = create_offscreen(&self.device, &self.present_pipeline, width, height);
    }

    fn render(&mut self, load: &mut LoadController, fault: Fault) {
        let _ = self.device.poll(wgpu::PollType::Poll);
        if self.readback_busy && self.readback_mapped.swap(false, Ordering::Acquire) {
            let ticks: [u64; 2] = bytemuck::pod_read_unaligned(&self.readback.slice(..).get_mapped_range());
            self.readback.unmap();
            self.readback_busy = false;
            load.record(ticks[1].saturating_sub(ticks[0]) as f32 * self.queue.get_timestamp_period() / 1e6);
        }

        let output = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
            _ => return,
        };
        let screen = output.texture.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let clear = wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store };
        if self.options.early_clear {
            begin(&mut encoder, &screen, clear, None);
        }
        {
            let time = wgpu::RenderPassTimestampWrites {
                query_set: &self.queries,
                beginning_of_pass_write_index: Some(0),
                end_of_pass_write_index: None,
            };
            let mut pass = begin(&mut encoder, &self.offscreen, clear, Some(time));
            pass.set_pipeline(&self.load_pipeline);
            let n = load.iterations();
            pass.draw(0..3, n..n + 1);
        }
        {
            let load_op = if self.options.early_clear { wgpu::LoadOp::Load } else { clear.load };
            let time = wgpu::RenderPassTimestampWrites {
                query_set: &self.queries,
                beginning_of_pass_write_index: None,
                end_of_pass_write_index: Some(1),
            };
            let mut pass = begin(&mut encoder, &screen, wgpu::Operations { load: load_op, store: wgpu::StoreOp::Store }, Some(time));
            if fault != Fault::Black {
                pass.set_pipeline(&self.present_pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        let measure = !self.readback_busy;
        if measure {
            encoder.resolve_query_set(&self.queries, 0..2, &self.resolve, 0);
            encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.readback, 0, 16);
        }
        // Like a game's text: a command buffer of its own that draws over the finished picture.
        let mut overlay = self.device.create_command_encoder(&Default::default());
        if fault == Fault::None {
            let ops = wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store };
            let mut pass = begin(&mut overlay, &screen, ops, None);
            let [x, y, w, h] = OVERLAY;
            pass.set_scissor_rect(x, y, w, h);
            pass.set_pipeline(&self.overlay_pipeline);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish(), overlay.finish()]);
        if measure {
            self.readback_busy = true;
            let mapped = self.readback_mapped.clone();
            self.readback.slice(..).map_async(wgpu::MapMode::Read, move |r| mapped.store(r.is_ok(), Ordering::Release));
        }
        if self.options.wait_gpu {
            self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).expect("waiting for the GPU failed");
        }
        output.present();
    }
}

fn begin<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    ops: wgpu::Operations<wgpu::Color>,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: None,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment { view, resolve_target: None, ops, depth_slice: None })],
        depth_stencil_attachment: None,
        occlusion_query_set: None,
        timestamp_writes,
        multiview_mask: None,
    })
}
