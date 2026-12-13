//! Other Place: decoded video pictures in NV12 dmabufs (`DmabufNv12`, from
//! VA-API on Linux), drawn straight from the decoder's memory via wgpu's
//! Vulkan HAL (`VK_EXT_external_memory_dma_buf` and
//! `VK_EXT_image_drm_format_modifier`).
//!
//! Each plane is imported once as a `wgpu::Texture` (wrapping a Vulkan image
//! created with its explicit DRM format modifier) and kept under the picture's
//! memory id for as long as the decoder keeps that memory. Around each frame
//! that samples a picture, Vulkan pipeline barriers take the images over from
//! the decoder's external queue family (`GENERAL` -> `SHADER_READ_ONLY_OPTIMAL`)
//! and hand them back (`SHADER_READ_ONLY_OPTIMAL` -> `GENERAL`). A picture
//! painted in a frame has its `owner` held until the GPU finishes that
//! submission, so the decoder can't overwrite memory still being sampled.

use std::any::Any;
use std::ffi::CStr;
use std::ops::Range;
use std::os::fd::BorrowedFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use ash::vk;
use gpui::{DmabufNv12, PaintSurface};

use crate::wgpu_renderer::SurfaceParams;

/// glibc's `makedev`: a device number from its major and minor parts.
fn make_dev(major: u32, minor: u32) -> u64 {
    let (major, minor) = (major as u64, minor as u64);
    ((major & 0xffff_f000) << 32)
        | ((major & 0x0000_0fff) << 8)
        | ((minor & 0xffff_ff00) << 12)
        | (minor & 0x0000_00ff)
}

#[derive(Clone, Copy, Debug)]
struct DmabufSupport {
    /// The device's DRM render node (`st_rdev` of `/dev/dri/renderD*`), when
    /// the driver exposes `VK_EXT_physical_device_drm`.
    render_node: Option<u64>,
    /// Queue family ownership transfers come from and return to.
    producer_queue_family: u32,
    /// The wgpu Vulkan graphics queue family index.
    queue_family: u32,
}

fn probe_dmabuf_support(device: &wgpu::Device) -> Option<DmabufSupport> {
    // SAFETY: read-only Vulkan HAL inspection while `device` is alive.
    let hal_dev = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }?;
    let enabled = hal_dev.enabled_device_extensions();
    if !enabled.contains(&ash::khr::external_memory_fd::NAME)
        || !enabled.contains(&ash::ext::external_memory_dma_buf::NAME)
        || !enabled.contains(&ash::ext::image_drm_format_modifier::NAME)
    {
        return None;
    }

    let instance = hal_dev.shared_instance();
    if instance.instance_api_version() < vk::API_VERSION_1_1 {
        return None;
    }

    let raw_instance = instance.raw_instance();
    let phd = hal_dev.raw_physical_device();
    let has_drm_props = unsafe { raw_instance.enumerate_device_extension_properties(phd) }
        .ok()
        .is_some_and(|exts| {
            exts.iter().any(|ext| {
                // SAFETY: `extension_name` is a NUL-terminated Vulkan string.
                let name = unsafe { CStr::from_ptr(ext.extension_name.as_ptr()) };
                name == ash::ext::physical_device_drm::NAME
            })
        });

    let mut render_node = None;
    if has_drm_props {
        let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
        let mut props2 = vk::PhysicalDeviceProperties2::default().push_next(&mut drm);
        // SAFETY: Vulkan 1.1 core query on a live physical device.
        unsafe {
            raw_instance.get_physical_device_properties2(phd, &mut props2);
        }
        if drm.has_render != 0 {
            render_node = Some(make_dev(drm.render_major as u32, drm.render_minor as u32));
        }
    }

    let producer_queue_family = if enabled.contains(&ash::ext::queue_family_foreign::NAME) {
        vk::QUEUE_FAMILY_FOREIGN_EXT
    } else {
        vk::QUEUE_FAMILY_EXTERNAL
    };

    Some(DmabufSupport {
        render_node,
        producer_queue_family,
        queue_family: hal_dev.queue_family_index(),
    })
}

