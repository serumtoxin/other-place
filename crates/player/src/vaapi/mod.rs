mod ffi;
mod h264;

use std::fs::File;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt as _;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};

use parking_lot::Mutex;

use self::ffi::*;
use self::h264::{ListModification, Mmco, Pps, SliceHeader, SliceType, Sps};
use crate::hw::{HwDecoder, HwFrame};
use crate::video::FrameData;

struct Display {
    va: Va,
    dpy: VADisplay,
    config: VAConfigID,
    nv12: VAImageFormat,
    render_node: u64,
    _device: File,
}

unsafe impl Send for Display {}
unsafe impl Sync for Display {}

static DISPLAY: LazyLock<Result<Display, String>> = LazyLock::new(open_display);

fn display() -> Result<&'static Display, &'static str> {
    DISPLAY.as_ref().map_err(|e| e.as_str())
}

unsafe extern "C" fn libva_message(_: *mut std::ffi::c_void, message: *const std::ffi::c_char) {
    if !message.is_null() {
        let text = unsafe { std::ffi::CStr::from_ptr(message) }.to_string_lossy();
        log::debug!("libva: {}", text.trim_end());
    }
}

fn open_display() -> Result<Display, String> {
    let va = Va::load()?;
    let mut last_error = "no GPU render device (/dev/dri/renderD*)".to_string();
    for n in 128..136 {
        let path = format!("/dev/dri/renderD{n}");
        let Ok(device) = File::options().read(true).write(true).open(&path) else { continue };
        match init_display(&va, &device) {
            Ok((dpy, config, nv12)) => {
                let vendor = unsafe { (va.query_vendor_string)(dpy) };
                if !vendor.is_null() {
                    let vendor = unsafe { std::ffi::CStr::from_ptr(vendor) }.to_string_lossy();
                    log::info!("VA-API on {path}: {vendor}");
                }
                let render_node = device.metadata().map(|m| m.rdev()).unwrap_or(0);
                return Ok(Display { va, dpy, config, nv12, render_node, _device: device });
            }
            Err(e) => last_error = format!("{path}: {e}"),
        }
    }
    Err(last_error)
}

fn init_display(va: &Va, device: &File) -> Result<(VADisplay, VAConfigID, VAImageFormat), String> {
    unsafe {
        let dpy = (va.get_display_drm)(device.as_raw_fd());
        if dpy.is_null() {
            return Err("no VA display".into());
        }
        (va.set_error_callback)(dpy, Some(libva_message), ptr::null_mut());
        (va.set_info_callback)(dpy, Some(libva_message), ptr::null_mut());
        let (mut major, mut minor) = (0, 0);
        let status = (va.initialize)(dpy, &mut major, &mut minor);
        if status != VA_STATUS_SUCCESS {
            return Err(format!("vaInitialize: {}", va.describe(status)));
        }
        let fail = |what: &str, status| {
            (va.terminate)(dpy);
            Err(format!("{what}: {}", va.describe(status)))
        };
        let mut config = VA_INVALID_ID;
        let status =
            (va.create_config)(dpy, VA_PROFILE_H264_HIGH, VA_ENTRYPOINT_VLD, ptr::null_mut(), 0, &mut config);
        if status != VA_STATUS_SUCCESS {
            return fail("no H.264 decoding (vaCreateConfig)", status);
        }
        let mut formats = vec![std::mem::zeroed::<VAImageFormat>(); (va.max_num_image_formats)(dpy).max(0) as usize];
        let mut count = 0;
        let status = (va.query_image_formats)(dpy, formats.as_mut_ptr(), &mut count);
        if status != VA_STATUS_SUCCESS {
            return fail("vaQueryImageFormats", status);
        }
        formats.truncate(count.max(0) as usize);
        match formats.into_iter().find(|f| f.fourcc == VA_FOURCC_NV12) {
            Some(nv12) => Ok((dpy, config, nv12)),
            None => {
                (va.terminate)(dpy);
                Err("the driver can't copy out NV12 images".into())
            }
        }
    }
}

struct Session {
    d: &'static Display,
    context: VAContextID,
    surfaces: Vec<VASurfaceID>,
    shared: Vec<Option<Arc<Dmabuf>>>,
    image: VAImage,
    width_mbs: u32,
    height_mbs: u32,
}

static SPARE: Mutex<Option<Session>> = Mutex::new(None);

const SHARED_SURFACES: usize = 6;

static EXPORT_FAILED: AtomicBool = AtomicBool::new(false);

impl Session {
    fn surfaces_for(sps: &Sps, shared: bool) -> usize {
        sps.max_num_ref_frames.max(1) as usize + 2 + if shared { SHARED_SURFACES } else { 0 }
    }

    fn fits(&self, sps: &Sps, shared: bool) -> bool {
        let held = (0..self.surfaces.len()).filter(|&i| self.is_held(i)).count();
        self.width_mbs == sps.width_mbs
            && self.height_mbs == sps.height_mbs()
            && self.surfaces.len() >= Self::surfaces_for(sps, shared)
            && self.surfaces.len() - held >= Self::surfaces_for(sps, false)
    }

    fn is_held(&self, i: usize) -> bool {
        self.shared[i].as_ref().is_some_and(|s| Arc::strong_count(s) > 1)
    }

    fn is_free(&self, i: usize, dpb: &[RefPic]) -> bool {
        !dpb.iter().any(|r| r.surface == self.surfaces[i]) && !self.is_held(i)
    }

