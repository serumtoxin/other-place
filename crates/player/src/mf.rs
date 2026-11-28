use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, LazyLock};

use parking_lot::Mutex;
use windows::core::{s, w, Interface, HRESULT, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, E_FAIL, HANDLE, HMODULE, LUID, S_OK};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
    D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX, D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIDevice, IDXGIFactory4, IDXGIKeyedMutex, IDXGIResource1,
    DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE,
};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MSH264DecoderMFT, IMFDXGIBuffer, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaType, IMFSample,
    IMFTransform, MFMediaType_Video, MFSampleExtension_CleanPoint, MFVideoArea, MFVideoFormat_H264,
    MFVideoFormat_NV12, MFSTARTUP_LITE, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
    MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_DATA_BUFFER_FORMAT_CHANGE,
    MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE, MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_MT_DEFAULT_STRIDE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE,
    MF_SA_D3D11_AWARE, MF_VERSION, CODECAPI_AVDecVideoAcceleration_H264, MFVideoInterlace_MixedInterlaceOrProgressive,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

use crate::hw::{HwDecoder, HwFrame};
use crate::video::{nv12_to_bgra, FrameData};

type Result<T, E = windows::core::Error> = std::result::Result<T, E>;

struct Api {
    create_sample: unsafe extern "system" fn(*mut *mut c_void) -> HRESULT,
    create_memory_buffer: unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT,
    create_media_type: unsafe extern "system" fn(*mut *mut c_void) -> HRESULT,
    create_device_manager: unsafe extern "system" fn(*mut u32, *mut *mut c_void) -> HRESULT,
}

static API: LazyLock<Option<Api>> = LazyLock::new(|| match unsafe { Api::load() } {
    Ok(api) => Some(api),
    Err(e) => {
        log::warn!("Media Foundation is missing ({e}); decoding H.264 with openh264");
        None
    }
});

impl Api {
    unsafe fn load() -> Result<Api, String> {
        unsafe {
            let lib = LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|e| e.to_string())?;
            let find = |name: windows::core::PCSTR| {
                GetProcAddress(lib, name).ok_or_else(|| format!("mfplat.dll has no {}", name.display()))
            };
            let startup: unsafe extern "system" fn(u32, u32) -> HRESULT = std::mem::transmute(find(s!("MFStartup"))?);
            let api = Api {
                create_sample: std::mem::transmute(find(s!("MFCreateSample"))?),
                create_memory_buffer: std::mem::transmute(find(s!("MFCreateMemoryBuffer"))?),
                create_media_type: std::mem::transmute(find(s!("MFCreateMediaType"))?),
                create_device_manager: std::mem::transmute(find(s!("MFCreateDXGIDeviceManager"))?),
            };
            startup(MF_VERSION, MFSTARTUP_LITE).ok().map_err(|e| e.to_string())?;
            Ok(api)
        }
    }

    fn sample(&self) -> Result<IMFSample> {
        let mut raw = null_mut();
        unsafe {
            (self.create_sample)(&mut raw).ok()?;
            Ok(IMFSample::from_raw(raw))
        }
    }

    fn memory_buffer(&self, len: u32) -> Result<IMFMediaBuffer> {
        let mut raw = null_mut();
        unsafe {
            (self.create_memory_buffer)(len, &mut raw).ok()?;
            Ok(IMFMediaBuffer::from_raw(raw))
        }
    }

    fn media_type(&self) -> Result<IMFMediaType> {
        let mut raw = null_mut();
        unsafe {
            (self.create_media_type)(&mut raw).ok()?;
            Ok(IMFMediaType::from_raw(raw))
        }
    }
}

struct Com(bool);

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

thread_local! {
    static COM: Com = Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
}

struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    manager: IMFDXGIDeviceManager,
    adapter: u64,
    asked: Option<u64>,
    pool: Mutex<Pool>,
    can_share: AtomicBool,
}

unsafe impl Send for Gpu {}
unsafe impl Sync for Gpu {}

enum GpuState {
    Untried,
    Missing,
    Ready(Arc<Gpu>),
}

static GPU: Mutex<GpuState> = Mutex::new(GpuState::Untried);

const MAX_SHARED_TEXTURES: usize = 16;

