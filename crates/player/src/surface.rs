use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_video::pixel_buffer::{
    CVPixelBuffer, kCVPixelBufferHeightKey, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
};
use core_video::pixel_buffer_pool::{CVPixelBufferPool, kCVPixelBufferPoolMinimumBufferCountKey};

pub struct PixelBuffer(pub CVPixelBuffer);
unsafe impl Send for PixelBuffer {}
unsafe impl Sync for PixelBuffer {}

pub struct SurfacePool {
    pool: CVPixelBufferPool,
    width: usize,
    height: usize,
    y_lut: [i32; 256],
}

impl SurfacePool {
    pub fn new(width: usize, height: usize) -> Option<Self> {
        let key = |k| unsafe { CFString::wrap_under_get_rule(k) };
        let attrs: CFDictionary<CFString, CFType> = CFDictionary::from_CFType_pairs(&[
            (
                key(unsafe { kCVPixelBufferPixelFormatTypeKey }),
                CFNumber::from(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange as i64).as_CFType(),
            ),
            (key(unsafe { kCVPixelBufferWidthKey }), CFNumber::from(width as i64).as_CFType()),
            (key(unsafe { kCVPixelBufferHeightKey }), CFNumber::from(height as i64).as_CFType()),
            (
                key(unsafe { kCVPixelBufferIOSurfacePropertiesKey }),
                CFDictionary::<CFString, CFType>::from_CFType_pairs(&[]).as_CFType(),
            ),
            (key(unsafe { kCVPixelBufferMetalCompatibilityKey }), CFBoolean::true_value().as_CFType()),
        ]);
        let pool_attrs: CFDictionary<CFString, CFType> = CFDictionary::from_CFType_pairs(&[(
            key(unsafe { kCVPixelBufferPoolMinimumBufferCountKey }),
            CFNumber::from(4i64).as_CFType(),
        )]);
        let pool = CVPixelBufferPool::new(Some(&pool_attrs), Some(&attrs)).ok()?;
        let mut y_lut = [0i32; 256];
        for (i, v) in y_lut.iter_mut().enumerate() {
            *v = (((i as i32 - 16) * 255 * 256) as f32 / 219.0).round() as i32;
        }
        Some(Self { pool, width, height, y_lut })
    }

    pub fn matches(&self, width: usize, height: usize) -> bool {
        self.width == width && self.height == height
    }

    pub fn fill(
        &self,
        y: &[u8],
        y_stride: usize,
        u: &[u8],
        v: &[u8],
        uv_stride: usize,
    ) -> Option<PixelBuffer> {
        let pb = self.pool.create_pixel_buffer().ok()?;
        if pb.lock_base_address(0) != 0 {
            return None;
        }
        let (w, h) = (self.width, self.height);
        unsafe {
            let dst_y = pb.get_base_address_of_plane(0) as *mut u8;
            let dst_uv = pb.get_base_address_of_plane(1) as *mut u8;
            let dy_stride = pb.get_bytes_per_row_of_plane(0);
            let duv_stride = pb.get_bytes_per_row_of_plane(1);
            let cw = w.div_ceil(2);
            let ch = h.div_ceil(2);
            let lut = &self.y_lut;
            for cy in 0..ch {
                let urow = &u[cy * uv_stride..cy * uv_stride + cw];
                let vrow = &v[cy * uv_stride..cy * uv_stride + cw];
                let duv = std::slice::from_raw_parts_mut(dst_uv.add(cy * duv_stride), cw * 2);
                let ly0 = cy * 2;
                let ly1 = (ly0 + 1).min(h - 1);
                let src0 = &y[ly0 * y_stride..ly0 * y_stride + w];
                let src1 = &y[ly1 * y_stride..ly1 * y_stride + w];
                let d0 = std::slice::from_raw_parts_mut(dst_y.add(ly0 * dy_stride), w);
                let d1 = std::slice::from_raw_parts_mut(dst_y.add(ly1 * dy_stride), w);
                for cx in 0..cw {
                    let cb = urow[cx] as i32 - 128;
                    let cr = vrow[cx] as i32 - 128;
                    let dl = 30 * cb + 57 * cr;
                    let x0 = cx * 2;
                    let x1 = (x0 + 1).min(w - 1);
                    d0[x0] = clamp8((lut[src0[x0] as usize] + dl) >> 8);
                    d0[x1] = clamp8((lut[src0[x1] as usize] + dl) >> 8);
                    d1[x0] = clamp8((lut[src1[x0] as usize] + dl) >> 8);
                    d1[x1] = clamp8((lut[src1[x1] as usize] + dl) >> 8);
                    duv[cx * 2] = clamp8(128 + ((288 * cb - 32 * cr) >> 8));
                    duv[cx * 2 + 1] = clamp8(128 + ((287 * cr - 21 * cb) >> 8));
                }
            }
        }
        pb.unlock_base_address(0);
        Some(PixelBuffer(pb))
    }
}

#[inline]
fn clamp8(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}