    fn new(d: &'static Display, sps: &Sps, shared: bool) -> Result<Self, String> {
        let (w, h) = (sps.width_mbs * 16, sps.height_mbs() * 16);
        let count = Self::surfaces_for(sps, shared);
        let mut s = Session {
            d,
            context: VA_INVALID_ID,
            surfaces: vec![VA_INVALID_ID; count],
            shared: vec![None; count],
            image: unsafe { std::mem::zeroed() },
            width_mbs: sps.width_mbs,
            height_mbs: sps.height_mbs(),
        };
        s.image.image_id = VA_INVALID_ID;
        let va = &d.va;
        unsafe {
            let n = s.surfaces.len() as u32;
            let status =
                (va.create_surfaces)(d.dpy, VA_RT_FORMAT_YUV420, w, h, s.surfaces.as_mut_ptr(), n, ptr::null_mut(), 0);
            if status != VA_STATUS_SUCCESS {
                s.surfaces.clear();
                return Err(format!("vaCreateSurfaces {w}x{h}: {}", va.describe(status)));
            }
            let status = (va.create_context)(
                d.dpy,
                d.config,
                w as i32,
                h as i32,
                VA_PROGRESSIVE,
                s.surfaces.as_mut_ptr(),
                n as i32,
                &mut s.context,
            );
            if status != VA_STATUS_SUCCESS {
                s.context = VA_INVALID_ID;
                return Err(format!("vaCreateContext {w}x{h}: {}", va.describe(status)));
            }
        }
        log::debug!("VA-API: decoding {w}x{h} with {} surfaces", s.surfaces.len());
        Ok(s)
    }

    fn image(&mut self) -> Result<&VAImage, String> {
        if self.image.image_id == VA_INVALID_ID {
            let (va, (w, h)) = (&self.d.va, (self.width_mbs * 16, self.height_mbs * 16));
            let mut format = self.d.nv12;
            let status = unsafe { (va.create_image)(self.d.dpy, &mut format, w as i32, h as i32, &mut self.image) };
            if status != VA_STATUS_SUCCESS {
                self.image.image_id = VA_INVALID_ID;
                return Err(format!("vaCreateImage {w}x{h}: {}", va.describe(status)));
            }
        }
        Ok(&self.image)
    }

    fn dmabuf(&mut self, i: usize) -> Result<Arc<Dmabuf>, String> {
        if let Some(d) = &self.shared[i] {
            return Ok(d.clone());
        }
        let d = Arc::new(Dmabuf::export(self.d, self.surfaces[i])?);
        self.shared[i] = Some(d.clone());
        Ok(d)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct DmabufPlane {
    object: usize,
    pub offset: u32,
    pub pitch: u32,
    pub modifier: u64,
}

pub struct Dmabuf {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub planes: [DmabufPlane; 2],
    objects: Vec<OwnedFd>,
}

impl Dmabuf {
    pub fn fd(&self, plane: usize) -> BorrowedFd<'_> {
        self.objects[self.planes[plane].object].as_fd()
    }

    fn export(d: &Display, surface: VASurfaceID) -> Result<Self, String> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let export = d.va.export_surface_handle.ok_or("libva is too old to share surfaces")?;
        let mut desc: VADRMPRIMESurfaceDescriptor = unsafe { std::mem::zeroed() };
        let status = unsafe {
            export(
                d.dpy,
                surface,
                VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2,
                VA_EXPORT_SURFACE_READ_ONLY | VA_EXPORT_SURFACE_SEPARATE_LAYERS,
                ptr::from_mut(&mut desc).cast(),
            )
        };
        if status != VA_STATUS_SUCCESS {
            return Err(format!("vaExportSurfaceHandle: {}", d.va.describe(status)));
        }
        let count = (desc.num_objects as usize).min(desc.objects.len());
        let objects: Vec<OwnedFd> = desc.objects[..count].iter().map(|o| unsafe { OwnedFd::from_raw_fd(o.fd) }).collect();
        let layers = &desc.layers[..(desc.num_layers as usize).min(desc.layers.len())];
        let plane = |i: usize, format: u32| -> Result<DmabufPlane, String> {
            let l = layers.get(i).ok_or("too few layers")?;
            if l.drm_format != format || l.num_planes != 1 {
                return Err(format!("layer {i} is {:#x} with {} planes", l.drm_format, l.num_planes));
            }
            let object = l.object_index[0] as usize;
            let o = desc.objects[..count].get(object).ok_or("a layer without memory")?;
            Ok(DmabufPlane { object, offset: l.offset[0], pitch: l.pitch[0], modifier: o.drm_format_modifier })
        };
        if desc.fourcc != VA_FOURCC_NV12 {
            return Err(format!("the surface is {:#x}, not NV12", desc.fourcc));
        }
        let planes = [plane(0, DRM_FORMAT_R8)?, plane(1, DRM_FORMAT_GR88)?];
        log::debug!(
            "VA-API: sharing surface {surface} ({}x{}, modifier {:#x}, {} dmabufs)",
            desc.width,
            desc.height,
            planes[0].modifier,
            objects.len()
        );
        Ok(Dmabuf {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            width: desc.width,
            height: desc.height,
            planes,
            objects,
        })
    }
}

pub struct DmabufFrame {
    pub dmabuf: Arc<Dmabuf>,
    pub crop: [u32; 4],
    pub bt709: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        let (va, dpy) = (&self.d.va, self.d.dpy);
        unsafe {
            if self.image.image_id != VA_INVALID_ID {
                (va.destroy_image)(dpy, self.image.image_id);
            }
            if self.context != VA_INVALID_ID {
                (va.destroy_context)(dpy, self.context);
            }
            if !self.surfaces.is_empty() {
                (va.destroy_surfaces)(dpy, self.surfaces.as_mut_ptr(), self.surfaces.len() as i32);
            }
        }
    }
}

unsafe impl Send for Session {}

#[derive(Clone, Copy)]
struct RefPic {
    surface: VASurfaceID,
    frame_num: u32,
    long_term: Option<u32>,
    top_poc: i32,
    bottom_poc: i32,
}

impl RefPic {
    fn poc(&self) -> i32 {
        self.top_poc.min(self.bottom_poc)
    }

    fn pic_num(&self, curr_frame_num: u32, max_frame_num: u32) -> i32 {
        if self.frame_num > curr_frame_num {
            self.frame_num as i32 - max_frame_num as i32
        } else {
            self.frame_num as i32
        }
    }