const SHARED_LOCK_TIMEOUT_MS: u32 = 100;

fn pack_luid(luid: LUID) -> u64 {
    ((luid.HighPart as u32 as u64) << 32) | luid.LowPart as u64
}

impl Gpu {
    fn shared(api: &Api, want: Option<u64>) -> Option<Arc<Gpu>> {
        let mut state = GPU.lock();
        let mut previous = None;
        if let GpuState::Ready(gpu) = &*state {
            if unsafe { gpu.device.GetDeviceRemovedReason() }.is_err() {
                log::warn!("Media Foundation: the graphics device was lost, making a new one");
                *state = GpuState::Untried;
            } else if want.is_none() || want == Some(gpu.adapter) || want == gpu.asked {
                return Some(gpu.clone());
            } else {
                previous = Some(gpu.clone());
            }
        }
        if let GpuState::Missing = &*state {
            return None;
        }
        match Gpu::new(api, want) {
            Ok(gpu) => {
                let gpu = Arc::new(gpu);
                *state = GpuState::Ready(gpu.clone());
                Some(gpu)
            }
            Err(e) if previous.is_some() => {
                log::info!("Media Foundation: no video device on the display's GPU ({e}), keeping the other one");
                previous
            }
            Err(e) => {
                log::info!("Media Foundation: no Direct3D 11 video device ({e}), decoding without the GPU");
                *state = GpuState::Missing;
                None
            }
        }
    }

    fn refused(e: &windows::core::Error) {
        log::info!("Media Foundation: the decoder can't use the GPU ({e}), decoding without it");
        *GPU.lock() = GpuState::Missing;
    }

    fn adapter(luid: u64) -> Option<IDXGIAdapter> {
        let luid = LUID { LowPart: luid as u32, HighPart: (luid >> 32) as i32 };
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().ok()?;
            factory.EnumAdapterByLuid(luid).ok()
        }
    }

    fn new(api: &Api, want: Option<u64>) -> Result<Gpu> {
        unsafe {
            let adapter = want.and_then(Gpu::adapter);
            let driver = if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                adapter.as_ref(),
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device: ID3D11Device = device.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
            let context = context.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let mut token = 0;
            let mut raw = null_mut();
            (api.create_device_manager)(&mut token, &mut raw).ok()?;
            let manager = IMFDXGIDeviceManager::from_raw(raw);
            manager.ResetDevice(&device, token)?;
            let desc = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()?;
            let name = String::from_utf16_lossy(&desc.Description);
            log::info!("Media Foundation: video device on {}", name.trim_end_matches('\0'));
            Ok(Gpu {
                device,
                context,
                manager,
                adapter: pack_luid(desc.AdapterLuid),
                asked: want,
                pool: Mutex::new(Pool { size: (0, 0), textures: Vec::new() }),
                can_share: AtomicBool::new(true),
            })
        }
    }

    fn share(&self, texture: &ID3D11Texture2D, index: u32, desc: &D3D11_TEXTURE2D_DESC) -> Result<Option<Arc<SharedTexture>>> {
        let shared = {
            let mut pool = self.pool.lock();
            let size = (desc.Width, desc.Height);
            if pool.size != size {
                pool.textures.clear();
                pool.size = size;
            }
            match pool.textures.iter().find(|t| Arc::strong_count(t) == 1) {
                Some(free) => free.clone(),
                None if pool.textures.len() < MAX_SHARED_TEXTURES => {
                    let made = Arc::new(SharedTexture::new(&self.device, size)?);
                    pool.textures.push(made.clone());
                    made
                }
                None => return Ok(None),
            }
        };
        unsafe {
            let locked = (Interface::vtable(&shared.mutex).AcquireSync)(
                Interface::as_raw(&shared.mutex),
                0,
                SHARED_LOCK_TIMEOUT_MS,
            );
            if locked != S_OK {
                return Err(windows::core::Error::new(E_FAIL, format!("shared texture stayed locked ({locked:?})")));
            }
            self.context.CopySubresourceRegion(&shared.texture, 0, 0, 0, 0, texture, index, None);
            shared.mutex.ReleaseSync(0)?;
        }
        Ok(Some(shared))
    }
}

