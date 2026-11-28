#![allow(non_upper_case_globals, non_snake_case)]

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use core_foundation::base::{CFType, CFTypeRef, OSStatus, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_video::image_buffer::CVImageBufferRef;
use core_video::pixel_buffer::{
    CVPixelBuffer, CVPixelBufferRef, kCVPixelBufferHeightKey, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use core_video::pixel_buffer_pool::{CVPixelBufferPool, kCVPixelBufferPoolMinimumBufferCountKey};

use crate::surface::PixelBuffer;

type CFAllocatorRef = *const c_void;
type CMFormatDescriptionRef = *mut c_void;
type CMBlockBufferRef = *mut c_void;
type CMSampleBufferRef = *mut c_void;
type VTDecompressionSessionRef = *mut c_void;
type VTPixelTransferSessionRef = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

impl CMTime {
    fn from_secs(t: f64) -> Self {
        CMTime { value: (t * 90_000.0).round() as i64, timescale: 90_000, flags: 1, epoch: 0 }
    }
    fn invalid() -> Self {
        CMTime { value: 0, timescale: 0, flags: 0, epoch: 0 }
    }
    fn secs(&self) -> f64 {
        if self.timescale == 0 { 0.0 } else { self.value as f64 / self.timescale as f64 }
    }
}

#[repr(C)]
struct CMSampleTimingInfo {
    duration: CMTime,
    presentation: CMTime,
    decode: CMTime,
}

type OutputCallback = extern "C" fn(
    refcon: *mut c_void,
    source_frame_refcon: *mut c_void,
    status: OSStatus,
    info_flags: u32,
    image_buffer: CVImageBufferRef,
    pts: CMTime,
    duration: CMTime,
);

#[repr(C)]
struct VTDecompressionOutputCallbackRecord {
    callback: OutputCallback,
    refcon: *mut c_void,
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    static kCFAllocatorNull: CFAllocatorRef;
    fn CMVideoFormatDescriptionCreateFromH264ParameterSets(
        allocator: CFAllocatorRef,
        count: usize,
        pointers: *const *const u8,
        sizes: *const usize,
        nal_header_length: i32,
        out: *mut CMFormatDescriptionRef,
    ) -> OSStatus;
    fn CMBlockBufferCreateWithMemoryBlock(
        allocator: CFAllocatorRef,
        memory: *mut c_void,
        block_length: usize,
        block_allocator: CFAllocatorRef,
        custom_source: *const c_void,
        offset: usize,
        data_length: usize,
        flags: u32,
        out: *mut CMBlockBufferRef,
    ) -> OSStatus;
    fn CMSampleBufferCreateReady(
        allocator: CFAllocatorRef,
        data: CMBlockBufferRef,
        format: CMFormatDescriptionRef,
        num_samples: isize,
        num_timing: isize,
        timing: *const CMSampleTimingInfo,
        num_sizes: isize,
        sizes: *const usize,
        out: *mut CMSampleBufferRef,
    ) -> OSStatus;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    static kCVImageBufferYCbCrMatrix_ITU_R_601_4: CFStringRef;
    static kCVImageBufferColorPrimaries_ITU_R_709_2: CFStringRef;
    static kCVImageBufferTransferFunction_ITU_R_709_2: CFStringRef;
    fn CVPixelBufferGetWidth(pb: CVPixelBufferRef) -> usize;
    fn CVPixelBufferGetHeight(pb: CVPixelBufferRef) -> usize;
}

#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    fn VTDecompressionSessionCreate(
        allocator: CFAllocatorRef,
        format: CMFormatDescriptionRef,
        decoder_spec: CFDictionaryRef,
        dest_attrs: CFDictionaryRef,
        callback: *const VTDecompressionOutputCallbackRecord,
        out: *mut VTDecompressionSessionRef,
    ) -> OSStatus;
    fn VTDecompressionSessionDecodeFrame(
        session: VTDecompressionSessionRef,
        sample: CMSampleBufferRef,
        flags: u32,
        source_refcon: *mut c_void,
        info_out: *mut u32,
    ) -> OSStatus;
    fn VTDecompressionSessionInvalidate(session: VTDecompressionSessionRef);
    fn VTDecompressionSessionCanAcceptFormatDescription(
        session: VTDecompressionSessionRef,
        format: CMFormatDescriptionRef,
    ) -> u8;
    fn VTPixelTransferSessionCreate(allocator: CFAllocatorRef, out: *mut VTPixelTransferSessionRef) -> OSStatus;
    fn VTPixelTransferSessionTransferImage(
        session: VTPixelTransferSessionRef,
        source: CVPixelBufferRef,
        dest: CVPixelBufferRef,
    ) -> OSStatus;
    fn VTPixelTransferSessionInvalidate(session: VTPixelTransferSessionRef);
    fn VTSessionSetProperty(session: *mut c_void, key: CFStringRef, value: CFTypeRef) -> OSStatus;
    static kVTPixelTransferPropertyKey_DestinationYCbCrMatrix: CFStringRef;
    static kVTPixelTransferPropertyKey_DestinationColorPrimaries: CFStringRef;
    static kVTPixelTransferPropertyKey_DestinationTransferFunction: CFStringRef;
    static kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder: CFStringRef;
}

