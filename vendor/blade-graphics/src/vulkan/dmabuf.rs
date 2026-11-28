//! Other Place: textures made from Linux dmabufs, such as the pictures a
//! video decoder (VA-API) wrote, so they can be drawn without a copy.
//!
//! Blade's own dmabuf import (`ExternalMemorySource::Dma`) makes an image
//! with `ImageTiling::OPTIMAL`, which only works when the producer happens to
//! lay the memory out the way this driver would. Decoders usually write tiled
//! memory, so here the layout is spelled out with the dmabuf's DRM format
//! modifier, offset and pitch (`VK_EXT_image_drm_format_modifier`). One
//! texture per plane, each a single-plane format (a decoder's NV12 picture is
//! an R8 texture for Y and an RG8 one for CbCr).

use ash::vk;
use std::os::fd::{BorrowedFd, IntoRawFd as _};

/// One plane of a dmabuf: the memory it's in, and where in it.
#[derive(Clone, Copy, Debug)]
pub struct DmabufPlane<'a> {
    /// Duplicated for the import; the caller keeps its own.
    pub fd: BorrowedFd<'a>,
    pub offset: u64,
    pub pitch: u64,
    /// The DRM format modifier (tiling) the producer wrote the memory with.
    pub modifier: u64,
}

/// A texture on imported dmabuf memory, sampled by shaders. Made with
/// `Context::import_dmabuf`, freed with `Context::destroy_dmabuf_texture`.
#[derive(Clone, Copy, Debug)]
pub struct DmabufTexture {
    texture: super::Texture,
    view: super::TextureView,
    memory: vk::DeviceMemory,
    /// Where ownership comes from and goes back to around each use.
    producer_queue_family: u32,
    queue_family: u32,
}

impl DmabufTexture {
    pub fn view(&self) -> super::TextureView {
        self.view
    }
}

fn error(what: &str, result: vk::Result) -> String {
    format!("{what}: {result}")
}

impl super::Context {
    /// The DRM render node of this device (`st_rdev` of `/dev/dri/renderD*`),
    /// if it can import dmabufs and the driver says which node it is.
    pub fn dmabuf_render_node(&self) -> Option<u64> {
        self.dmabuf.and_then(|d| d.render_node)
    }

