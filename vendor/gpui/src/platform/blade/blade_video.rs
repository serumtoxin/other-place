//! Other Place: decoded video pictures in NV12 dmabufs (`DmabufNv12`, from
//! VA-API on Linux), drawn without a copy.
//!
//! Each plane is imported once as a texture (with its DRM format modifier)
//! and kept under the picture's memory id for as long as the decoder keeps
//! that memory; drawing then only takes the textures over from the decoder
//! and gives them back around the frame. A picture painted in a frame is
//! held until the GPU has finished that frame, so the decoder can't write
//! the next one into memory still being read. When importing fails, nothing
//! is drawn for that picture and `failed` tells the app to send copies.

use super::blade_renderer::{GlobalParams, PodBounds};
use crate::{DmabufNv12, PaintSurface};
use blade_graphics as gpu;
use bytemuck::{Pod, Zeroable};
use std::any::Any;
use std::os::fd::BorrowedFd;
use std::sync::{Arc, Weak};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct VideoSurfaceParams {
    bounds: PodBounds,
    content_mask: PodBounds,
    texture_rect: [f32; 4],
    y_clamp: [f32; 4],
    cb_cr_clamp: [f32; 4],
    cb_cr_offset: [f32; 2],
    pad: [f32; 2],
    /// Column-major, as WGSL takes it.
    ycbcr_to_rgb: [[f32; 4]; 4],
}

#[derive(blade_macros::ShaderData)]
pub(crate) struct ShaderVideoSurfacesData {
    globals: GlobalParams,
    video_locals: VideoSurfaceParams,
    t_y: gpu::TextureView,
    t_cb_cr: gpu::TextureView,
    s_surface: gpu::Sampler,
}

/// (Y, Cb, Cr, 1), each read as 0..1 from 8-bit samples, to RGB for limited
/// range colours with luma weights `kr` and `kb` (what the copies get from
/// `yuv::yuv_nv12_to_bgra` in the player).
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

/// The textures made from one picture's memory.
struct Import {
    id: u64,
    /// The decoder's handle on the memory: once it's gone, so is the memory's
    /// meaning, and the textures go as soon as the GPU is done with them.
    owner: Weak<dyn Any + Send + Sync>,
    y: gpu::DmabufTexture,
    cb_cr: gpu::DmabufTexture,
    /// The latest frame that drew it.
    last_use: Option<gpu::SyncPoint>,
}

/// What the renderer keeps for drawing `DmabufNv12` pictures.
pub(crate) struct VideoFrames {
    imports: Vec<Import>,
    /// Indexes into `imports` of the pictures the frame being recorded draws.
    this_frame: Vec<usize>,
    /// The pictures of submitted frames, until the GPU has finished each.
    in_flight: Vec<(gpu::SyncPoint, Vec<Arc<dyn Any + Send + Sync>>)>,
    /// Memory ids that couldn't be imported (each is only tried once).
    refused: Vec<u64>,
    failed: bool,
}

/// Imports beyond this many are let go once unused, even while their
/// decoder still has the memory (a decoder has well under this many).
const MAX_IMPORTS: usize = 48;

impl VideoFrames {
    pub(crate) fn new() -> Self {
        Self {
            imports: Vec::new(),
            this_frame: Vec::new(),
            in_flight: Vec::new(),
            refused: Vec::new(),
            failed: false,
        }
    }

    /// Whether importing or drawing a picture has failed (it stays so).
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    /// Before the frame's passes: makes sure every picture in `surfaces` is
    /// imported, and takes their textures over from the decoder.
    pub(crate) fn prepare(
        &mut self,
        gpu: &gpu::Context,
        encoder: &mut gpu::CommandEncoder,
        surfaces: &[PaintSurface],
    ) {
        self.this_frame.clear();
        for surface in surfaces {
            let picture = &surface.dmabuf;
            let index = match self.imports.iter().position(|i| i.id == picture.id) {
                Some(index) => index,
                None if self.refused.contains(&picture.id) => continue,
                None => match import(gpu, picture) {
                    Ok((y, cb_cr)) => {
                        self.imports.push(Import {
                            id: picture.id,
                            owner: Arc::downgrade(&picture.owner),
                            y,
                            cb_cr,
                            last_use: None,
                        });
                        self.imports.len() - 1
                    }
                    Err(e) => {
                        if !self.failed {
                            log::warn!("can't draw decoded video from the GPU ({e}); asking for copies");
                        }
                        self.failed = true;
                        self.refused.push(picture.id);
                        continue;
                    }
                },
            };
            if !self.this_frame.contains(&index) {
                let import = &self.imports[index];
                encoder.acquire_dmabuf_texture(&import.y);
                encoder.acquire_dmabuf_texture(&import.cb_cr);
                self.this_frame.push(index);
            }
        }
    }