/// (Y, Cb, Cr, 1), each read as 0..1 from 8-bit samples, to RGB for limited
/// range colours with luma weights `kr` and `kb` (matching `yuv::yuv_nv12_to_bgra`).
fn ycbcr_to_rgb(kr: f32, kb: f32) -> [[f32; 4]; 4] {
    let kg = 1.0 - kr - kb;
    // Y: 16..235, Cb and Cr: 16..240 around 128.
    let (y_scale, y_offset) = (255.0 / 219.0, -16.0 / 219.0);
    let (c_scale, c_offset) = (255.0 / 224.0, -128.0 / 224.0);
    let r_cr = 2.0 * (1.0 - kr);
    let g_cb = -2.0 * kb * (1.0 - kb) / kg;
    let g_cr = -2.0 * kr * (1.0 - kr) / kg;
    let b_cb = 2.0 * (1.0 - kb);
    [
        [y_scale, y_scale, y_scale, 0.0],
        [0.0, g_cb * c_scale, b_cb * c_scale, 0.0],
        [r_cr * c_scale, g_cr * c_scale, 0.0, 0.0],
        [
            y_offset + r_cr * c_offset,
            y_offset + (g_cb + g_cr) * c_offset,
            y_offset + b_cb * c_offset,
            1.0,
        ],
    ]
}

fn surface_params(surface: &PaintSurface) -> SurfaceParams {
    let picture = &surface.dmabuf;
    let (w, h) = (picture.size.0 as f32, picture.size.1 as f32);
    let (x0, y0, vw, vh) = picture.visible;
    let (x0, y0, vw, vh) = (x0 as f32, y0 as f32, vw as f32, vh as f32);
    let (kr, kb) = if picture.bt709 {
        (0.2126, 0.0722)
    } else {
        (0.299, 0.114)
    };
    SurfaceParams {
        bounds: surface.bounds.into(),
        content_mask: surface.content_mask.bounds.into(),
        texture_rect: [x0 / w, y0 / h, vw / w, vh / h],
        y_clamp: [
            (x0 + 0.5) / w,
            (y0 + 0.5) / h,
            (x0 + vw - 0.5) / w,
            (y0 + vh - 0.5) / h,
        ],
        // Half a chroma texel is a whole luma one.
        cb_cr_clamp: [
            (x0 + 1.0) / w,
            (y0 + 1.0) / h,
            (x0 + vw - 1.0) / w,
            (y0 + vh - 1.0) / h,
        ],
        cb_cr_offset: [0.5 / w, 0.0],
        pad: [0.0; 2],
        ycbcr_to_rgb: ycbcr_to_rgb(kr, kb),
    }
}

struct ImportedPlane {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    raw_image: vk::Image,
}

/// The imported textures and reusable uniform/bind-group state for one
/// decoder surface id.
struct Import {
    id: u64,
    /// The decoder's handle on the memory: once it's gone, so is the memory's
    /// meaning, and the textures go as soon as the GPU is done with them.
    owner: Weak<dyn Any + Send + Sync>,
    y: ImportedPlane,
    cb_cr: ImportedPlane,
    params_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// Set to `true` once the latest submission using this import completes.
    last_use: Option<Arc<AtomicBool>>,
}

#[derive(Clone, Copy)]
enum DrawRef {
    Import(usize),
    Extra(usize),
}

/// What the wgpu renderer keeps for drawing Linux `DmabufNv12` pictures.
pub(crate) struct VideoFrames {
    device: Arc<wgpu::Device>,
    support: Option<DmabufSupport>,
    imports: Vec<Import>,
    /// Indexes into `imports` of the unique pictures acquired for the current frame.
    this_frame: Vec<usize>,
    /// Per-`scene.surfaces` index draw target for the current frame.
    frame_draws: Vec<Option<DrawRef>>,
    /// Extra uniform/bind-group pairs if the same picture id is painted twice in one frame.
    extra_draws: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    /// The pictures of submitted frames, held until the GPU finishes each submission.
    in_flight: Vec<(Arc<AtomicBool>, Vec<Arc<dyn Any + Send + Sync>>)>,
    /// Memory ids that couldn't be imported (each is only tried once).
    refused: Vec<u64>,
    failed: bool,
}