struct Outputs {
    frames: Vec<(f64, CVPixelBuffer)>,
    errors: u32,
}

extern "C" fn on_decoded(
    refcon: *mut c_void,
    _source: *mut c_void,
    status: OSStatus,
    _flags: u32,
    image: CVImageBufferRef,
    pts: CMTime,
    _duration: CMTime,
) {
    let out = unsafe { &mut *(refcon as *mut Outputs) };
    if status != 0 || image.is_null() {
        out.errors += 1;
        return;
    }
    let pb = unsafe { CVPixelBuffer::wrap_under_get_rule(image as CVPixelBufferRef) };
    out.frames.push((pts.secs(), pb));
}

fn key(k: CFStringRef) -> CFString {
    unsafe { CFString::wrap_under_get_rule(k) }
}

fn surface_attrs(format: u32, width: Option<usize>, height: Option<usize>) -> CFDictionary<CFString, CFType> {
    let mut pairs = vec![
        (key(unsafe { kCVPixelBufferPixelFormatTypeKey }), CFNumber::from(format as i64).as_CFType()),
        (
            key(unsafe { kCVPixelBufferIOSurfacePropertiesKey }),
            CFDictionary::<CFString, CFType>::from_CFType_pairs(&[]).as_CFType(),
        ),
        (key(unsafe { kCVPixelBufferMetalCompatibilityKey }), CFBoolean::true_value().as_CFType()),
    ];
    if let (Some(w), Some(h)) = (width, height) {
        pairs.push((key(unsafe { kCVPixelBufferWidthKey }), CFNumber::from(w as i64).as_CFType()));
        pairs.push((key(unsafe { kCVPixelBufferHeightKey }), CFNumber::from(h as i64).as_CFType()));
    }
    CFDictionary::from_CFType_pairs(&pairs)
}

struct Converter {
    session: VTPixelTransferSessionRef,
    pool: CVPixelBufferPool,
    size: (usize, usize),
}

impl Converter {
    fn new(w: usize, h: usize) -> Option<Self> {
        let mut session = null_mut();
        if unsafe { VTPixelTransferSessionCreate(null(), &mut session) } != 0 {
            return None;
        }
        unsafe {
            VTSessionSetProperty(
                session,
                kVTPixelTransferPropertyKey_DestinationYCbCrMatrix,
                kCVImageBufferYCbCrMatrix_ITU_R_601_4 as CFTypeRef,
            );
            VTSessionSetProperty(
                session,
                kVTPixelTransferPropertyKey_DestinationColorPrimaries,
                kCVImageBufferColorPrimaries_ITU_R_709_2 as CFTypeRef,
            );
            VTSessionSetProperty(
                session,
                kVTPixelTransferPropertyKey_DestinationTransferFunction,
                kCVImageBufferTransferFunction_ITU_R_709_2 as CFTypeRef,
            );
        }
        let pool_attrs: CFDictionary<CFString, CFType> = CFDictionary::from_CFType_pairs(&[(
            key(unsafe { kCVPixelBufferPoolMinimumBufferCountKey }),
            CFNumber::from(4i64).as_CFType(),
        )]);
        let attrs = surface_attrs(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, Some(w), Some(h));
        let pool = CVPixelBufferPool::new(Some(&pool_attrs), Some(&attrs)).ok()?;
        Some(Self { session, pool, size: (w, h) })
    }

