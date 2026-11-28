// Transcribed from libva (MIT; see THIRD-PARTY.md).

use std::ffi::{c_char, c_int, c_uint, c_void};

use libloading::Library;

pub type VADisplay = *mut c_void;
pub type VAStatus = c_int;
pub type VAGenericID = c_uint;
pub type VAConfigID = VAGenericID;
pub type VAContextID = VAGenericID;
pub type VASurfaceID = VAGenericID;
pub type VABufferID = VAGenericID;
pub type VAImageID = VAGenericID;
pub type VAMessageCallback = Option<unsafe extern "C" fn(*mut c_void, *const c_char)>;

pub const VA_STATUS_SUCCESS: VAStatus = 0;
pub const VA_INVALID_ID: u32 = 0xffff_ffff;
pub const VA_PROFILE_H264_HIGH: c_int = 7;
pub const VA_ENTRYPOINT_VLD: c_int = 1;
pub const VA_RT_FORMAT_YUV420: c_uint = 1;
pub const VA_PROGRESSIVE: c_int = 1;
pub const VA_FOURCC_NV12: u32 = 0x3231_564E;

pub const VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2: u32 = 0x4000_0000;
pub const VA_EXPORT_SURFACE_READ_ONLY: u32 = 0x0001;
pub const VA_EXPORT_SURFACE_SEPARATE_LAYERS: u32 = 0x0004;
pub const DRM_FORMAT_R8: u32 = u32::from_le_bytes(*b"R8  ");
pub const DRM_FORMAT_GR88: u32 = u32::from_le_bytes(*b"GR88");

pub const VA_PICTURE_PARAMETER_BUFFER: c_int = 0;
pub const VA_IQ_MATRIX_BUFFER: c_int = 1;
pub const VA_SLICE_PARAMETER_BUFFER: c_int = 4;
pub const VA_SLICE_DATA_BUFFER: c_int = 5;

pub const VA_PICTURE_H264_INVALID: u32 = 0x01;
pub const VA_PICTURE_H264_SHORT_TERM_REFERENCE: u32 = 0x08;
pub const VA_PICTURE_H264_LONG_TERM_REFERENCE: u32 = 0x10;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VAPictureH264 {
    pub picture_id: VASurfaceID,
    pub frame_idx: u32,
    pub flags: u32,
    pub top_field_order_cnt: i32,
    pub bottom_field_order_cnt: i32,
    pub va_reserved: [u32; 4],
}

impl VAPictureH264 {
    pub const INVALID: Self = Self {
        picture_id: VA_INVALID_ID,
        frame_idx: 0,
        flags: VA_PICTURE_H264_INVALID,
        top_field_order_cnt: 0,
        bottom_field_order_cnt: 0,
        va_reserved: [0; 4],
    };
}

#[repr(C)]
pub struct VAPictureParameterBufferH264 {
    pub curr_pic: VAPictureH264,
    pub reference_frames: [VAPictureH264; 16],
    pub picture_width_in_mbs_minus1: u16,
    pub picture_height_in_mbs_minus1: u16,
    pub bit_depth_luma_minus8: u8,
    pub bit_depth_chroma_minus8: u8,
    pub num_ref_frames: u8,
    pub seq_fields: u32,
    pub num_slice_groups_minus1: u8,
    pub slice_group_map_type: u8,
    pub slice_group_change_rate_minus1: u16,
    pub pic_init_qp_minus26: i8,
    pub pic_init_qs_minus26: i8,
    pub chroma_qp_index_offset: i8,
    pub second_chroma_qp_index_offset: i8,
    pub pic_fields: u32,
    pub frame_num: u16,
    pub va_reserved: [u32; 8],
}

#[repr(C)]
pub struct VAIQMatrixBufferH264 {
    pub scaling_list_4x4: [[u8; 16]; 6],
    pub scaling_list_8x8: [[u8; 64]; 2],
    pub va_reserved: [u32; 4],
}