struct Pool {
    size: (u32, u32),
    textures: Vec<Arc<SharedTexture>>,
}

struct SharedTexture {
    id: u64,
    texture: ID3D11Texture2D,
    mutex: IDXGIKeyedMutex,
    handle: HANDLE,
    size: (u32, u32),
}

unsafe impl Send for SharedTexture {}
unsafe impl Sync for SharedTexture {}

static NEXT_SHARED_ID: AtomicU64 = AtomicU64::new(1);

impl SharedTexture {
    fn new(device: &ID3D11Device, (width, height): (u32, u32)) -> Result<SharedTexture> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0) as u32,
        };
        unsafe {
            let mut texture = None;
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture: ID3D11Texture2D = texture.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
            let mutex: IDXGIKeyedMutex = texture.cast()?;
            let access = DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0;
            let handle = texture.cast::<IDXGIResource1>()?.CreateSharedHandle(None, access, PCWSTR::null())?;
            let id = NEXT_SHARED_ID.fetch_add(1, Ordering::Relaxed);
            log::debug!("Media Foundation: shared texture {id}, {width}x{height}");
            Ok(SharedTexture { id, texture, mutex, handle, size: (width, height) })
        }
    }
}

impl Drop for SharedTexture {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

pub struct SharedFrame {
    texture: Arc<SharedTexture>,
    visible: (u32, u32, u32, u32),
    bt709: bool,
}

impl SharedFrame {
    pub fn id(&self) -> u64 {
        self.texture.id
    }

    pub fn handle(&self) -> usize {
        self.texture.handle.0 as usize
    }

    pub fn size(&self) -> (u32, u32) {
        self.texture.size
    }

    pub fn visible(&self) -> (u32, u32, u32, u32) {
        self.visible
    }

    pub fn bt709(&self) -> bool {
        self.bt709
    }
}

#[derive(Clone, Copy, Debug)]
struct Format {
    rows: usize,
    stride: usize,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

impl Format {
    fn of(t: &IMFMediaType) -> Result<Format> {
        unsafe {
            let size = t.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (w, h) = ((size >> 32) as usize, (size & 0xFFFF_FFFF) as usize);
            let stride = t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| (s as i32).unsigned_abs() as usize).unwrap_or(w);
            let mut area = MFVideoArea::default();
            let bytes =
                std::slice::from_raw_parts_mut(&mut area as *mut MFVideoArea as *mut u8, size_of::<MFVideoArea>());
            let visible = t
                .GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, bytes, None)
                .ok()
                .map(|_| {
                    let x = (area.OffsetX.value.max(0) as usize).min(w) & !1;
                    let y = (area.OffsetY.value.max(0) as usize).min(h) & !1;
                    (x, y, (area.Area.cx.max(0) as usize).min(w - x), (area.Area.cy.max(0) as usize).min(h - y))
                })
                .filter(|&(_, _, w, h)| w > 0 && h > 0);
            let (x, y, width, height) = visible.unwrap_or((0, 0, w, h));
            Ok(Format { rows: h, stride: stride.max(w), x, y, width, height })
        }
    }

    fn convert(&self, nv12: &[u8], stride: usize, rows: usize) -> Option<FrameData> {
        let uv_start = stride * rows;
        let y = nv12.get(self.y * stride + self.x..uv_start)?;
        let uv = nv12.get(uv_start + self.y / 2 * stride + self.x..)?;
        nv12_to_bgra(y, stride, uv, stride, self.width, self.height)
    }
}

static LAST_MODE: AtomicU8 = AtomicU8::new(0);

const MODE_GPU: u8 = 1;
const MODE_SOFTWARE: u8 = 2;
const MODE_GPU_SHARED: u8 = 3;

struct Mft {
    api: &'static Api,
    transform: IMFTransform,
    gpu: Option<Arc<Gpu>>,
    gpu_frames: Option<u64>,
    format: Option<Format>,
    provides_samples: bool,
    out_sample: Option<(IMFSample, IMFMediaBuffer, u32)>,
    staging: Option<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC)>,
    last_pts: f64,
}