    fn convert(&self, src: &CVPixelBuffer) -> Option<CVPixelBuffer> {
        let dst = self.pool.create_pixel_buffer().ok()?;
        let st = unsafe {
            VTPixelTransferSessionTransferImage(self.session, src.as_concrete_TypeRef(), dst.as_concrete_TypeRef())
        };
        (st == 0).then_some(dst)
    }
}

impl Drop for Converter {
    fn drop(&mut self) {
        unsafe {
            VTPixelTransferSessionInvalidate(self.session);
            CFRelease(self.session as CFTypeRef);
        }
    }
}

pub struct VtDecoder {
    session: VTDecompressionSessionRef,
    format: CMFormatDescriptionRef,
    sps: Vec<u8>,
    pps: Vec<u8>,
    outputs: Box<Outputs>,
    converter: Option<Converter>,
    avcc: Vec<u8>,
}

unsafe impl Send for VtDecoder {}

fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut start: Option<usize> = None;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            if let Some(s) = start {
                let mut end = i;
                while end > s && data[end - 1] == 0 {
                    end -= 1;
                }
                out.push(&data[s..end]);
            }
            i += 3;
            start = Some(i);
        } else {
            i += 1;
        }
    }
    if let Some(s) = start {
        if s < data.len() {
            out.push(&data[s..]);
        }
    }
    out
}

impl VtDecoder {
    pub fn new() -> Self {
        Self {
            session: null_mut(),
            format: null_mut(),
            sps: Vec::new(),
            pps: Vec::new(),
            outputs: Box::new(Outputs { frames: Vec::new(), errors: 0 }),
            converter: None,
            avcc: Vec::new(),
        }
    }

    fn reset_session(&mut self) {
        unsafe {
            if !self.session.is_null() {
                VTDecompressionSessionInvalidate(self.session);
                CFRelease(self.session as CFTypeRef);
                self.session = null_mut();
            }
            if !self.format.is_null() {
                CFRelease(self.format as CFTypeRef);
                self.format = null_mut();
            }
        }
    }

    fn ensure_session(&mut self) -> bool {
        if self.sps.is_empty() || self.pps.is_empty() {
            return false;
        }
        let ptrs = [self.sps.as_ptr(), self.pps.as_ptr()];
        let sizes = [self.sps.len(), self.pps.len()];
        let mut format = null_mut();
        let st = unsafe {
            CMVideoFormatDescriptionCreateFromH264ParameterSets(null(), 2, ptrs.as_ptr(), sizes.as_ptr(), 4, &mut format)
        };
        if st != 0 {
            log::warn!("VideoToolbox: bad parameter sets ({st})");
            return false;
        }
        if !self.session.is_null()
            && unsafe { VTDecompressionSessionCanAcceptFormatDescription(self.session, format) } != 0
        {
            unsafe { CFRelease(self.format as CFTypeRef) };
            self.format = format;
            return true;
        }
        self.reset_session();
        self.format = format;
        let spec: CFDictionary<CFString, CFType> = CFDictionary::from_CFType_pairs(&[(
            key(unsafe { kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder }),
            CFBoolean::true_value().as_CFType(),
        )]);
        let attrs = surface_attrs(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, None, None);
        let record = VTDecompressionOutputCallbackRecord {
            callback: on_decoded,
            refcon: &mut *self.outputs as *mut Outputs as *mut c_void,
        };
        let mut session = null_mut();
        let st = unsafe {
            VTDecompressionSessionCreate(
                null(),
                self.format,
                spec.as_concrete_TypeRef(),
                attrs.as_concrete_TypeRef(),
                &record,
                &mut session,
            )
        };
        if st != 0 {
            log::warn!("VideoToolbox: failed to create decoder ({st})");
            return false;
        }
        self.session = session;
        true
    }