/// Imports beyond this many are let go once unused, even while their decoder
/// still has the memory (a decoder has well under this many).
const MAX_IMPORTS: usize = 48;

impl VideoFrames {
    pub(crate) fn new(device: Arc<wgpu::Device>) -> Self {
        let support = probe_dmabuf_support(&device);
        Self {
            device,
            support,
            imports: Vec::new(),
            this_frame: Vec::new(),
            frame_draws: Vec::new(),
            extra_draws: Vec::new(),
            in_flight: Vec::new(),
            refused: Vec::new(),
            failed: false,
        }
    }

    /// The DRM render node this renderer draws with, when it can import dmabufs.
    pub(crate) fn gpu_frame_device(&self) -> Option<u64> {
        self.support?.render_node
    }

    /// Whether importing or drawing a picture has failed (it stays so).
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    /// Before the frame's render pass: ensures every picture in `surfaces` is
    /// imported, uploads its uniform params, and returns a raw Vulkan command
    /// buffer carrying the acquire barriers (separate from the wgpu render
    /// encoder, since wgpu 31 forbids mixing raw HAL and wgpu encoding on one
    /// `CommandEncoder`).
    pub(crate) fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        surface_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        surfaces: &[PaintSurface],
    ) -> Option<wgpu::CommandBuffer> {
        self.this_frame.clear();
        self.frame_draws.clear();
        self.extra_draws.clear();
        if surfaces.is_empty() {
            return None;
        }
        let Some(support) = self.support else {
            if !self.failed {
                log::warn!("can't draw decoded video from the GPU (dmabuf import isn't supported); asking for copies");
                self.failed = true;
            }
            return None;
        };

        let mut images_to_acquire: Vec<vk::Image> = Vec::with_capacity(surfaces.len() * 2);

        for surface in surfaces {
            let picture = &surface.dmabuf;
            let index = match self.imports.iter().position(|i| i.id == picture.id) {
                Some(index) => index,
                None if self.refused.contains(&picture.id) => {
                    self.frame_draws.push(None);
                    continue;
                }
                None => match import_picture(&self.device, surface_layout, sampler, picture) {
                    Ok(imported) => {
                        self.imports.push(imported);
                        self.imports.len() - 1
                    }
                    Err(e) => {
                        if !self.failed {
                            log::warn!(
                                "can't draw decoded video from the GPU ({e}); asking for copies"
                            );
                        }
                        self.failed = true;
                        self.refused.push(picture.id);
                        self.frame_draws.push(None);
                        continue;
                    }
                },
            };

            let params = surface_params(surface);
            if !self.this_frame.contains(&index) {
                let import = &self.imports[index];
                queue.write_buffer(&import.params_buffer, 0, bytemuck::bytes_of(&params));
                images_to_acquire.push(import.y.raw_image);
                images_to_acquire.push(import.cb_cr.raw_image);
                self.this_frame.push(index);
                self.frame_draws.push(Some(DrawRef::Import(index)));
            } else {
                let import = &self.imports[index];
                let (buffer, bind_group) = create_surface_bind_group(
                    &self.device,
                    surface_layout,
                    sampler,
                    &import.y.view,
                    &import.cb_cr.view,
                );
                queue.write_buffer(&buffer, 0, bytemuck::bytes_of(&params));
                let extra_idx = self.extra_draws.len();
                self.extra_draws.push((buffer, bind_group));
                self.frame_draws.push(Some(DrawRef::Extra(extra_idx)));
            }
        }

        if images_to_acquire.is_empty() {
            return None;
        }
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("video_acquire_encoder"),
            });
        record_barriers(
            &self.device,
            &mut encoder,
            &images_to_acquire,
            support.producer_queue_family,
            support.queue_family,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::AccessFlags::empty(),
            vk::PipelineStageFlags::FRAGMENT_SHADER,
            vk::AccessFlags::SHADER_READ,
        );
        Some(encoder.finish())
    }

    /// Draws a batch of surfaces inside the main render pass.
    pub(crate) fn draw<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        pipeline: &'a wgpu::RenderPipeline,
        range: Range<usize>,
    ) {
        pass.set_pipeline(pipeline);
        for index in range {
            let Some(Some(draw_ref)) = self.frame_draws.get(index) else {
                continue;
            };
            let bind_group = match *draw_ref {
                DrawRef::Import(i) => &self.imports[i].bind_group,
                DrawRef::Extra(i) => &self.extra_draws[i].1,
            };
            pass.set_bind_group(1, bind_group, &[]);
            pass.draw(0..4, 0..1);
        }
    }

    /// After the render pass: returns a raw Vulkan command buffer that hands
    /// the acquired textures back to the decoder.
    pub(crate) fn release(&self) -> Option<wgpu::CommandBuffer> {
        if self.this_frame.is_empty() {
            return None;
        }
        let support = self.support?;
        let mut images_to_release: Vec<vk::Image> = Vec::with_capacity(self.this_frame.len() * 2);
        for &index in &self.this_frame {
            let import = &self.imports[index];
            images_to_release.push(import.y.raw_image);
            images_to_release.push(import.cb_cr.raw_image);
        }
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("video_release_encoder"),
            });
        record_barriers(
            &self.device,
            &mut encoder,
            &images_to_release,
            support.queue_family,
            support.producer_queue_family,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::ImageLayout::GENERAL,
            vk::PipelineStageFlags::FRAGMENT_SHADER,
            vk::AccessFlags::SHADER_READ,
            vk::PipelineStageFlags::BOTTOM_OF_PIPE,
            vk::AccessFlags::empty(),
        );
        Some(encoder.finish())
    }

    /// After submitting the frame: holds its pictures until the GPU finishes
    /// the submission, then retires completed frames and dead imports.
    pub(crate) fn submitted(&mut self, queue: &wgpu::Queue, surfaces: &[PaintSurface]) {
        if !self.this_frame.is_empty() {
            let done = Arc::new(AtomicBool::new(false));
            for &index in &self.this_frame {
                self.imports[index].last_use = Some(done.clone());
            }
            let held = surfaces.iter().map(|s| s.dmabuf.owner.clone()).collect();
            self.in_flight.push((done.clone(), held));
            queue.on_submitted_work_done(move || {
                done.store(true, Ordering::Release);
            });
        }
        self.retire();
    }

    /// Lets go of pictures the GPU has finished with, and of imports whose
    /// memory the decoder no longer holds.
    pub(crate) fn retire(&mut self) {
        if !self.in_flight.is_empty() || !self.imports.is_empty() {
            let _ = self.device.poll(wgpu::PollType::Poll);
        }
        self.in_flight
            .retain(|(done, _)| !done.load(Ordering::Acquire));

        let is_done = |i: &Import| {
            i.last_use
                .as_ref()
                .is_none_or(|done| done.load(Ordering::Acquire))
        };
        let mut kept = self.imports.len();
        let mut index = 0;
        while index < self.imports.len() {
            let import = &self.imports[index];
            let unused = import.owner.strong_count() == 0 || kept > MAX_IMPORTS;
            if unused && is_done(import) {
                self.imports.remove(index);
                kept -= 1;
            } else {
                index += 1;
            }
        }
        // Ids are never reused, so only ones still being painted matter.
        if self.refused.len() > MAX_IMPORTS {
            self.refused.drain(..self.refused.len() - MAX_IMPORTS);
        }
    }
}