impl Mft {
    fn new(api: &'static Api, gpu_frames: Option<u64>) -> Result<Mft> {
        unsafe {
            let transform: IMFTransform = CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
            let attributes = transform.GetAttributes()?;
            let gpu = Gpu::shared(api, gpu_frames).filter(|gpu| {
                let aware = attributes.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) != 0;
                aware
                    && attributes.SetUINT32(&CODECAPI_AVDecVideoAcceleration_H264, 1).is_ok()
                    && transform
                        .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gpu.manager.as_raw() as usize)
                        .inspect_err(Gpu::refused)
                        .is_ok()
            });
            let input = api.media_type()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_MixedInterlaceOrProgressive.0 as u32)?;
            transform.SetInputType(0, &input, 0)?;
            let mut mft = Mft {
                api,
                transform,
                gpu,
                gpu_frames,
                format: None,
                provides_samples: false,
                out_sample: None,
                staging: None,
                last_pts: 0.0,
            };
            mft.choose_output()?;
            mft.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(mft)
        }
    }

    fn choose_output(&mut self) -> Result<()> {
        unsafe {
            let mut index = 0;
            loop {
                let t = self.transform.GetOutputAvailableType(0, index)?;
                if t.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                    self.transform.SetOutputType(0, &t, 0)?;
                    break;
                }
                index += 1;
            }
            let format = Format::of(&self.transform.GetOutputCurrentType(0)?)?;
            self.format = Some(format);
            let info = self.transform.GetOutputStreamInfo(0)?;
            let provides = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
            self.provides_samples = info.dwFlags & provides != 0;
            log::debug!(
                "Media Foundation: pictures {format:?}, {} bytes, {}",
                info.cbSize,
                if self.provides_samples { "from the decoder" } else { "into our buffer" }
            );
            if self.provides_samples {
                self.out_sample = None;
            } else if self.out_sample.as_ref().is_none_or(|(_, _, size)| *size != info.cbSize) {
                let sample = self.api.sample()?;
                let buffer = self.api.memory_buffer(info.cbSize)?;
                sample.AddBuffer(&buffer)?;
                self.out_sample = Some((sample, buffer, info.cbSize));
            }
            Ok(())
        }
    }

    fn input(&self, annexb: &[u8], pts: f64) -> Result<IMFSample> {
        unsafe {
            let buffer = self.api.memory_buffer(annexb.len() as u32)?;
            let mut ptr = null_mut();
            buffer.Lock(&mut ptr, None, None)?;
            std::ptr::copy_nonoverlapping(annexb.as_ptr(), ptr, annexb.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(annexb.len() as u32)?;
            let sample = self.api.sample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime((pts * 1e7).round() as i64)?;
            if crate::ts::h264_is_keyframe(annexb) {
                sample.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
            }
            Ok(sample)
        }
    }

    fn decode(&mut self, annexb: &[u8], pts: f64) -> Result<Vec<HwFrame>, String> {
        let sample = self.input(annexb, pts).map_err(|e| format!("input sample: {e}"))?;
        self.last_pts = pts;
        let mut out = Vec::new();
        let mut accepted = unsafe { self.transform.ProcessInput(0, &sample, 0) };
        if accepted.as_ref().is_err_and(|e| e.code() == MF_E_NOTACCEPTING) {
            self.drain(&mut out)?;
            accepted = unsafe { self.transform.ProcessInput(0, &sample, 0) };
        }
        accepted.map_err(|e| format!("ProcessInput: {e}"))?;
        self.drain(&mut out)?;
        Ok(out)
    }

    fn drain(&mut self, out: &mut Vec<HwFrame>) -> Result<(), String> {
        let mut changes = 0;
        loop {
            let ours = match &self.out_sample {
                Some((sample, buffer, _)) => {
                    unsafe { buffer.SetCurrentLength(0) }.map_err(|e| format!("output buffer: {e}"))?;
                    Some(sample.clone())
                }
                None => None,
            };
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(ours),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            let mut status = 0;
            let result = unsafe { self.transform.ProcessOutput(0, &mut buffers, &mut status) };
            let [mut buffer] = buffers;
            let sample = unsafe { ManuallyDrop::take(&mut buffer.pSample) };
            drop(unsafe { ManuallyDrop::take(&mut buffer.pEvents) });
            match result {
                Ok(()) => {
                    changes = 0;
                    if buffer.dwStatus & MFT_OUTPUT_DATA_BUFFER_FORMAT_CHANGE.0 as u32 != 0 {
                        let current = unsafe { self.transform.GetOutputCurrentType(0) };
                        self.format = Some(current.and_then(|t| Format::of(&t)).map_err(|e| format!("new format: {e}"))?);
                    }
                    if buffer.dwStatus & MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE.0 as u32 != 0 {
                        continue;
                    }
                    if let Some(sample) = sample {
                        out.push(self.picture(&sample)?);
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE && changes < 2 => {
                    changes += 1;
                    self.choose_output().map_err(|e| format!("output type after a stream change: {e}"))?;
                }
                Err(e) => return Err(format!("ProcessOutput: {e}")),
            }
        }
    }

    fn picture(&mut self, sample: &IMFSample) -> Result<HwFrame, String> {
        let format = self.format.ok_or("no output format")?;
        let pts = unsafe { sample.GetSampleTime() }.map(|t| t as f64 / 1e7).unwrap_or(self.last_pts);
        let buffer = unsafe { sample.GetBufferByIndex(0) }.map_err(|e| format!("output buffer: {e}"))?;
        let (data, mode) = match buffer.cast::<IMFDXGIBuffer>().ok() {
            Some(dxgi) => self.from_texture(&dxgi, &format),
            None => Self::from_memory(&buffer, &format).map(|data| (data, Some(MODE_SOFTWARE))),
        }
        .map_err(|e| format!("reading the picture: {e}"))?;
        let data = data.ok_or("picture conversion failed")?;
        if let Some(mode) = mode {
            let before = LAST_MODE.swap(mode, Ordering::Relaxed);
            if before != mode {
                match mode {
                    MODE_SOFTWARE => log::info!("Media Foundation: decoding in software (no DXVA for this video)"),
                    MODE_GPU_SHARED => log::info!("Media Foundation: decoding on the GPU (DXVA), pictures stay there"),
                    _ => log::info!("Media Foundation: decoding on the GPU (DXVA), pictures are copied"),
                }
            }
        }
        Ok(HwFrame { pts, width: format.width as u32, height: format.height as u32, data })
    }

    fn from_texture(&mut self, dxgi: &IMFDXGIBuffer, format: &Format) -> Result<(Option<FrameData>, Option<u8>)> {
        let gpu = self.gpu.clone().ok_or_else(|| windows::core::Error::from(E_FAIL))?;
        unsafe {
            let mut raw = null_mut();
            dxgi.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
            let texture = ID3D11Texture2D::from_raw(raw);
            let index = dxgi.GetSubresourceIndex()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            if desc.Format != DXGI_FORMAT_NV12 {
                return Err(windows::core::Error::new(E_FAIL, format!("pictures in {:?}, not NV12", desc.Format)));
            }
            let visible = (format.x as u32, format.y as u32, format.width as u32, format.height as u32);
            let inside = visible.0 + visible.2 <= desc.Width && visible.1 + visible.3 <= desc.Height;
            let mut mode = Some(MODE_GPU);
            if inside && self.gpu_frames == Some(gpu.adapter) && gpu.can_share.load(Ordering::Relaxed) {
                match gpu.share(&texture, index, &desc) {
                    Ok(Some(shared)) => {
                        let frame = SharedFrame { texture: shared, visible, bt709: format.height >= 720 };
                        return Ok((Some(FrameData::Surface(frame)), Some(MODE_GPU_SHARED)));
                    }
                    Ok(None) => {
                        log::debug!("Media Foundation: every shared texture is in use, copying this picture");
                        mode = None;
                    }
                    Err(e) => {
                        log::warn!("Media Foundation: can't hand pictures to the display on the GPU ({e}), copying them");
                        gpu.can_share.store(false, Ordering::Relaxed);
                    }
                }
            }
            let fits = |d: &D3D11_TEXTURE2D_DESC| d.Width == desc.Width && d.Height == desc.Height;
            if self.staging.as_ref().is_none_or(|(_, d)| !fits(d)) {
                let staging_desc = D3D11_TEXTURE2D_DESC {
                    Width: desc.Width,
                    Height: desc.Height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_NV12,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut staging = None;
                gpu.device.CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
                let staging = staging.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
                self.staging = Some((staging, staging_desc));
            }
            let Some((staging, _)) = &self.staging else { unreachable!() };
            gpu.context.CopySubresourceRegion(staging, 0, 0, 0, 0, &texture, index, None);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let stride = mapped.RowPitch as usize;
            let rows = desc.Height as usize;
            let nv12 = std::slice::from_raw_parts(mapped.pData as *const u8, stride * (rows + rows / 2));
            let data = format.convert(nv12, stride, rows);
            gpu.context.Unmap(staging, 0);
            Ok((data, mode))
        }
    }

    fn from_memory(buffer: &IMFMediaBuffer, format: &Format) -> Result<Option<FrameData>> {
        unsafe {
            let mut ptr = null_mut();
            let mut len = 0;
            buffer.Lock(&mut ptr, None, Some(&mut len))?;
            let nv12 = std::slice::from_raw_parts(ptr as *const u8, len as usize);
            let data = format.convert(nv12, format.stride, format.rows);
            buffer.Unlock()?;
            Ok(data)
        }
    }

    fn lost_gpu(&self) -> bool {
        self.gpu.as_ref().is_some_and(|gpu| unsafe { gpu.device.GetDeviceRemovedReason() }.is_err())
    }
}

pub struct MfDecoder {
    mft: Option<Mft>,
    failed: Option<String>,
    produced: bool,
    gpu_frames: Option<u64>,
}

unsafe impl Send for MfDecoder {}

fn has_sps(annexb: &[u8]) -> bool {
    annexb.windows(4).any(|w| w[0] == 0 && w[1] == 0 && w[2] == 1 && w[3] & 0x1F == 7)
}

impl HwDecoder for MfDecoder {
    const AVAILABLE: bool = true;
    const NAME: &'static str = "Media Foundation";

    fn new() -> Self {
        MfDecoder { mft: None, failed: None, produced: false, gpu_frames: None }
    }

    fn usable() -> bool {
        static USABLE: LazyLock<bool> = LazyLock::new(|| {
            COM.with(|_| ());
            if API.is_none() {
                return false;
            }
            let decoder: Result<IMFTransform> =
                unsafe { CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER) };
            decoder
                .inspect_err(|e| log::warn!("Windows has no H.264 decoder ({e}); decoding with openh264"))
                .is_ok()
        });
        *USABLE
    }

    fn is_ready(&self) -> bool {
        self.produced
    }

    fn describe(&self) -> &'static str {
        match LAST_MODE.load(Ordering::Relaxed) {
            MODE_GPU_SHARED => "Media Foundation (GPU, zero-copy)",
            MODE_GPU => "Media Foundation (GPU)",
            _ => "Media Foundation (software)",
        }
    }

    fn set_gpu_frames(&mut self, device: Option<u64>) {
        self.gpu_frames = device;
        if let Some(mft) = self.mft.as_mut() {
            mft.gpu_frames = device;
        }
    }

    fn decode(&mut self, annexb: &[u8], pts: f64) -> Result<Vec<HwFrame>, String> {
        if self.mft.is_none() {
            if !has_sps(annexb) {
                return match &self.failed {
                    Some(e) => Err(e.clone()),
                    None => Ok(Vec::new()),
                };
            }
            COM.with(|_| ());
            let api = API.as_ref().ok_or("Media Foundation is missing")?;
            match Mft::new(api, self.gpu_frames) {
                Ok(mft) => {
                    self.mft = Some(mft);
                    self.failed = None;
                }
                Err(e) => {
                    let e = format!("can't set up the H.264 decoder: {e}");
                    self.failed = Some(e.clone());
                    return Err(e);
                }
            }
        }
        let Some(mft) = self.mft.as_mut() else { unreachable!() };
        match mft.decode(annexb, pts) {
            Ok(frames) => {
                self.produced |= !frames.is_empty();
                Ok(frames)
            }
            Err(e) => {
                if mft.lost_gpu() {
                    self.mft = None;
                }
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ts::{self, TsDemuxer};

    const CLIP: &[u8] = include_bytes!("../testdata/quality-switch.ts");

    fn centre(f: &HwFrame) -> [u8; 3] {
        let FrameData::Bgra { buffer_width, bgra, .. } = &f.data else { panic!("a picture wasn't copied") };
        let i = ((f.height / 2 * buffer_width + f.width / 2) * 4) as usize;
        [bgra[i], bgra[i + 1], bgra[i + 2]]
    }

    fn bt601(y: f64, cb: f64, cr: f64) -> [u8; 3] {
        let l = 1.164 * (y - 16.0);
        let px = |v: f64| v.round().clamp(0.0, 255.0) as u8;
        [
            px(l + 2.018 * (cb - 128.0)),
            px(l - 0.391 * (cb - 128.0) - 0.813 * (cr - 128.0)),
            px(l + 1.596 * (cr - 128.0)),
        ]
    }

    #[test]
    fn decodes_through_a_quality_switch() {
        let pes = TsDemuxer::new().demux(CLIP);
        let units = ts::video_access_units(&pes);
        assert_eq!(units.len(), 120);
        assert!(MfDecoder::usable(), "no H.264 decoder in this Windows");
        let _ = env_logger::builder().is_test(true).filter_level(log::LevelFilter::Debug).try_init();
        let mut decoder = MfDecoder::new();
        let mut inputs = Vec::new();
        let mut frames = Vec::new();
        for (raw, data) in &units {
            let pts = raw.expect("every access unit has a timestamp") as f64 / 90_000.0;
            inputs.push(pts);
            frames.extend(decoder.decode(data, pts).expect("decoding failed"));
        }
        assert!(decoder.is_ready());
        let mode = if LAST_MODE.load(Ordering::Relaxed) == 1 { "the GPU" } else { "software" };
        eprintln!("decoded {} of {} pictures on {mode}", frames.len(), units.len());

        for pair in frames.windows(2) {
            assert!(pair[0].pts < pair[1].pts, "{} came before {}", pair[0].pts, pair[1].pts);
        }
        for f in &frames {
            assert!(inputs.iter().any(|p| (p - f.pts).abs() < 1e-4), "unknown time {}", f.pts);
        }

        let (first, second): (Vec<&HwFrame>, Vec<&HwFrame>) = frames.iter().partition(|f| f.pts < 4.0);
        assert_eq!(first.len(), 60);
        assert!(second.len() >= 40, "only {} pictures after the switch", second.len());
        let mut wrong = Vec::new();
        for (part, size, (cb, cr)) in [(&first, (320, 240), (110.0, 150.0)), (&second, (160, 120), (150.0, 110.0))] {
            let start = inputs.iter().copied().filter(|&p| (p < 4.0) == (size.0 == 320)).fold(f64::INFINITY, f64::min);
            for f in part {
                assert_eq!((f.width, f.height), size);
                let n = ((f.pts - start) * 30.0).round();
                let want = bt601(60.0 + 2.0 * n, cb, cr);
                let got = centre(f);
                if want.iter().zip(got).any(|(w, g)| w.abs_diff(g) > 6) {
                    wrong.push(format!("{}x{} picture {n}: {got:?}, not {want:?}", size.0, size.1));
                }
            }
        }
        assert!(wrong.is_empty(), "{} wrong pictures:\n{}", wrong.len(), wrong.join("\n"));
        for f in &frames {
            let FrameData::Bgra { buffer_width, buffer_height, bgra } = &f.data else { panic!("a picture wasn't copied") };
            assert!(*buffer_width as usize >= crate::video::MIN_TEXTURE_SIZE);
            assert!(*buffer_height as usize >= crate::video::MIN_TEXTURE_SIZE);
            assert_eq!(bgra.len(), (*buffer_width * *buffer_height * 4) as usize);
        }
    }

    #[test]
    fn nothing_is_set_up_before_a_keyframe() {
        let mut decoder = MfDecoder::new();
        let units = ts::video_access_units(&TsDemuxer::new().demux(CLIP));
        let (_, delta) = units.iter().find(|(_, d)| !has_sps(d)).unwrap();
        assert!(decoder.decode(delta, 0.0).unwrap().is_empty());
        assert!(decoder.mft.is_none());
    }
}