    fn va(&self) -> VAPictureH264 {
        let (frame_idx, flags) = match self.long_term {
            Some(idx) => (idx, VA_PICTURE_H264_LONG_TERM_REFERENCE),
            None => (self.frame_num, VA_PICTURE_H264_SHORT_TERM_REFERENCE),
        };
        VAPictureH264 {
            picture_id: self.surface,
            frame_idx,
            flags,
            top_field_order_cnt: self.top_poc,
            bottom_field_order_cnt: self.bottom_poc,
            va_reserved: [0; 4],
        }
    }
}

#[derive(Default)]
struct PocState {
    prev_ref_msb: i32,
    prev_ref_lsb: i32,
    prev_frame_num: u32,
    prev_frame_num_offset: i32,
}

pub struct Vaapi {
    sps: Vec<Option<Arc<Sps>>>,
    pps: Vec<Option<Arc<Pps>>>,
    session: Option<Session>,
    dpb: Vec<RefPic>,
    max_long_term_idx: Option<u32>,
    poc: PocState,
    started: bool,
    ready: bool,
    share: bool,
    shared_last: bool,
}

impl Drop for Vaapi {
    fn drop(&mut self) {
        if let Some(s) = self.session.take() {
            *SPARE.lock() = Some(s);
        }
    }
}

impl HwDecoder for Vaapi {
    const AVAILABLE: bool = true;
    const NAME: &'static str = "VA-API";

    fn usable() -> bool {
        static USABLE: LazyLock<bool> = LazyLock::new(|| match display() {
            Ok(_) => true,
            Err(e) => {
                log::warn!("VA-API unavailable ({e}): decoding video in software (openh264)");
                false
            }
        });
        *USABLE
    }

    fn new() -> Self {
        Self {
            sps: vec![None; 32],
            pps: vec![None; 256],
            session: None,
            dpb: Vec::new(),
            max_long_term_idx: None,
            poc: PocState::default(),
            started: false,
            ready: false,
            share: false,
            shared_last: false,
        }
    }

    fn is_ready(&self) -> bool {
        self.ready
    }

    fn describe(&self) -> &'static str {
        if self.shared_last { "VA-API (GPU, zero-copy)" } else { "VA-API (GPU)" }
    }

    fn set_gpu_frames(&mut self, device: Option<u64>) {
        let Ok(d) = display() else { return };
        let same_gpu = device.is_some_and(|n| n == d.render_node);
        if device.is_some() && !same_gpu {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                log::info!("VA-API decodes on another GPU than the window draws with: copying pictures")
            });
        }
        self.share = same_gpu && d.va.export_surface_handle.is_some() && !EXPORT_FAILED.load(Ordering::Relaxed);
    }

    fn decode(&mut self, annexb: &[u8], pts: f64) -> Result<Vec<HwFrame>, String> {
        let mut frames = Vec::new();
        let mut slices: Vec<Slice> = Vec::new();
        for nal in h264::nal_units(annexb) {
            match nal[0] & 0x1f {
                7 => {
                    let sps = Sps::parse(&nal[1..])?;
                    let id = sps.id as usize;
                    if self.sps[id].as_deref() != Some(&sps) {
                        self.sps[id] = Some(Arc::new(sps));
                    }
                }
                8 => {
                    let pps = Pps::parse(&nal[1..], |id| self.sps[id as usize].clone())?;
                    let id = pps.id as usize;
                    self.pps[id] = Some(Arc::new(pps));
                }
                1 | 5 => {
                    let (header, sps, pps) = SliceHeader::parse(
                        nal,
                        |id| self.sps[id as usize].clone(),
                        |id| self.pps[id as usize].clone(),
                    )?;
                    if header.redundant_pic_cnt > 0 {
                        continue;
                    }
                    if header.first_mb == 0 && !slices.is_empty() {
                        frames.extend(self.decode_picture(&std::mem::take(&mut slices), pts)?);
                    }
                    slices.push(Slice { header, sps, pps, nal });
                }
                _ => {}
            }
        }
        if !slices.is_empty() {
            frames.extend(self.decode_picture(&slices, pts)?);
        }
        Ok(frames)
    }
}

struct Slice<'a> {
    header: SliceHeader,
    sps: Arc<Sps>,
    pps: Arc<Pps>,
    nal: &'a [u8],
}