impl Drop for VideoFrames {
    fn drop(&mut self) {
        if !self.in_flight.is_empty() {
            // Ensure the GPU has finished sampling any dmabufs before releasing
            // the decoder's `owner` handles.
            let _ = self.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(2)),
            });
            self.in_flight.clear();
        }
    }
}

fn create_surface_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    y_view: &wgpu::TextureView,
    cb_cr_view: &wgpu::TextureView,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("video_surface_params"),
        size: std::mem::size_of::<SurfaceParams>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("video_surface_bind_group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(y_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(cb_cr_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    (params_buffer, bind_group)
}

fn import_picture(
    device: &wgpu::Device,
    surface_layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    picture: &DmabufNv12,
) -> Result<Import, String> {
    let (w, h) = picture.size;
    if w == 0 || h == 0 || w % 2 != 0 || h % 2 != 0 {
        return Err(format!("a {w}x{h} picture"));
    }
    let y = import_plane(
        device,
        "video Y",
        wgpu::TextureFormat::R8Unorm,
        vk::Format::R8_UNORM,
        w,
        h,
        picture.planes[0],
    )?;
    let cb_cr = import_plane(
        device,
        "video CbCr",
        wgpu::TextureFormat::Rg8Unorm,
        vk::Format::R8G8_UNORM,
        w / 2,
        h / 2,
        picture.planes[1],
    )?;
    let (params_buffer, bind_group) = create_surface_bind_group(
        device,
        surface_layout,
        sampler,
        &y.view,
        &cb_cr.view,
    );
    Ok(Import {
        id: picture.id,
        owner: Arc::downgrade(&picture.owner),
        y,
        cb_cr,
        params_buffer,
        bind_group,
        last_use: None,
    })
}

