//! Plain Vulkan 1.3 through `ash`, with the textbook frame loop:
//! acquire (semaphore) -> submit (wait for it, signal another) -> present (wait for that one).

use std::ffi::CStr;

use ash::{khr, vk};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::{Fault, OVERLAY, Renderer};
use crate::load::LoadController;
use crate::options::{Options, Present};

const LOAD_FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;
const FRAMES_IN_FLIGHT: usize = 2;
const COLOR: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

struct Frame {
    commands: vk::CommandBuffer,
    acquired: vk::Semaphore,
    done: vk::Fence,
    queries: vk::QueryPool,
    has_queries: bool,
}

struct Swapchain {
    raw: vk::SwapchainKHR,
    images: Vec<(vk::Image, vk::ImageView)>,
    /// One per image: it may only be reused after that image has been acquired again.
    rendered: Vec<vk::Semaphore>,
    offscreen: (vk::Image, vk::DeviceMemory, vk::ImageView),
    extent: vk::Extent2D,
}

pub struct RawVulkanRenderer {
    _entry: ash::Entry,
    instance: ash::Instance,
    surface_fns: khr::surface::Instance,
    surface: vk::SurfaceKHR,
    gpu: vk::PhysicalDevice,
    device: ash::Device,
    swapchain_fns: khr::swapchain::Device,
    queue: vk::Queue,
    format: vk::SurfaceFormatKHR,
    present_mode: vk::PresentModeKHR,
    load_pipeline: vk::Pipeline,
    present_pipeline: vk::Pipeline,
    overlay_pipeline: vk::Pipeline,
    layout: vk::PipelineLayout,
    descriptor_set: vk::DescriptorSet,
    frames: Vec<Frame>,
    frame_index: usize,
    swapchain: Option<Swapchain>,
    wanted: vk::Extent2D,
    timestamp_period: f32,
    options: Options,
    info: String,
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl RawVulkanRenderer {
    pub fn new(window: &Window, options: &Options) -> Result<Self, String> {
        unsafe { Self::create(window, options) }
    }

    unsafe fn create(window: &Window, options: &Options) -> Result<Self, String> {
        unsafe {
            let entry = ash::Entry::load().map_err(text)?;
            let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
            let extensions = [khr::surface::NAME.as_ptr(), khr::win32_surface::NAME.as_ptr()];
            let instance = entry
                .create_instance(&vk::InstanceCreateInfo::default().application_info(&app).enabled_extension_names(&extensions), None)
                .map_err(text)?;

            let RawWindowHandle::Win32(handle) = window.window_handle().map_err(text)?.as_raw() else {
                return Err("not a Win32 window".into());
            };
            let surface = khr::win32_surface::Instance::new(&entry, &instance)
                .create_win32_surface(
                    &vk::Win32SurfaceCreateInfoKHR::default().hwnd(handle.hwnd.get()).hinstance(handle.hinstance.map_or(0, |h| h.get())),
                    None,
                )
                .map_err(text)?;
            let surface_fns = khr::surface::Instance::new(&entry, &instance);

            let mut gpus = Vec::new();
            for gpu in instance.enumerate_physical_devices().map_err(text)? {
                let p = instance.get_physical_device_properties(gpu);
                let name = p.device_name_as_c_str().unwrap_or(c"?").to_string_lossy().into_owned();
                let family = instance.get_physical_device_queue_family_properties(gpu).iter().enumerate().position(|(i, f)| {
                    f.queue_flags.contains(vk::QueueFlags::GRAPHICS)
                        && surface_fns.get_physical_device_surface_support(gpu, i as u32, surface).unwrap_or(false)
                });
                let usable = p.api_version >= vk::API_VERSION_1_3 && name.to_lowercase().contains(&options.adapter);
                if let Some(family) = family.filter(|_| usable) {
                    let rank = match p.device_type {
                        vk::PhysicalDeviceType::DISCRETE_GPU => 0,
                        vk::PhysicalDeviceType::INTEGRATED_GPU => 1,
                        _ => 2,
                    };
                    gpus.push((rank, gpu, family as u32, name, p.limits.timestamp_period));
                }
            }
            gpus.sort_by_key(|g| g.0);
            let (_, gpu, family, name, timestamp_period) = gpus.into_iter().next().ok_or("no matching Vulkan 1.3 GPU")?;
            let mut driver = vk::PhysicalDeviceDriverProperties::default();
            instance.get_physical_device_properties2(gpu, &mut vk::PhysicalDeviceProperties2::default().push_next(&mut driver));
            let info = format!(
                "{name} / {} {}",
                driver.driver_name_as_c_str().unwrap_or(c"?").to_string_lossy(),
                driver.driver_info_as_c_str().unwrap_or(c"?").to_string_lossy()
            );

            let queue_info = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&[1.0])];
            let device_extensions = [khr::swapchain::NAME.as_ptr()];
            let mut features = vk::PhysicalDeviceVulkan13Features::default().dynamic_rendering(true).synchronization2(true);
            let device = instance
                .create_device(
                    gpu,
                    &vk::DeviceCreateInfo::default()
                        .queue_create_infos(&queue_info)
                        .enabled_extension_names(&device_extensions)
                        .push_next(&mut features),
                    None,
                )
                .map_err(text)?;
            let queue = device.get_device_queue(family, 0);
            let swapchain_fns = khr::swapchain::Device::new(&instance, &device);

            let present_mode = match options.present {
                Present::Fifo => vk::PresentModeKHR::FIFO,
                Present::Mailbox => vk::PresentModeKHR::MAILBOX,
                Present::Immediate => vk::PresentModeKHR::IMMEDIATE,
            };
            let modes = surface_fns.get_physical_device_surface_present_modes(gpu, surface).map_err(text)?;
            if !modes.contains(&present_mode) {
                return Err(format!("{present_mode:?} is not supported (available: {modes:?})"));
            }
            let formats = surface_fns.get_physical_device_surface_formats(gpu, surface).map_err(text)?;
            let is_srgb = |f: &&vk::SurfaceFormatKHR| matches!(f.format, vk::Format::B8G8R8A8_SRGB | vk::Format::R8G8B8A8_SRGB);
            let format = *formats.iter().find(is_srgb).unwrap_or(&formats[0]);

            let bindings = [vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT)];
            let set_layouts =
                [device.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings), None).map_err(text)?];
            let sizes = [vk::DescriptorPoolSize { ty: vk::DescriptorType::SAMPLED_IMAGE, descriptor_count: 1 }];
            let pool =
                device.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&sizes), None).map_err(text)?;
            let descriptor_set = device
                .allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(pool).set_layouts(&set_layouts))
                .map_err(text)?[0];
            let layout = device.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts), None).map_err(text)?;

            let spirv = compile_shader()?;
            let module = device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&spirv), None).map_err(text)?;
            let load_pipeline = create_pipeline(&device, module, layout, c"fs_load", LOAD_FORMAT)?;
            let present_pipeline = create_pipeline(&device, module, layout, c"fs_present", format.format)?;
            let overlay_pipeline = create_pipeline(&device, module, layout, c"fs_overlay", format.format)?;

            let command_pool = device
                .create_command_pool(
                    &vk::CommandPoolCreateInfo::default()
                        .queue_family_index(family)
                        .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                    None,
                )
                .map_err(text)?;
            let commands = device
                .allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default().command_pool(command_pool).command_buffer_count(FRAMES_IN_FLIGHT as u32),
                )
                .map_err(text)?;
            let mut frames = Vec::new();
            for commands in commands {
                frames.push(Frame {
                    commands,
                    acquired: device.create_semaphore(&Default::default(), None).map_err(text)?,
                    done: device.create_fence(&vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED), None).map_err(text)?,
                    queries: device
                        .create_query_pool(&vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2), None)
                        .map_err(text)?,
                    has_queries: false,
                });
            }

            let size = window.inner_size();
            let mut this = Self {
                _entry: entry,
                instance,
                surface_fns,
                surface,
                gpu,
                device,
                swapchain_fns,
                queue,
                format,
                present_mode,
                load_pipeline,
                present_pipeline,
                overlay_pipeline,
                layout,
                descriptor_set,
                frames,
                frame_index: 0,
                swapchain: None,
                wanted: vk::Extent2D { width: size.width, height: size.height },
                timestamp_period,
                options: options.clone(),
                info,
            };
            this.recreate_swapchain()?;
            Ok(this)
        }
    }

    unsafe fn recreate_swapchain(&mut self) -> Result<(), String> {
        unsafe {
            self.device.device_wait_idle().map_err(text)?;
            let caps = self.surface_fns.get_physical_device_surface_capabilities(self.gpu, self.surface).map_err(text)?;
            let extent = if caps.current_extent.width != u32::MAX { caps.current_extent } else { self.wanted };
            let old = self.swapchain.take();
            let max = if caps.max_image_count == 0 { u32::MAX } else { caps.max_image_count };
            let raw = self
                .swapchain_fns
                .create_swapchain(
                    &vk::SwapchainCreateInfoKHR::default()
                        .surface(self.surface)
                        .min_image_count(3.clamp(caps.min_image_count, max))
                        .image_format(self.format.format)
                        .image_color_space(self.format.color_space)
                        .image_extent(extent)
                        .image_array_layers(1)
                        .image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT)
                        .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
                        .pre_transform(caps.current_transform)
                        .composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
                        .present_mode(self.present_mode)
                        .clipped(true)
                        .old_swapchain(old.as_ref().map_or(vk::SwapchainKHR::null(), |s| s.raw)),
                    None,
                )
                .map_err(text)?;
            if let Some(old) = old {
                self.destroy_swapchain(old);
            }
            let mut images = Vec::new();
            let mut rendered = Vec::new();
            for image in self.swapchain_fns.get_swapchain_images(raw).map_err(text)? {
                images.push((image, self.create_view(image, self.format.format)?));
                rendered.push(self.device.create_semaphore(&Default::default(), None).map_err(text)?);
            }

            let image = self
                .device
                .create_image(
                    &vk::ImageCreateInfo::default()
                        .image_type(vk::ImageType::TYPE_2D)
                        .format(LOAD_FORMAT)
                        .extent(extent.into())
                        .mip_levels(1)
                        .array_layers(1)
                        .samples(vk::SampleCountFlags::TYPE_1)
                        .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::SAMPLED),
                    None,
                )
                .map_err(text)?;
            let needs = self.device.get_image_memory_requirements(image);
            let types = self.instance.get_physical_device_memory_properties(self.gpu);
            let memory_type = (0..types.memory_type_count)
                .find(|&i| {
                    needs.memory_type_bits & (1 << i) != 0
                        && types.memory_types[i as usize].property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                })
                .ok_or("no device local memory")?;
            let memory = self
                .device
                .allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(needs.size).memory_type_index(memory_type), None)
                .map_err(text)?;
            self.device.bind_image_memory(image, memory, 0).map_err(text)?;
            let view = self.create_view(image, LOAD_FORMAT)?;
            let image_info = [vk::DescriptorImageInfo::default().image_view(view).image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            self.device.update_descriptor_sets(
                &[vk::WriteDescriptorSet::default()
                    .dst_set(self.descriptor_set)
                    .dst_binding(0)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .image_info(&image_info)],
                &[],
            );
            self.swapchain = Some(Swapchain { raw, images, rendered, offscreen: (image, memory, view), extent });
            Ok(())
        }
    }

    unsafe fn create_view(&self, image: vk::Image, format: vk::Format) -> Result<vk::ImageView, String> {
        let info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(format)
            .subresource_range(COLOR);
        unsafe { self.device.create_image_view(&info, None).map_err(text) }
    }

    unsafe fn destroy_swapchain(&self, old: Swapchain) {
        unsafe {
            for (_, view) in old.images {
                self.device.destroy_image_view(view, None);
            }
            // The presentation engine may still wait on these. Destroying the swapchain first releases them.
            self.swapchain_fns.destroy_swapchain(old.raw, None);
            for semaphore in old.rendered {
                self.device.destroy_semaphore(semaphore, None);
            }
            self.device.destroy_image_view(old.offscreen.2, None);
            self.device.destroy_image(old.offscreen.0, None);
            self.device.free_memory(old.offscreen.1, None);
        }
    }

    /// Full barrier: everything before finishes before anything after starts.
    unsafe fn transition(&self, commands: vk::CommandBuffer, image: vk::Image, from: vk::ImageLayout, to: vk::ImageLayout) {
        let all = vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE;
        let barrier = [vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .src_access_mask(all)
            .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .dst_access_mask(all)
            .old_layout(from)
            .new_layout(to)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image)
            .subresource_range(COLOR)];
        unsafe { self.device.cmd_pipeline_barrier2(commands, &vk::DependencyInfo::default().image_memory_barriers(&barrier)) }
    }

    /// Draws a full-screen triangle with `draw`, or only clears when it is `None`.
    unsafe fn pass(
        &self,
        commands: vk::CommandBuffer,
        view: vk::ImageView,
        extent: vk::Extent2D,
        load_op: vk::AttachmentLoadOp,
        draw: Option<(vk::Pipeline, u32)>,
        scissor: Option<vk::Rect2D>,
    ) {
        let attachments = [vk::RenderingAttachmentInfo::default()
            .image_view(view)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(load_op)
            .store_op(vk::AttachmentStoreOp::STORE)
            .clear_value(vk::ClearValue { color: vk::ClearColorValue { float32: [0.0, 0.0, 0.0, 1.0] } })];
        let area: vk::Rect2D = extent.into();
        let info = vk::RenderingInfo::default().render_area(area).layer_count(1).color_attachments(&attachments);
        unsafe {
            self.device.cmd_begin_rendering(commands, &info);
            if let Some((pipeline, iterations)) = draw {
                let (width, height) = (extent.width as f32, extent.height as f32);
                let viewport = vk::Viewport { x: 0.0, y: 0.0, width, height, min_depth: 0.0, max_depth: 1.0 };
                self.device.cmd_set_viewport(commands, 0, &[viewport]);
                self.device.cmd_set_scissor(commands, 0, &[scissor.unwrap_or(area)]);
                self.device.cmd_bind_pipeline(commands, vk::PipelineBindPoint::GRAPHICS, pipeline);
                self.device.cmd_draw(commands, 3, 1, 0, iterations);
            }
            self.device.cmd_end_rendering(commands);
        }
    }

    unsafe fn draw_frame(&mut self, load: &mut LoadController, fault: Fault) -> Result<(), vk::Result> {
        unsafe {
            let d = &self.device;
            let frame = &mut self.frames[self.frame_index];
            d.wait_for_fences(&[frame.done], true, u64::MAX)?;
            if frame.has_queries {
                let mut ticks = [0u64; 2];
                d.get_query_pool_results(frame.queries, 0, &mut ticks, vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT)?;
                load.record(ticks[1].saturating_sub(ticks[0]) as f32 * self.timestamp_period / 1e6);
                frame.has_queries = false;
            }
            let (c, acquired, done, queries) = (frame.commands, frame.acquired, frame.done, frame.queries);
            let swapchain = self.swapchain.as_ref().expect("the swapchain is created in new()");
            let (index, _) = self.swapchain_fns.acquire_next_image(swapchain.raw, u64::MAX, acquired, vk::Fence::null())?;
            d.reset_fences(&[done])?;
            frame.has_queries = true;
            let (image, view) = swapchain.images[index as usize];
            let rendered = swapchain.rendered[index as usize];
            let (offscreen, _, offscreen_view) = swapchain.offscreen;

            use vk::{AttachmentLoadOp as Op, ImageLayout as Layout};
            d.begin_command_buffer(c, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
            d.cmd_reset_query_pool(c, queries, 0, 2);
            d.cmd_write_timestamp2(c, vk::PipelineStageFlags2::ALL_COMMANDS, queries, 0);
            if self.options.early_clear {
                self.transition(c, image, Layout::UNDEFINED, Layout::COLOR_ATTACHMENT_OPTIMAL);
                self.pass(c, view, swapchain.extent, Op::CLEAR, None, None);
            }
            self.transition(c, offscreen, Layout::UNDEFINED, Layout::COLOR_ATTACHMENT_OPTIMAL);
            self.pass(c, offscreen_view, swapchain.extent, Op::CLEAR, Some((self.load_pipeline, load.iterations())), None);
            self.transition(c, offscreen, Layout::COLOR_ATTACHMENT_OPTIMAL, Layout::SHADER_READ_ONLY_OPTIMAL);
            if !self.options.early_clear {
                self.transition(c, image, Layout::UNDEFINED, Layout::COLOR_ATTACHMENT_OPTIMAL);
            }
            d.cmd_bind_descriptor_sets(c, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &[self.descriptor_set], &[]);
            let op = if self.options.early_clear { Op::LOAD } else { Op::CLEAR };
            self.pass(c, view, swapchain.extent, op, (fault != Fault::Black).then_some((self.present_pipeline, 0)), None);
            if fault == Fault::None {
                let [x, y, width, height] = OVERLAY;
                let area = vk::Rect2D { offset: vk::Offset2D { x: x as i32, y: y as i32 }, extent: vk::Extent2D { width, height } };
                self.transition(c, image, Layout::COLOR_ATTACHMENT_OPTIMAL, Layout::COLOR_ATTACHMENT_OPTIMAL);
                self.pass(c, view, swapchain.extent, Op::LOAD, Some((self.overlay_pipeline, 0)), Some(area));
            }
            self.transition(c, image, Layout::COLOR_ATTACHMENT_OPTIMAL, Layout::PRESENT_SRC_KHR);
            d.cmd_write_timestamp2(c, vk::PipelineStageFlags2::ALL_COMMANDS, queries, 1);
            d.end_command_buffer(c)?;

            let all = vk::PipelineStageFlags2::ALL_COMMANDS;
            let wait = [vk::SemaphoreSubmitInfo::default().semaphore(acquired).stage_mask(all)];
            let signal = [vk::SemaphoreSubmitInfo::default().semaphore(rendered).stage_mask(all)];
            let commands = [vk::CommandBufferSubmitInfo::default().command_buffer(c)];
            let submit = vk::SubmitInfo2::default().wait_semaphore_infos(&wait).command_buffer_infos(&commands).signal_semaphore_infos(&signal);
            d.queue_submit2(self.queue, &[submit], done)?;
            if self.options.wait_gpu {
                d.wait_for_fences(&[done], true, u64::MAX)?;
            }
            self.frame_index = (self.frame_index + 1) % FRAMES_IN_FLIGHT;
            let (swapchains, indices, waits) = ([swapchain.raw], [index], [rendered]);
            let present = vk::PresentInfoKHR::default().swapchains(&swapchains).image_indices(&indices).wait_semaphores(&waits);
            self.swapchain_fns.queue_present(self.queue, &present)?;
            Ok(())
        }
    }
}