impl Vaapi {
    fn decode_picture(&mut self, slices: &[Slice], pts: f64) -> Result<Option<HwFrame>, String> {
        let first = &slices[0];
        let (h, sps, pps) = (&first.header, &*first.sps, &*first.pps);
        if sps.chroma_format_idc != 1 || sps.bit_depth_luma_minus8 != 0 || sps.bit_depth_chroma_minus8 != 0 {
            return Err(format!(
                "only 8-bit 4:2:0 video is decoded in hardware (profile {}, chroma format {}, {} bits)",
                sps.profile_idc,
                sps.chroma_format_idc,
                sps.bit_depth_luma_minus8 + 8
            ));
        }
        let intra = slices.iter().all(|s| matches!(s.header.slice_type, SliceType::I | SliceType::Si));
        if !self.started && !h.idr && !intra {
            return Ok(None);
        }
        let d = display().map_err(|e| e.to_string())?;
        let share = self.share;
        let fits = |s: &Session| s.fits(sps, false);
        if h.idr || !self.started || !self.session.as_ref().is_some_and(fits) {
            let fits = |s: &Session| s.fits(sps, share);
            if !self.session.as_ref().is_some_and(fits) {
                self.session = None;
                let spare = SPARE.lock().take();
                self.session = match spare {
                    Some(s) if fits(&s) => Some(s),
                    _ => Some(Session::new(d, sps, share)?),
                };
                self.dpb.clear();
            }
            self.started = true;
        }
        let session = self.session.as_ref().expect("session set up above");
        let max_frame_num = 1u32 << sps.log2_max_frame_num;

        if h.idr {
            self.dpb.clear();
            self.max_long_term_idx = None;
        }
        let (top_poc, bottom_poc, poc_msb, frame_num_offset) = self.picture_order_count(h, sps);
        let curr_poc = top_poc.min(bottom_poc);

        let index = (0..session.surfaces.len()).find(|&i| session.is_free(i, &self.dpb)).ok_or("no free surface")?;
        let target = session.surfaces[index];

        let mut pic: VAPictureParameterBufferH264 = unsafe { std::mem::zeroed() };
        pic.curr_pic = VAPictureH264 {
            picture_id: target,
            frame_idx: h.frame_num,
            flags: if h.nal_ref_idc != 0 { VA_PICTURE_H264_SHORT_TERM_REFERENCE } else { 0 },
            top_field_order_cnt: top_poc,
            bottom_field_order_cnt: bottom_poc,
            va_reserved: [0; 4],
        };
        pic.reference_frames = [VAPictureH264::INVALID; 16];
        for (slot, r) in pic.reference_frames.iter_mut().zip(&self.dpb) {
            *slot = r.va();
        }
        pic.picture_width_in_mbs_minus1 = (sps.width_mbs - 1) as u16;
        pic.picture_height_in_mbs_minus1 = (sps.height_mbs() - 1) as u16;
        pic.num_ref_frames = sps.max_num_ref_frames as u8;
        pic.seq_fields = sps.chroma_format_idc
            | (sps.separate_colour_plane as u32) << 2
            | (sps.gaps_in_frame_num_allowed as u32) << 3
            | (sps.frame_mbs_only as u32) << 4
            | (sps.mb_adaptive_frame_field as u32) << 5
            | (sps.direct_8x8_inference as u32) << 6
            | ((sps.level_idc >= 31) as u32) << 7
            | (sps.log2_max_frame_num - 4) << 8
            | sps.poc_type << 12
            | (sps.log2_max_poc_lsb - 4) << 14
            | (sps.delta_pic_order_always_zero as u32) << 18;
        pic.pic_init_qp_minus26 = pps.pic_init_qp_minus26 as i8;
        pic.pic_init_qs_minus26 = pps.pic_init_qs_minus26 as i8;
        pic.chroma_qp_index_offset = pps.chroma_qp_index_offset as i8;
        pic.second_chroma_qp_index_offset = pps.second_chroma_qp_index_offset as i8;
        pic.pic_fields = pps.entropy_coding_mode as u32
            | (pps.weighted_pred as u32) << 1
            | pps.weighted_bipred_idc << 2
            | (pps.transform_8x8_mode as u32) << 4
            | (pps.constrained_intra_pred as u32) << 6
            | (pps.bottom_field_pic_order_in_frame_present as u32) << 7
            | (pps.deblocking_filter_control_present as u32) << 8
            | (pps.redundant_pic_cnt_present as u32) << 9
            | ((h.nal_ref_idc != 0) as u32) << 10;
        pic.frame_num = h.frame_num as u16;

        let iq = VAIQMatrixBufferH264 { scaling_list_4x4: pps.scaling.l4x4, scaling_list_8x8: pps.scaling.l8x8, va_reserved: [0; 4] };

        let mut params = Vec::with_capacity(slices.len());
        for s in slices {
            params.push(self.slice_parameters(s, curr_poc, max_frame_num)?);
        }

        self.submit(session, target, &mut pic, &iq, slices, &mut params)?;
        let frame = self.output(index, sps, pts)?;
        self.ready = true;

        if h.nal_ref_idc != 0 {
            self.mark_references(h, sps, target, top_poc, bottom_poc);
        }
        let mmco5 = h.has_mmco5();
        if h.nal_ref_idc != 0 {
            if mmco5 {
                self.poc.prev_ref_msb = 0;
                self.poc.prev_ref_lsb = top_poc - curr_poc;
            } else {
                self.poc.prev_ref_msb = poc_msb;
                self.poc.prev_ref_lsb = h.poc_lsb as i32;
            }
        }
        self.poc.prev_frame_num = if mmco5 { 0 } else { h.frame_num };
        self.poc.prev_frame_num_offset = if mmco5 { 0 } else { frame_num_offset };
        Ok(Some(frame))
    }

    fn picture_order_count(&self, h: &SliceHeader, sps: &Sps) -> (i32, i32, i32, i32) {
        let max_frame_num = 1i32 << sps.log2_max_frame_num;
        let frame_num = h.frame_num as i32;
        let frame_num_offset = if h.idr {
            0
        } else if self.poc.prev_frame_num as i32 > frame_num {
            self.poc.prev_frame_num_offset + max_frame_num
        } else {
            self.poc.prev_frame_num_offset
        };
        match sps.poc_type {
            0 => {
                let (prev_msb, prev_lsb) = if h.idr { (0, 0) } else { (self.poc.prev_ref_msb, self.poc.prev_ref_lsb) };
                let max_lsb = 1i32 << sps.log2_max_poc_lsb;
                let lsb = h.poc_lsb as i32;
                let msb = if lsb < prev_lsb && prev_lsb - lsb >= max_lsb / 2 {
                    prev_msb + max_lsb
                } else if lsb > prev_lsb && lsb - prev_lsb > max_lsb / 2 {
                    prev_msb - max_lsb
                } else {
                    prev_msb
                };
                let top = msb + lsb;
                (top, top + h.delta_poc_bottom, msb, frame_num_offset)
            }
            1 => {
                let cycle = &sps.offset_for_ref_frame;
                let mut abs_frame_num = if cycle.is_empty() { 0 } else { frame_num_offset + frame_num };
                if h.nal_ref_idc == 0 && abs_frame_num > 0 {
                    abs_frame_num -= 1;
                }
                let mut expected = 0;
                if abs_frame_num > 0 {
                    let n = cycle.len() as i32;
                    let per_cycle: i32 = cycle.iter().sum();
                    let (count, in_cycle) = ((abs_frame_num - 1) / n, (abs_frame_num - 1) % n);
                    expected = count * per_cycle + cycle[..=in_cycle as usize].iter().sum::<i32>();
                }
                if h.nal_ref_idc == 0 {
                    expected += sps.offset_for_non_ref_pic;
                }
                let top = expected + h.delta_poc[0];
                (top, top + sps.offset_for_top_to_bottom_field + h.delta_poc[1], 0, frame_num_offset)
            }
            _ => {
                let poc = if h.idr {
                    0
                } else if h.nal_ref_idc == 0 {
                    2 * (frame_num_offset + frame_num) - 1
                } else {
                    2 * (frame_num_offset + frame_num)
                };
                (poc, poc, 0, frame_num_offset)
            }
        }
    }