    pub fn is_ready(&self) -> bool {
        !self.session.is_null()
    }

    pub fn decode(&mut self, annexb: &[u8], pts: f64) -> Result<Vec<(f64, PixelBuffer)>, String> {
        let mut params_changed = false;
        self.avcc.clear();
        for nal in nal_units(annexb) {
            let Some(&h) = nal.first() else { continue };
            match h & 0x1F {
                7 => {
                    if self.sps != nal {
                        self.sps = nal.to_vec();
                        params_changed = true;
                    }
                }
                8 => {
                    if self.pps != nal {
                        self.pps = nal.to_vec();
                        params_changed = true;
                    }
                }
                9 => {}
                _ => {
                    self.avcc.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    self.avcc.extend_from_slice(nal);
                }
            }
        }
        if (params_changed || self.session.is_null()) && !self.ensure_session() {
            return Ok(Vec::new());
        }
        if self.avcc.is_empty() {
            return Ok(Vec::new());
        }

        unsafe {
            let mut block = null_mut();
            let len = self.avcc.len();
            let st = CMBlockBufferCreateWithMemoryBlock(
                null(),
                self.avcc.as_mut_ptr() as *mut c_void,
                len,
                kCFAllocatorNull,
                null(),
                0,
                len,
                0,
                &mut block,
            );
            if st != 0 {
                return Err(format!("CMBlockBufferCreate failed ({st})"));
            }
            let timing = CMSampleTimingInfo {
                duration: CMTime::invalid(),
                presentation: CMTime::from_secs(pts),
                decode: CMTime::invalid(),
            };
            let mut sample = null_mut();
            let st = CMSampleBufferCreateReady(null(), block, self.format, 1, 1, &timing, 1, &len, &mut sample);
            CFRelease(block as CFTypeRef);
            if st != 0 {
                return Err(format!("CMSampleBufferCreate failed ({st})"));
            }
            self.outputs.frames.clear();
            let mut info = 0u32;
            let st = VTDecompressionSessionDecodeFrame(self.session, sample, 0, null_mut(), &mut info);
            CFRelease(sample as CFTypeRef);
            if st != 0 {
                if st == -12911 || st == -12903 {
                    self.reset_session();
                }
                return Err(format!("VTDecompressionSessionDecodeFrame failed ({st})"));
            }
        }

        let mut out = Vec::new();
        for (pts, pb) in self.outputs.frames.drain(..) {
            let (w, h) = unsafe {
                (CVPixelBufferGetWidth(pb.as_concrete_TypeRef()), CVPixelBufferGetHeight(pb.as_concrete_TypeRef()))
            };
            if self.converter.as_ref().is_none_or(|c| c.size != (w, h)) {
                self.converter = Converter::new(w, h);
            }
            match self.converter.as_ref().and_then(|c| c.convert(&pb)) {
                Some(converted) => out.push((pts, PixelBuffer(converted))),
                None => return Err("pixel transfer failed".into()),
            }
        }
        Ok(out)
    }

    pub fn dimensions(pb: &PixelBuffer) -> (u32, u32) {
        unsafe {
            (
                CVPixelBufferGetWidth(pb.0.as_concrete_TypeRef()) as u32,
                CVPixelBufferGetHeight(pb.0.as_concrete_TypeRef()) as u32,
            )
        }
    }
}

impl Drop for VtDecoder {
    fn drop(&mut self) {
        self.reset_session();
    }
}