impl Renderer for RawVulkanRenderer {
    fn info(&self) -> &str {
        &self.info
    }

    fn resize(&mut self, width: u32, height: u32) {
        let extent = vk::Extent2D { width, height };
        self.wanted = extent;
        if self.swapchain.as_ref().is_none_or(|s| s.extent != extent) {
            unsafe { self.recreate_swapchain() }.expect("recreating the swapchain failed");
        }
    }

    fn render(&mut self, load: &mut LoadController, fault: Fault) {
        match unsafe { self.draw_frame(load, fault) } {
            Ok(()) => {}
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => unsafe { self.recreate_swapchain() }.expect("recreating the swapchain failed"),
            Err(e) => panic!("drawing failed: {e}"),
        }
    }
}

impl Drop for RawVulkanRenderer {
    fn drop(&mut self) {
        // The process ends right after this, so only wait for the GPU. The driver frees the rest.
        let _ = unsafe { self.device.device_wait_idle() };
    }
}

fn compile_shader() -> Result<Vec<u32>, String> {
    let module = naga::front::wgsl::parse_str(include_str!("scene.wgsl")).map_err(text)?;
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
        .validate(&module)
        .map_err(text)?;
    naga::back::spv::write_vec(&module, &info, &naga::back::spv::Options::default(), None).map_err(text)
}