    fn slice_parameters(&self, s: &Slice, curr_poc: i32, max_frame_num: u32) -> Result<Box<VASliceParameterBufferH264>, String> {
        let h = &s.header;
        let mut p: Box<VASliceParameterBufferH264> = Box::new(unsafe { std::mem::zeroed() });
        p.slice_data_size = s.nal.len() as u32;
        p.slice_data_offset = 0;
        p.slice_data_flag = 0;
        p.slice_data_bit_offset = h.header_bits as u16;
        p.first_mb_in_slice = h.first_mb as u16;
        p.slice_type = h.slice_type as u8;
        p.direct_spatial_mv_pred_flag = h.direct_spatial_mv_pred as u8;
        p.num_ref_idx_l0_active_minus1 = h.num_ref_idx_active[0].saturating_sub(1) as u8;
        p.num_ref_idx_l1_active_minus1 = h.num_ref_idx_active[1].saturating_sub(1) as u8;
        p.cabac_init_idc = h.cabac_init_idc as u8;
        p.slice_qp_delta = h.slice_qp_delta as i8;
        p.disable_deblocking_filter_idc = h.disable_deblocking_filter_idc as u8;
        p.slice_alpha_c0_offset_div2 = h.slice_alpha_c0_offset_div2 as i8;
        p.slice_beta_offset_div2 = h.slice_beta_offset_div2 as i8;
        p.ref_pic_list0 = [VAPictureH264::INVALID; 32];
        p.ref_pic_list1 = [VAPictureH264::INVALID; 32];

        let lists = match h.slice_type {
            SliceType::P | SliceType::Sp => 1,
            SliceType::B => 2,
            _ => 0,
        };
        for list in 0..lists {
            let refs = self.reference_list(h, list, curr_poc, max_frame_num)?;
            let out = if list == 0 { &mut p.ref_pic_list0 } else { &mut p.ref_pic_list1 };
            for (slot, &i) in out.iter_mut().zip(&refs) {
                *slot = self.dpb[i].va();
            }
        }

        if let Some(w) = &h.weights {
            p.luma_log2_weight_denom = w.luma_log2_denom as u8;
            p.chroma_log2_weight_denom = w.chroma_log2_denom as u8;
            p.luma_weight_l0_flag = w.luma_flag[0] as u8;
            p.chroma_weight_l0_flag = w.chroma_flag[0] as u8;
            p.luma_weight_l1_flag = w.luma_flag[1] as u8;
            p.chroma_weight_l1_flag = w.chroma_flag[1] as u8;
            for (i, &(weight, offset)) in w.luma[0].iter().enumerate() {
                (p.luma_weight_l0[i], p.luma_offset_l0[i]) = (weight, offset);
            }
            for (i, &(weight, offset)) in w.luma[1].iter().enumerate() {
                (p.luma_weight_l1[i], p.luma_offset_l1[i]) = (weight, offset);
            }
            for (i, c) in w.chroma[0].iter().enumerate() {
                for (j, &(weight, offset)) in c.iter().enumerate() {
                    (p.chroma_weight_l0[i][j], p.chroma_offset_l0[i][j]) = (weight, offset);
                }
            }
            for (i, c) in w.chroma[1].iter().enumerate() {
                for (j, &(weight, offset)) in c.iter().enumerate() {
                    (p.chroma_weight_l1[i][j], p.chroma_offset_l1[i][j]) = (weight, offset);
                }
            }
        }
        Ok(p)
    }

    fn reference_list(&self, h: &SliceHeader, list: usize, curr_poc: i32, max_frame_num: u32) -> Result<Vec<usize>, String> {
        let n = h.num_ref_idx_active[list] as usize;
        let pic_num = |i: usize| self.dpb[i].pic_num(h.frame_num, max_frame_num);
        let short: Vec<usize> = (0..self.dpb.len()).filter(|&i| self.dpb[i].long_term.is_none()).collect();
        let mut long: Vec<usize> = (0..self.dpb.len()).filter(|&i| self.dpb[i].long_term.is_some()).collect();
        long.sort_by_key(|&i| self.dpb[i].long_term);

        let mut init = Vec::with_capacity(self.dpb.len());
        if h.slice_type == SliceType::B {
            let poc = |i: usize| self.dpb[i].poc();
            let mut before: Vec<usize> = short.iter().copied().filter(|&i| poc(i) < curr_poc).collect();
            let mut after: Vec<usize> = short.iter().copied().filter(|&i| poc(i) > curr_poc).collect();
            before.sort_by_key(|&i| std::cmp::Reverse(poc(i)));
            after.sort_by_key(|&i| poc(i));
            let (first, second) = if list == 0 { (before, after) } else { (after, before) };
            init.extend(first);
            init.extend(second);
            init.extend(&long);
            if list == 1 && init.len() > 1 {
                let mut l0 = Vec::new();
                let mut b: Vec<usize> = short.iter().copied().filter(|&i| poc(i) < curr_poc).collect();
                let mut a: Vec<usize> = short.iter().copied().filter(|&i| poc(i) > curr_poc).collect();
                b.sort_by_key(|&i| std::cmp::Reverse(poc(i)));
                a.sort_by_key(|&i| poc(i));
                l0.extend(b);
                l0.extend(a);
                l0.extend(&long);
                if l0 == init {
                    init.swap(0, 1);
                }
            }
        } else {
            let mut s = short;
            s.sort_by_key(|&i| std::cmp::Reverse(pic_num(i)));
            init.extend(s);
            init.extend(&long);
        }

        let mut refs: Vec<Option<usize>> = init.into_iter().map(Some).collect();
        refs.truncate(n);
        refs.resize(n + 1, None);
        let curr_pic_num = h.frame_num as i32;
        let max_pic_num = max_frame_num as i32;
        let mut pred = curr_pic_num;
        let mut idx = 0;
        for m in &h.modifications[list] {
            if idx >= n {
                break;
            }
            let found = match *m {
                ListModification::ShortTerm { subtract, abs_diff } => {
                    let abs_diff = abs_diff as i32;
                    let mut no_wrap = if subtract { pred - abs_diff } else { pred + abs_diff };
                    if no_wrap < 0 {
                        no_wrap += max_pic_num;
                    } else if no_wrap >= max_pic_num {
                        no_wrap -= max_pic_num;
                    }
                    pred = no_wrap;
                    let num = if no_wrap > curr_pic_num { no_wrap - max_pic_num } else { no_wrap };
                    (0..self.dpb.len()).find(|&i| self.dpb[i].long_term.is_none() && pic_num(i) == num)
                }
                ListModification::LongTerm(num) => (0..self.dpb.len()).find(|&i| self.dpb[i].long_term == Some(num)),
            };
            let Some(pic) = found else {
                return Err("a reference picture is missing".into());
            };
            for c in (idx + 1..=n).rev() {
                refs[c] = refs[c - 1];
            }
            refs[idx] = Some(pic);
            idx += 1;
            let mut kept = idx;
            for c in idx..=n {
                if refs[c] != Some(pic) {
                    refs[kept] = refs[c];
                    kept += 1;
                }
            }
        }
        refs.truncate(n);
        let Some(fill) = refs.iter().flatten().next().copied().or((!self.dpb.is_empty()).then_some(0)) else {
            return Err("no reference pictures yet".into());
        };
        Ok(refs.into_iter().map(|r| r.unwrap_or(fill)).collect())
    }