    /// Makes a sampled 2D texture of `format` and `size` from one dmabuf
    /// plane, after checking that the driver can use its modifier for it.
    pub fn import_dmabuf(
        &self,
        name: &str,
        format: crate::TextureFormat,
        size: crate::Extent,
        plane: DmabufPlane,
    ) -> Result<DmabufTexture, String> {
        let support = self.dmabuf.ok_or("dmabuf import isn't supported")?;
        let external_memory = self
            .device
            .external_memory
            .as_ref()
            .ok_or("external memory isn't supported")?;
        let vk_format = super::map_texture_format(format);
        let props2 = &self.instance.get_physical_device_properties2;
        let usage = vk::ImageUsageFlags::SAMPLED;

        // SAFETY: Vulkan queries and object creation with structures made
        // here; whatever was made is destroyed again on every failure.
        unsafe {
            // The modifier must be one the driver samples from as a single plane.
            let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
            let mut format_props = vk::FormatProperties2::default().push_next(&mut list);
            props2.get_physical_device_format_properties2(
                self.physical_device,
                vk_format,
                &mut format_props,
            );
            let mut modifiers =
                vec![vk::DrmFormatModifierPropertiesEXT::default(); list.drm_format_modifier_count as usize];
            let mut list = vk::DrmFormatModifierPropertiesListEXT::default()
                .drm_format_modifier_properties(&mut modifiers);
            let mut format_props = vk::FormatProperties2::default().push_next(&mut list);
            props2.get_physical_device_format_properties2(
                self.physical_device,
                vk_format,
                &mut format_props,
            );
            let needed = vk::FormatFeatureFlags::SAMPLED_IMAGE
                | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR;
            let known = modifiers.iter().find(|m| m.drm_format_modifier == plane.modifier);
            match known {
                Some(m)
                    if m.drm_format_modifier_plane_count == 1
                        && m.drm_format_modifier_tiling_features.contains(needed) => {}
                Some(m) => {
                    return Err(format!(
                        "modifier {:#x} of {format:?} has {} planes, features {:?}",
                        plane.modifier,
                        m.drm_format_modifier_plane_count,
                        m.drm_format_modifier_tiling_features
                    ))
                }
                None => {
                    return Err(format!(
                        "modifier {:#x} isn't supported for {format:?}",
                        plane.modifier
                    ))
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
                .usage(usage)
                .push_next(&mut modifier_info)
                .push_next(&mut external_info);
            let mut external_props = vk::ExternalImageFormatProperties::default();
            let mut image_props =
                vk::ImageFormatProperties2::default().push_next(&mut external_props);
            props2
                .get_physical_device_image_format_properties2(
                    self.physical_device,
                    &image_info,
                    &mut image_props,
                )
                .map_err(|e| error("image format", e))?;
            let max = image_props.image_format_properties.max_extent;
            let features = external_props.external_memory_properties.external_memory_features;
            if !features.contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE) {
                return Err(format!("{format:?} can't be imported from a dmabuf"));
            }
            if size.width > max.width || size.height > max.height {
                return Err(format!("{}x{} is too large", size.width, size.height));
            }
            let dedicated_only = features.contains(vk::ExternalMemoryFeatureFlags::DEDICATED_ONLY);

            let layouts = [vk::SubresourceLayout {
                offset: plane.offset,
                size: 0,
                row_pitch: plane.pitch,
                array_pitch: 0,
                depth_pitch: 0,
            }];
            let mut explicit = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
                .drm_format_modifier(plane.modifier)
                .plane_layouts(&layouts);
            let mut external = vk::ExternalMemoryImageCreateInfo::default()
                .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
            let create_info = vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(vk_format)
                .extent(vk::Extent3D {
                    width: size.width,
                    height: size.height,
                    depth: 1,
                })
                .mip_levels(1)
                .array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1)
                .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
                .usage(usage)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .initial_layout(vk::ImageLayout::UNDEFINED)
                .push_next(&mut explicit)
                .push_next(&mut external);
            let image = self
                .device
                .core
                .create_image(&create_info, None)
                .map_err(|e| error("vkCreateImage", e))?;

            let fail = |what: &str, e: vk::Result| {
                self.device.core.destroy_image(image, None);
                Err(error(what, e))
            };
            let fd = match plane.fd.try_clone_to_owned() {
                Ok(fd) => fd,
                Err(e) => {
                    self.device.core.destroy_image(image, None);
                    return Err(format!("dup: {e}"));
                }
            };
            let mut fd_props = vk::MemoryFdPropertiesKHR::default();
            if let Err(e) = external_memory.get_memory_fd_properties(
                vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT,
                std::os::fd::AsRawFd::as_raw_fd(&fd),
                &mut fd_props,
            ) {
                return fail("vkGetMemoryFdPropertiesKHR", e);
            }
            let mut dedicated_req = vk::MemoryDedicatedRequirements::default();
            let mut requirements = vk::MemoryRequirements2::default().push_next(&mut dedicated_req);
            self.device.core.get_image_memory_requirements2(
                &vk::ImageMemoryRequirementsInfo2::default().image(image),
                &mut requirements,
            );
            let requirements = requirements.memory_requirements;
            let types = requirements.memory_type_bits & fd_props.memory_type_bits;
            if types == 0 {
                return fail("no memory type", vk::Result::ERROR_INVALID_EXTERNAL_HANDLE);
            }
            let dedicated = dedicated_only
                || dedicated_req.requires_dedicated_allocation != 0
                || dedicated_req.prefers_dedicated_allocation != 0;
            let mut import = vk::ImportMemoryFdInfoKHR::default()
                .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT)
                .fd(std::os::fd::AsRawFd::as_raw_fd(&fd));
            let mut dedicated_info = vk::MemoryDedicatedAllocateInfo::default().image(image);
            let mut allocate_info = vk::MemoryAllocateInfo::default()
                .allocation_size(requirements.size)
                .memory_type_index(types.trailing_zeros())
                .push_next(&mut import);
            if dedicated {
                allocate_info = allocate_info.push_next(&mut dedicated_info);
            }
            let memory = match self.device.core.allocate_memory(&allocate_info, None) {
                // A successful import owns the file descriptor.
                Ok(memory) => {
                    let _ = fd.into_raw_fd();
                    memory
                }
                Err(e) => return fail("vkAllocateMemory", e),
            };
            if let Err(e) = self.device.core.bind_image_memory(image, memory, 0) {
                self.device.core.free_memory(memory, None);
                return fail("vkBindImageMemory", e);
            }

            let texture = super::Texture {
                raw: image,
                memory_handle: !0,
                target_size: [size.width as u16, size.height as u16],
                format,
                external: None,
            };
            let view_info = vk::ImageViewCreateInfo::default()
                .image(image)
                .view_type(vk::ImageViewType::TYPE_2D)
                .format(vk_format)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                });
            let view = match self.device.core.create_image_view(&view_info, None) {
                Ok(view) => view,
                Err(e) => {
                    self.device.core.free_memory(memory, None);
                    return fail("vkCreateImageView", e);
                }
            };
            if !name.is_empty() {
                self.set_object_name(image, name);
            }
            Ok(DmabufTexture {
                texture,
                view: super::TextureView {
                    raw: view,
                    target_size: texture.target_size,
                    aspects: crate::TexelAspects::COLOR,
                },
                memory,
                producer_queue_family: if support.queue_family_foreign {
                    vk::QUEUE_FAMILY_FOREIGN_EXT
                } else {
                    vk::QUEUE_FAMILY_EXTERNAL
                },
                queue_family: self.queue_family_index,
            })
        }
    }

    /// Frees a texture made by `import_dmabuf`, once the GPU is done with it.
    pub fn destroy_dmabuf_texture(&self, texture: DmabufTexture) {
        // SAFETY: the objects were made by `import_dmabuf`; the caller waited
        // for the GPU to finish using them.
        unsafe {
            self.device.core.destroy_image_view(texture.view.raw, None);
            self.device.core.destroy_image(texture.texture.raw, None);
            self.device.core.free_memory(texture.memory, None);
        }
    }
}