fn import_plane(
    device: &wgpu::Device,
    name: &'static str,
    format: wgpu::TextureFormat,
    vk_format: vk::Format,
    width: u32,
    height: u32,
    plane: gpui::DmabufNv12Plane,
) -> Result<ImportedPlane, String> {
    // SAFETY: `device` is a live wgpu device; we check Vulkan support and
    // duplicate the caller's fd before handing it to `texture_from_dmabuf_fd`.
    let (hal_tex, raw_image) = unsafe {
        let hal_dev = device
            .as_hal::<wgpu::hal::api::Vulkan>()
            .ok_or("not a Vulkan device")?;
        let raw_instance = hal_dev.shared_instance().raw_instance();
        let phd = hal_dev.raw_physical_device();

        // The modifier must be one the driver samples from as a single plane.
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
        let mut format_props = vk::FormatProperties2::default().push_next(&mut list);
        raw_instance.get_physical_device_format_properties2(phd, vk_format, &mut format_props);
        let mut modifiers = vec![
            vk::DrmFormatModifierPropertiesEXT::default();
            list.drm_format_modifier_count as usize
        ];
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default()
            .drm_format_modifier_properties(&mut modifiers);
        let mut format_props = vk::FormatProperties2::default().push_next(&mut list);
        raw_instance.get_physical_device_format_properties2(phd, vk_format, &mut format_props);

        let needed = vk::FormatFeatureFlags::SAMPLED_IMAGE
            | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR;
        match modifiers
            .iter()
            .find(|m| m.drm_format_modifier == plane.modifier)
        {
            Some(m)
                if m.drm_format_modifier_plane_count == 1
                    && m.drm_format_modifier_tiling_features.contains(needed) => {}
            Some(m) => {
                return Err(format!(
                    "modifier {:#x} of {format:?} has {} planes, features {:?}",
                    plane.modifier,
                    m.drm_format_modifier_plane_count,
                    m.drm_format_modifier_tiling_features
                ));
            }
            None => {
                return Err(format!(
                    "modifier {:#x} isn't supported for {format:?}",
                    plane.modifier
                ));
            }
        }

        // And importable from a dmabuf at this size.
        let mut modifier_info = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
            .drm_format_modifier(plane.modifier)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let mut external_info = vk::PhysicalDeviceExternalImageFormatInfo::default()
            .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let image_info = vk::PhysicalDeviceImageFormatInfo2::default()
            .format(vk_format)
            .ty(vk::ImageType::TYPE_2D)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .usage(vk::ImageUsageFlags::SAMPLED)
            .push_next(&mut modifier_info)
            .push_next(&mut external_info);
        let mut external_props = vk::ExternalImageFormatProperties::default();
        let mut image_props = vk::ImageFormatProperties2::default().push_next(&mut external_props);
        raw_instance
            .get_physical_device_image_format_properties2(phd, &image_info, &mut image_props)
            .map_err(|e| format!("image format: {e}"))?;

        let max = image_props.image_format_properties.max_extent;
        let features = external_props
            .external_memory_properties
            .external_memory_features;
        if !features.contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE) {
            return Err(format!("{format:?} can't be imported from a dmabuf"));
        }
        if width > max.width || height > max.height {
            return Err(format!("{width}x{height} is too large"));
        }

        // Duplicate the fd: `texture_from_dmabuf_fd` takes ownership of its fd.
        let fd = BorrowedFd::borrow_raw(plane.fd)
            .try_clone_to_owned()
            .map_err(|e| format!("dup: {e}"))?;

        let hal_desc = wgpu::hal::TextureDescriptor {
            label: Some(name),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::wgt::TextureUses::RESOURCE,
            memory_flags: wgpu::hal::MemoryFlags::empty(),
            view_formats: Vec::new(),
            texture_binding_view_dimension: None,
        };

        let hal_tex = hal_dev
            .texture_from_dmabuf_fd(
                fd,
                &hal_desc,
                plane.modifier,
                plane.pitch as u64,
                plane.offset as u64,
            )
            .map_err(|e| format!("texture_from_dmabuf_fd: {e}"))?;
        let raw_image = hal_tex.raw_handle();
        (hal_tex, raw_image)
    };

    let wgpu_desc = wgpu::TextureDescriptor {
        label: Some(name),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    };

    // SAFETY: `hal_tex` was created on `device` with matching descriptor.
    // We declare `initial_state = RESOURCE` and `cleared = true` because our
    // acquire/release barriers own transitions between `GENERAL` (decoder) and
    // `SHADER_READ_ONLY_OPTIMAL` (wgpu's layout for `TextureUses::RESOURCE`).
    let texture = unsafe {
        device.create_texture_from_hal::<wgpu::hal::api::Vulkan>(
            hal_tex,
            &wgpu_desc,
            wgpu::wgt::TextureUses::RESOURCE,
            true,
        )
    };
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Ok(ImportedPlane {
        _texture: texture,
        view,
        raw_image,
    })
}