unsafe fn create_pipeline(
    device: &ash::Device,
    module: vk::ShaderModule,
    layout: vk::PipelineLayout,
    entry: &CStr,
    format: vk::Format,
) -> Result<vk::Pipeline, String> {
    let stage = |stage, name| vk::PipelineShaderStageCreateInfo::default().stage(stage).module(module).name(name);
    let stages = [stage(vk::ShaderStageFlags::VERTEX, c"vs_main"), stage(vk::ShaderStageFlags::FRAGMENT, entry)];
    let vertex_input = vk::PipelineVertexInputStateCreateInfo::default();
    let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST);
    let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
    let raster = vk::PipelineRasterizationStateCreateInfo::default().line_width(1.0);
    let multisample = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
    let blend_attachments = [vk::PipelineColorBlendAttachmentState::default().color_write_mask(vk::ColorComponentFlags::RGBA)];
    let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend_attachments);
    let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
    let formats = [format];
    let mut rendering = vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
    let info = vk::GraphicsPipelineCreateInfo::default()
        .stages(&stages)
        .vertex_input_state(&vertex_input)
        .input_assembly_state(&assembly)
        .viewport_state(&viewport)
        .rasterization_state(&raster)
        .multisample_state(&multisample)
        .color_blend_state(&blend)
        .dynamic_state(&dynamic)
        .layout(layout)
        .push_next(&mut rendering);
    unsafe { device.create_graphics_pipelines(vk::PipelineCache::null(), &[info], None) }.map(|p| p[0]).map_err(|(_, e)| text(e))
}