#[repr(C)]
pub struct VASliceParameterBufferH264 {
    pub slice_data_size: u32,
    pub slice_data_offset: u32,
    pub slice_data_flag: u32,
    pub slice_data_bit_offset: u16,
    pub first_mb_in_slice: u16,
    pub slice_type: u8,
    pub direct_spatial_mv_pred_flag: u8,
    pub num_ref_idx_l0_active_minus1: u8,
    pub num_ref_idx_l1_active_minus1: u8,
    pub cabac_init_idc: u8,
    pub slice_qp_delta: i8,
    pub disable_deblocking_filter_idc: u8,
    pub slice_alpha_c0_offset_div2: i8,
    pub slice_beta_offset_div2: i8,
    pub ref_pic_list0: [VAPictureH264; 32],
    pub ref_pic_list1: [VAPictureH264; 32],
    pub luma_log2_weight_denom: u8,
    pub chroma_log2_weight_denom: u8,
    pub luma_weight_l0_flag: u8,
    pub luma_weight_l0: [i16; 32],
    pub luma_offset_l0: [i16; 32],
    pub chroma_weight_l0_flag: u8,
    pub chroma_weight_l0: [[i16; 2]; 32],
    pub chroma_offset_l0: [[i16; 2]; 32],
    pub luma_weight_l1_flag: u8,
    pub luma_weight_l1: [i16; 32],
    pub luma_offset_l1: [i16; 32],
    pub chroma_weight_l1_flag: u8,
    pub chroma_weight_l1: [[i16; 2]; 32],
    pub chroma_offset_l1: [[i16; 2]; 32],
    pub va_reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VAImageFormat {
    pub fourcc: u32,
    pub byte_order: u32,
    pub bits_per_pixel: u32,
    pub depth: u32,
    pub red_mask: u32,
    pub green_mask: u32,
    pub blue_mask: u32,
    pub alpha_mask: u32,
    pub va_reserved: [u32; 4],
}

#[repr(C)]
pub struct VAImage {
    pub image_id: VAImageID,
    pub format: VAImageFormat,
    pub buf: VABufferID,
    pub width: u16,
    pub height: u16,
    pub data_size: u32,
    pub num_planes: u32,
    pub pitches: [u32; 3],
    pub offsets: [u32; 3],
    pub num_palette_entries: i32,
    pub entry_bytes: i32,
    pub component_order: [i8; 4],
    pub va_reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VADRMPRIMEObject {
    pub fd: c_int,
    pub size: u32,
    pub drm_format_modifier: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VADRMPRIMELayer {
    pub drm_format: u32,
    pub num_planes: u32,
    pub object_index: [u32; 4],
    pub offset: [u32; 4],
    pub pitch: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VADRMPRIMESurfaceDescriptor {
    pub fourcc: u32,
    pub width: u32,
    pub height: u32,
    pub num_objects: u32,
    pub objects: [VADRMPRIMEObject; 4],
    pub num_layers: u32,
    pub layers: [VADRMPRIMELayer; 4],
}

const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<VAPictureH264>() == 36);
    assert!(size_of::<VAPictureParameterBufferH264>() == 672);
    assert!(offset_of!(VAPictureParameterBufferH264, seq_fields) == 620);
    assert!(offset_of!(VAPictureParameterBufferH264, pic_fields) == 632);
    assert!(offset_of!(VAPictureParameterBufferH264, frame_num) == 636);
    assert!(size_of::<VAIQMatrixBufferH264>() == 240);
    assert!(size_of::<VASliceParameterBufferH264>() == 3128);
    assert!(offset_of!(VASliceParameterBufferH264, ref_pic_list0) == 28);
    assert!(offset_of!(VASliceParameterBufferH264, luma_log2_weight_denom) == 2332);
    assert!(size_of::<VAImageFormat>() == 48);
    assert!(size_of::<VAImage>() == 120);
    assert!(size_of::<VADRMPRIMESurfaceDescriptor>() == 312);
    assert!(offset_of!(VADRMPRIMESurfaceDescriptor, num_layers) == 80);
    assert!(offset_of!(VADRMPRIMESurfaceDescriptor, layers) == 84);
};

pub struct Va {
    pub get_display_drm: unsafe extern "C" fn(c_int) -> VADisplay,
    pub set_error_callback: unsafe extern "C" fn(VADisplay, VAMessageCallback, *mut c_void) -> VAMessageCallback,
    pub set_info_callback: unsafe extern "C" fn(VADisplay, VAMessageCallback, *mut c_void) -> VAMessageCallback,
    pub initialize: unsafe extern "C" fn(VADisplay, *mut c_int, *mut c_int) -> VAStatus,
    pub terminate: unsafe extern "C" fn(VADisplay) -> VAStatus,
    pub error_str: unsafe extern "C" fn(VAStatus) -> *const c_char,
    pub query_vendor_string: unsafe extern "C" fn(VADisplay) -> *const c_char,
    pub create_config:
        unsafe extern "C" fn(VADisplay, c_int, c_int, *mut c_void, c_int, *mut VAConfigID) -> VAStatus,
    pub create_surfaces: unsafe extern "C" fn(
        VADisplay,
        c_uint,
        c_uint,
        c_uint,
        *mut VASurfaceID,
        c_uint,
        *mut c_void,
        c_uint,
    ) -> VAStatus,
    pub destroy_surfaces: unsafe extern "C" fn(VADisplay, *mut VASurfaceID, c_int) -> VAStatus,
    pub create_context: unsafe extern "C" fn(
        VADisplay,
        VAConfigID,
        c_int,
        c_int,
        c_int,
        *mut VASurfaceID,
        c_int,
        *mut VAContextID,
    ) -> VAStatus,
    pub destroy_context: unsafe extern "C" fn(VADisplay, VAContextID) -> VAStatus,
    pub create_buffer: unsafe extern "C" fn(
        VADisplay,
        VAContextID,
        c_int,
        c_uint,
        c_uint,
        *mut c_void,
        *mut VABufferID,
    ) -> VAStatus,
    pub destroy_buffer: unsafe extern "C" fn(VADisplay, VABufferID) -> VAStatus,
    pub map_buffer: unsafe extern "C" fn(VADisplay, VABufferID, *mut *mut c_void) -> VAStatus,
    pub unmap_buffer: unsafe extern "C" fn(VADisplay, VABufferID) -> VAStatus,
    pub begin_picture: unsafe extern "C" fn(VADisplay, VAContextID, VASurfaceID) -> VAStatus,
    pub render_picture: unsafe extern "C" fn(VADisplay, VAContextID, *mut VABufferID, c_int) -> VAStatus,
    pub end_picture: unsafe extern "C" fn(VADisplay, VAContextID) -> VAStatus,
    pub sync_surface: unsafe extern "C" fn(VADisplay, VASurfaceID) -> VAStatus,
    pub max_num_image_formats: unsafe extern "C" fn(VADisplay) -> c_int,
    pub query_image_formats: unsafe extern "C" fn(VADisplay, *mut VAImageFormat, *mut c_int) -> VAStatus,
    pub create_image: unsafe extern "C" fn(VADisplay, *mut VAImageFormat, c_int, c_int, *mut VAImage) -> VAStatus,
    pub destroy_image: unsafe extern "C" fn(VADisplay, VAImageID) -> VAStatus,
    pub get_image:
        unsafe extern "C" fn(VADisplay, VASurfaceID, c_int, c_int, c_uint, c_uint, VAImageID) -> VAStatus,
    pub export_surface_handle: Option<unsafe extern "C" fn(VADisplay, VASurfaceID, u32, u32, *mut c_void) -> VAStatus>,
    _va: Library,
    _va_drm: Library,
}

impl Va {
    pub fn load() -> Result<Self, String> {
        unsafe {
            let va = Library::new("libva.so.2").map_err(|e| format!("libva not found ({e})"))?;
            let va_drm = Library::new("libva-drm.so.2").map_err(|e| format!("libva-drm not found ({e})"))?;
            macro_rules! sym {
                ($lib:expr, $name:literal) => {
                    *$lib.get($name).map_err(|e| format!("libva is too old ({e})"))?
                };
            }
            Ok(Self {
                get_display_drm: sym!(va_drm, b"vaGetDisplayDRM\0"),
                set_error_callback: sym!(va, b"vaSetErrorCallback\0"),
                set_info_callback: sym!(va, b"vaSetInfoCallback\0"),
                initialize: sym!(va, b"vaInitialize\0"),
                terminate: sym!(va, b"vaTerminate\0"),
                error_str: sym!(va, b"vaErrorStr\0"),
                query_vendor_string: sym!(va, b"vaQueryVendorString\0"),
                create_config: sym!(va, b"vaCreateConfig\0"),
                create_surfaces: sym!(va, b"vaCreateSurfaces\0"),
                destroy_surfaces: sym!(va, b"vaDestroySurfaces\0"),
                create_context: sym!(va, b"vaCreateContext\0"),
                destroy_context: sym!(va, b"vaDestroyContext\0"),
                create_buffer: sym!(va, b"vaCreateBuffer\0"),
                destroy_buffer: sym!(va, b"vaDestroyBuffer\0"),
                map_buffer: sym!(va, b"vaMapBuffer\0"),
                unmap_buffer: sym!(va, b"vaUnmapBuffer\0"),
                begin_picture: sym!(va, b"vaBeginPicture\0"),
                render_picture: sym!(va, b"vaRenderPicture\0"),
                end_picture: sym!(va, b"vaEndPicture\0"),
                sync_surface: sym!(va, b"vaSyncSurface\0"),
                max_num_image_formats: sym!(va, b"vaMaxNumImageFormats\0"),
                query_image_formats: sym!(va, b"vaQueryImageFormats\0"),
                create_image: sym!(va, b"vaCreateImage\0"),
                destroy_image: sym!(va, b"vaDestroyImage\0"),
                get_image: sym!(va, b"vaGetImage\0"),
                export_surface_handle: va.get(b"vaExportSurfaceHandle\0").ok().map(|s| *s),
                _va: va,
                _va_drm: va_drm,
            })
        }
    }

    pub fn describe(&self, status: VAStatus) -> String {
        let s = unsafe { (self.error_str)(status) };
        if s.is_null() {
            return format!("VA status {status}");
        }
        unsafe { std::ffi::CStr::from_ptr(s) }.to_string_lossy().into_owned()
    }
}