    fn submit(
        &self,
        session: &Session,
        target: VASurfaceID,
        pic: &mut VAPictureParameterBufferH264,
        iq: &VAIQMatrixBufferH264,
        slices: &[Slice],
        params: &mut [Box<VASliceParameterBufferH264>],
    ) -> Result<(), String> {
        let (va, dpy, ctx) = (&session.d.va, session.d.dpy, session.context);
        let mut sources: Vec<(i32, usize, *mut std::ffi::c_void)> = vec![
            (VA_PICTURE_PARAMETER_BUFFER, size_of_val(pic), ptr::from_mut(pic).cast()),
            (VA_IQ_MATRIX_BUFFER, size_of_val(iq), ptr::from_ref(iq).cast_mut().cast()),
        ];
        for (s, p) in slices.iter().zip(params.iter_mut()) {
            sources.push((VA_SLICE_PARAMETER_BUFFER, size_of_val(&**p), ptr::from_mut(&mut **p).cast()));
            sources.push((VA_SLICE_DATA_BUFFER, s.nal.len(), s.nal.as_ptr().cast_mut().cast()));
        }
        let check = |what: &str, status| {
            if status == VA_STATUS_SUCCESS { Ok(()) } else { Err(format!("{what}: {}", va.describe(status))) }
        };
        let mut buffers: Vec<VABufferID> = Vec::with_capacity(sources.len());
        let result = unsafe {
            let mut made = Ok(());
            for (kind, size, data) in sources {
                let mut id = VA_INVALID_ID;
                made = check("vaCreateBuffer", (va.create_buffer)(dpy, ctx, kind, size as u32, 1, data, &mut id));
                if made.is_err() {
                    break;
                }
                buffers.push(id);
            }
            made.and_then(|()| {
                check("vaBeginPicture", (va.begin_picture)(dpy, ctx, target))?;
                let rendered =
                    check("vaRenderPicture", (va.render_picture)(dpy, ctx, buffers.as_mut_ptr(), buffers.len() as i32));
                let ended = check("vaEndPicture", (va.end_picture)(dpy, ctx));
                rendered.and(ended)
            })
        };
        for &id in &buffers {
            unsafe { (va.destroy_buffer)(dpy, id) };
        }
        result
    }

    fn output(&mut self, index: usize, sps: &Sps, pts: f64) -> Result<HwFrame, String> {
        let session = self.session.as_mut().expect("the picture was decoded into it");
        let (va, dpy, surface) = (&session.d.va, session.d.dpy, session.surfaces[index]);
        let status = unsafe { (va.sync_surface)(dpy, surface) };
        if status != VA_STATUS_SUCCESS {
            return Err(format!("vaSyncSurface: {}", va.describe(status)));
        }
        let held = (0..session.surfaces.len()).filter(|&i| i != index && session.is_held(i)).count();
        let room = session.surfaces.len().saturating_sub(Session::surfaces_for(sps, false));
        if self.share && held < room && !EXPORT_FAILED.load(Ordering::Relaxed) {
            match session.dmabuf(index) {
                Ok(dmabuf) => {
                    let (w, h) = sps.visible_size();
                    self.shared_last = true;
                    let frame = DmabufFrame { dmabuf, crop: [sps.crop[0], sps.crop[2], w, h], bt709: h >= 720 };
                    return Ok(HwFrame { pts, width: w, height: h, data: FrameData::Surface(frame) });
                }
                Err(e) => {
                    log::warn!("VA-API: pictures can't be shared with the display ({e}): copying them");
                    EXPORT_FAILED.store(true, Ordering::Relaxed);
                    self.share = false;
                }
            }
        }
        self.shared_last = false;
        Self::read_back(session, surface, sps, pts)
    }