#[allow(clippy::too_many_arguments)]
fn record_barriers(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    images: &[vk::Image],
    src_queue_family: u32,
    dst_queue_family: u32,
    old_layout: vk::ImageLayout,
    new_layout: vk::ImageLayout,
    src_stage: vk::PipelineStageFlags,
    src_access: vk::AccessFlags,
    dst_stage: vk::PipelineStageFlags,
    dst_access: vk::AccessFlags,
) {
    let barriers: Vec<vk::ImageMemoryBarrier<'_>> = images
        .iter()
        .map(|&image| vk::ImageMemoryBarrier {
            src_access_mask: src_access,
            dst_access_mask: dst_access,
            old_layout,
            new_layout,
            src_queue_family_index: src_queue_family,
            dst_queue_family_index: dst_queue_family,
            image,
            subresource_range: vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            },
            ..Default::default()
        })
        .collect();

    // SAFETY: recording pipeline barriers outside any render pass on live
    // imported images using the wgpu command encoder's active Vulkan command buffer.
    unsafe {
        let Some(hal_dev) = device.as_hal::<wgpu::hal::api::Vulkan>() else {
            return;
        };
        encoder.as_hal_mut::<wgpu::hal::api::Vulkan, _, _>(|hal_enc| {
            let Some(hal_enc) = hal_enc else {
                return;
            };
            let cmd = hal_enc.raw_handle();
            hal_dev.raw_device().cmd_pipeline_barrier(
                cmd,
                src_stage,
                dst_stage,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &barriers,
            );
        });
    }
}