    /// Draws the pictures of a batch (inside the frame's pass).
    pub(crate) fn draw(
        &self,
        pass: &mut gpu::RenderCommandEncoder,
        pipeline: &gpu::RenderPipeline,
        globals: GlobalParams,
        sampler: gpu::Sampler,
        surfaces: &[PaintSurface],
    ) {
        let mut encoder = pass.with(pipeline);
        for surface in surfaces {
            let picture = &surface.dmabuf;
            let Some(import) = self.imports.iter().find(|i| i.id == picture.id) else {
                continue;
            };
            let (w, h) = (picture.size.0 as f32, picture.size.1 as f32);
            let (x0, y0, vw, vh) = picture.visible;
            let (x0, y0, vw, vh) = (x0 as f32, y0 as f32, vw as f32, vh as f32);
            let (kr, kb) = if picture.bt709 { (0.2126, 0.0722) } else { (0.299, 0.114) };
            encoder.bind(
                0,
                &ShaderVideoSurfacesData {
                    globals,
                    video_locals: VideoSurfaceParams {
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
                    },
                    t_y: import.y.view(),
                    t_cb_cr: import.cb_cr.view(),
                    s_surface: sampler,
                },
            );
            encoder.draw(0, 4, 0, 1);
        }
    }

    /// After the frame's passes: gives the textures back to the decoder.
    pub(crate) fn release(&self, encoder: &mut gpu::CommandEncoder) {
        for &index in &self.this_frame {
            let import = &self.imports[index];
            encoder.release_dmabuf_texture(&import.y);
            encoder.release_dmabuf_texture(&import.cb_cr);
        }
    }

    /// After submitting the frame: holds its pictures until `sync_point`.
    pub(crate) fn submitted(&mut self, sync_point: &gpu::SyncPoint, surfaces: &[PaintSurface]) {
        for &index in &self.this_frame {
            self.imports[index].last_use = Some(sync_point.clone());
        }
        if !surfaces.is_empty() {
            let held = surfaces.iter().map(|s| s.dmabuf.owner.clone()).collect();
            self.in_flight.push((sync_point.clone(), held));
        }
    }

    /// Lets go of the pictures the GPU has finished with, and of imports
    /// whose memory the decoder no longer has.
    pub(crate) fn retire(&mut self, gpu: &gpu::Context) {
        self.in_flight.retain(|(sync_point, _)| !gpu.wait_for(sync_point, 0));
        let done = |i: &Import| i.last_use.as_ref().is_none_or(|sp| gpu.wait_for(sp, 0));
        let mut kept = self.imports.len();
        let mut index = 0;
        while index < self.imports.len() {
            let import = &self.imports[index];
            let unused = import.owner.strong_count() == 0 || kept > MAX_IMPORTS;
            if unused && done(import) {
                let import = self.imports.remove(index);
                gpu.destroy_dmabuf_texture(import.y);
                gpu.destroy_dmabuf_texture(import.cb_cr);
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

    /// When the renderer goes, after waiting for the GPU.
    pub(crate) fn destroy(&mut self, gpu: &gpu::Context) {
        self.in_flight.clear();
        for import in self.imports.drain(..) {
            gpu.destroy_dmabuf_texture(import.y);
            gpu.destroy_dmabuf_texture(import.cb_cr);
        }
    }
}

fn import(
    gpu: &gpu::Context,
    picture: &DmabufNv12,
) -> Result<(gpu::DmabufTexture, gpu::DmabufTexture), String> {
    let (w, h) = picture.size;
    if w == 0 || h == 0 || w % 2 != 0 || h % 2 != 0 {
        return Err(format!("a {w}x{h} picture"));
    }
    let plane = |i: usize| {
        let p = picture.planes[i];
        gpu::DmabufPlane {
            // SAFETY: the descriptor stays open while `picture.owner` lives,
            // which outlasts this call.
            fd: unsafe { BorrowedFd::borrow_raw(p.fd) },
            offset: p.offset as u64,
            pitch: p.pitch as u64,
            modifier: p.modifier,
        }
    };
    let extent = |w, h| gpu::Extent { width: w, height: h, depth: 1 };
    let y = gpu.import_dmabuf("video Y", gpu::TextureFormat::R8Unorm, extent(w, h), plane(0))?;
    match gpu.import_dmabuf(
        "video CbCr",
        gpu::TextureFormat::Rg8Unorm,
        extent(w / 2, h / 2),
        plane(1),
    ) {
        Ok(cb_cr) => Ok((y, cb_cr)),
        Err(e) => {
            gpu.destroy_dmabuf_texture(y);
            Err(e)
        }
    }
}