impl super::CommandEncoder {
    /// Takes a dmabuf texture over from its producer before shaders sample it
    /// (outside a pass). Its contents are whatever the producer last wrote,
    /// in the general layout.
    pub fn acquire_dmabuf_texture(&mut self, texture: &DmabufTexture) {
        self.dmabuf_ownership(
            texture,
            texture.producer_queue_family,
            texture.queue_family,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::AccessFlags::empty(),
            vk::PipelineStageFlags::FRAGMENT_SHADER,
            vk::AccessFlags::SHADER_READ,
        );
    }

    /// Hands a dmabuf texture back to its producer after the passes that
    /// sampled it (outside a pass), so it can write the next picture there.
    pub fn release_dmabuf_texture(&mut self, texture: &DmabufTexture) {
        self.dmabuf_ownership(
            texture,
            texture.queue_family,
            texture.producer_queue_family,
            vk::PipelineStageFlags::FRAGMENT_SHADER,
            vk::AccessFlags::SHADER_READ,
            vk::PipelineStageFlags::BOTTOM_OF_PIPE,
            vk::AccessFlags::empty(),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn dmabuf_ownership(
        &mut self,
        texture: &DmabufTexture,
        from: u32,
        to: u32,
        src_stage: vk::PipelineStageFlags,
        src_access: vk::AccessFlags,
        dst_stage: vk::PipelineStageFlags,
        dst_access: vk::AccessFlags,
    ) {
        let barrier = vk::ImageMemoryBarrier {
            src_access_mask: src_access,
            dst_access_mask: dst_access,
            old_layout: vk::ImageLayout::GENERAL,
            new_layout: vk::ImageLayout::GENERAL,
            src_queue_family_index: from,
            dst_queue_family_index: to,
            image: texture.texture.raw,
            subresource_range: vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            },
            ..Default::default()
        };
        // SAFETY: a barrier on a live image, recorded between passes.
        unsafe {
            self.device.core.cmd_pipeline_barrier(
                self.buffers[0].raw,
                src_stage,
                dst_stage,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[barrier],
            );
        }
    }
}