    fn read_back(session: &mut Session, surface: VASurfaceID, sps: &Sps, pts: f64) -> Result<HwFrame, String> {
        let (va, dpy) = (&session.d.va, session.d.dpy);
        let (cw, ch) = (session.width_mbs * 16, session.height_mbs * 16);
        let image = session.image()?;
        let (w, h) = sps.visible_size();
        unsafe {
            let status = (va.get_image)(dpy, surface, 0, 0, cw, ch, image.image_id);
            if status != VA_STATUS_SUCCESS {
                return Err(format!("vaGetImage: {}", va.describe(status)));
            }
            let mut map: *mut std::ffi::c_void = ptr::null_mut();
            let status = (va.map_buffer)(dpy, image.buf, &mut map);
            if status != VA_STATUS_SUCCESS || map.is_null() {
                return Err(format!("vaMapBuffer: {}", va.describe(status)));
            }
            let data = std::slice::from_raw_parts(map as *const u8, image.data_size as usize);
            let (left, top) = (sps.crop[0] as usize, sps.crop[2] as usize);
            let (y_pitch, uv_pitch) = (image.pitches[0] as usize, image.pitches[1] as usize);
            let y_start = image.offsets[0] as usize + top * y_pitch + left;
            let uv_start = image.offsets[1] as usize + top / 2 * uv_pitch + left;
            let converted = match (data.get(y_start..), data.get(uv_start..)) {
                (Some(y), Some(uv)) => {
                    crate::video::nv12_to_bgra(y, y_pitch, uv, uv_pitch, w as usize, h as usize)
                }
                _ => None,
            };
            (va.unmap_buffer)(dpy, image.buf);
            let data = converted.ok_or("the picture couldn't be converted")?;
            Ok(HwFrame { pts, width: w, height: h, data })
        }
    }

    fn mark_references(&mut self, h: &SliceHeader, sps: &Sps, surface: VASurfaceID, top_poc: i32, bottom_poc: i32) {
        let max_frame_num = 1u32 << sps.log2_max_frame_num;
        let max_refs = sps.max_num_ref_frames.max(1) as usize;
        let mut current = RefPic { surface, frame_num: h.frame_num, long_term: None, top_poc, bottom_poc };
        if h.idr {
            self.dpb.clear();
            if h.long_term_reference {
                current.long_term = Some(0);
                self.max_long_term_idx = Some(0);
            } else {
                self.max_long_term_idx = None;
            }
        } else if let Some(ops) = &h.mmcos {
            let curr_pic_num = h.frame_num as i32;
            for op in ops {
                let short_with = |dpb: &[RefPic], diff: u32| {
                    let num = curr_pic_num - (diff as i32 + 1);
                    dpb.iter().position(|r| r.long_term.is_none() && r.pic_num(h.frame_num, max_frame_num) == num)
                };
                match *op {
                    Mmco::UnmarkShort(diff) => {
                        if let Some(i) = short_with(&self.dpb, diff) {
                            self.dpb.remove(i);
                        }
                    }
                    Mmco::UnmarkLong(num) => self.dpb.retain(|r| r.long_term != Some(num)),
                    Mmco::ShortToLong { diff, idx } => {
                        if let Some(i) = short_with(&self.dpb, diff) {
                            let surface = self.dpb[i].surface;
                            self.dpb.retain(|r| r.long_term != Some(idx) || r.surface == surface);
                            if let Some(r) = self.dpb.iter_mut().find(|r| r.surface == surface) {
                                r.long_term = Some(idx);
                            }
                        }
                    }
                    Mmco::MaxLongIdx(plus1) => {
                        self.max_long_term_idx = plus1.checked_sub(1);
                        let max = self.max_long_term_idx;
                        self.dpb.retain(|r| r.long_term.is_none_or(|idx| max.is_some_and(|m| idx <= m)));
                    }
                    Mmco::UnmarkAll => {
                        self.dpb.clear();
                        self.max_long_term_idx = None;
                        let poc = current.poc();
                        current.frame_num = 0;
                        current.top_poc -= poc;
                        current.bottom_poc -= poc;
                    }
                    Mmco::CurrentToLong(idx) => {
                        self.dpb.retain(|r| r.long_term != Some(idx));
                        current.long_term = Some(idx);
                    }
                }
            }
        } else if self.dpb.len() >= max_refs {
            let oldest = (0..self.dpb.len())
                .filter(|&i| self.dpb[i].long_term.is_none())
                .min_by_key(|&i| self.dpb[i].pic_num(h.frame_num, max_frame_num));
            if let Some(i) = oldest {
                self.dpb.remove(i);
            }
        }
        while self.dpb.len() >= max_refs {
            let oldest = (0..self.dpb.len())
                .min_by_key(|&i| (self.dpb[i].long_term.is_some(), self.dpb[i].pic_num(h.frame_num, max_frame_num)));
            match oldest {
                Some(i) => {
                    self.dpb.remove(i);
                }
                None => break,
            }
        }
        self.dpb.push(current);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use openh264::formats::YUVSource;

    use super::*;

    fn bgra_of(f: FrameData, w: usize, h: usize) -> Vec<u8> {
        let FrameData::Bgra { buffer_width, bgra, .. } = f else { panic!("a shared picture") };
        let bw = buffer_width as usize;
        (0..h).flat_map(|row| bgra[row * bw * 4..(row * bw + w) * 4].to_vec()).collect()
    }

    #[test]
    #[ignore]
    fn matches_software_decoding() {
        let path = std::env::var("OTHER_PLACE_TS").expect("OTHER_PLACE_TS=<segment.ts>");
        let data = std::fs::read(path).unwrap();
        let mut demux = crate::ts::TsDemuxer::new();
        let mut pes = demux.demux(&data);
        demux.flush(&mut pes);
        let units = crate::ts::video_access_units(&pes);
        assert!(Vaapi::usable(), "no VA-API here");

        let mut hw = Vaapi::new();
        let mut sw = openh264::decoder::Decoder::with_api_config(
            openh264::OpenH264API::from_source(),
            openh264::decoder::DecoderConfig::new().flush_after_decode(openh264::decoder::Flush::NoFlush),
        )
        .unwrap();
        let mut pending = std::collections::BinaryHeap::new();
        let mut hw_frames = BTreeMap::new();
        let mut sw_frames = BTreeMap::new();
        let convert = |yuv: &openh264::decoder::DecodedYUV<'_>| {
            let (w, h) = yuv.dimensions();
            let (ys, us, vs) = yuv.strides();
            let image = yuv::YuvPlanarImage {
                y_plane: yuv.y(),
                y_stride: ys as u32,
                u_plane: yuv.u(),
                u_stride: us as u32,
                v_plane: yuv.v(),
                v_stride: vs as u32,
                width: w as u32,
                height: h as u32,
            };
            let matrix = if h >= 720 { yuv::YuvStandardMatrix::Bt709 } else { yuv::YuvStandardMatrix::Bt601 };
            let mut bgra = vec![0; w * h * 4];
            yuv::yuv420_to_bgra(&image, &mut bgra, (w * 4) as u32, yuv::YuvRange::Limited, matrix).unwrap();
            bgra
        };
        let (mut compared, mut bad, mut worst) = (0, 0, f64::INFINITY);
        let mut hw_time = std::time::Duration::ZERO;
        let mut compare = |hw_frames: &mut BTreeMap<u64, Vec<u8>>, sw_frames: &mut BTreeMap<u64, Vec<u8>>| {
            let both: Vec<u64> = sw_frames.keys().filter(|k| hw_frames.contains_key(k)).copied().collect();
            for pts in both {
                let (hw, sw) = (hw_frames.remove(&pts).unwrap(), sw_frames.remove(&pts).unwrap());
                assert_eq!(hw.len(), sw.len(), "picture size at {pts}");
                let se: f64 = hw.iter().zip(&sw).map(|(a, b)| (*a as f64 - *b as f64).powi(2)).sum();
                let psnr = if se == 0.0 { f64::INFINITY } else { 10.0 * (255.0f64.powi(2) * hw.len() as f64 / se).log10() };
                if psnr < 45.0 {
                    if bad < 10 {
                        println!("picture {compared} (pts {pts}): PSNR {psnr:.1} dB");
                    }
                    bad += 1;
                }
                worst = worst.min(psnr);
                compared += 1;
            }
        };
        let reference = std::env::var("OTHER_PLACE_YUV").ok().map(|p| std::fs::read(p).unwrap());
        let mut display_order: Vec<u64> = units.iter().map(|(p, _)| p.unwrap()).collect();
        display_order.sort();
        for (i, (pts, au)) in units.iter().enumerate() {
            let pts = pts.unwrap();
            let t = std::time::Instant::now();
            let frames = hw.decode(au, pts as f64).unwrap();
            hw_time += t.elapsed();
            for f in frames {
                let (w, h) = (f.width as usize, f.height as usize);
                let fpts = f.pts as u64;
                hw_frames.insert(fpts, bgra_of(f.data, w, h));
                if let Some(raw) = &reference {
                    let size = w * h * 3 / 2;
                    let k = display_order.binary_search(&fpts).unwrap();
                    let frame = &raw[k * size..(k + 1) * size];
                    let (y, rest) = frame.split_at(w * h);
                    let (u, v) = rest.split_at(w * h / 4);
                    let image = yuv::YuvPlanarImage {
                        y_plane: y,
                        y_stride: w as u32,
                        u_plane: u,
                        u_stride: w as u32 / 2,
                        v_plane: v,
                        v_stride: w as u32 / 2,
                        width: w as u32,
                        height: h as u32,
                    };
                    let matrix = if h >= 720 { yuv::YuvStandardMatrix::Bt709 } else { yuv::YuvStandardMatrix::Bt601 };
                    let mut bgra = vec![0; w * h * 4];
                    yuv::yuv420_to_bgra(&image, &mut bgra, (w * 4) as u32, yuv::YuvRange::Limited, matrix).unwrap();
                    sw_frames.insert(fpts, bgra);
                }
            }
            if reference.is_none() {
                pending.push(std::cmp::Reverse(pts));
                if let Some(yuv) = sw.decode(au).unwrap() {
                    let std::cmp::Reverse(pts) = pending.pop().unwrap();
                    sw_frames.insert(pts, convert(&yuv));
                }
                if i == units.len() - 1 {
                    for yuv in sw.flush_remaining().unwrap() {
                        let std::cmp::Reverse(pts) = pending.pop().unwrap();
                        sw_frames.insert(pts, convert(&yuv));
                    }
                }
            }
            compare(&mut hw_frames, &mut sw_frames);
        }
        println!(
            "{} access units, hardware {:.2} ms each; {compared} pictures compared, {bad} differ, worst PSNR {worst:.1} dB",
            units.len(),
            hw_time.as_secs_f64() * 1000.0 / units.len() as f64
        );
        assert!(hw_frames.is_empty() && sw_frames.is_empty(), "pictures only one decoder made");
        assert_eq!(bad, 0, "hardware pictures differ from software decoding");
    }

    #[test]
    fn shares_pictures_through_a_quality_switch() {
        if !Vaapi::usable() {
            eprintln!("no VA-API here: skipped");
            return;
        }
        let pes = crate::ts::TsDemuxer::new().demux(include_bytes!("../../testdata/quality-switch.ts"));
        let units = crate::ts::video_access_units(&pes);
        let mut decoder = Vaapi::new();
        decoder.set_gpu_frames(Some(display().unwrap().render_node));
        let mut held: Vec<DmabufFrame> = Vec::new();
        let (mut shared, mut copied) = ([0; 2], [0; 2]);
        for (raw, data) in &units {
            let pts = raw.expect("every access unit has a timestamp") as f64 / 90_000.0;
            for f in decoder.decode(data, pts).expect("decoding stalled or failed") {
                let part = usize::from(f.width == 160);
                match f.data {
                    FrameData::Surface(frame) => {
                        let d = &frame.dmabuf;
                        assert_eq!(frame.crop, [0, 0, f.width, f.height]);
                        assert_eq!((d.width, d.height), (f.width.div_ceil(16) * 16, f.height.div_ceil(16) * 16));
                        assert!(!frame.bt709, "below 720 rows is BT.601");
                        assert!(held.iter().all(|h| h.dmabuf.id != d.id), "a surface on screen was decoded into");
                        shared[part] += 1;
                        held.push(frame);
                        while part == 1 && held.len() > 3 {
                            held.remove(0);
                        }
                    }
                    FrameData::Bgra { .. } => copied[part] += 1,
                }
            }
        }
        eprintln!("shared {shared:?}, copied {copied:?}");
        assert_eq!(shared[0] + copied[0], 60);
        assert!(shared[0] >= SHARED_SURFACES && copied[0] > 0, "the spare surfaces weren't all shared, then copies");
        assert!(shared[1] >= 50, "too few pictures shared after the switch");
    }
}
