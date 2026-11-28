use crate::video::FrameData;

pub struct HwFrame {
    pub pts: f64,
    pub width: u32,
    pub height: u32,
    pub data: FrameData,
}

pub trait HwDecoder: Send + Sized {
    const AVAILABLE: bool;
    const NAME: &'static str;
    fn new() -> Self;
    fn usable() -> bool {
        true
    }
    fn is_ready(&self) -> bool;
    fn decode(&mut self, annexb: &[u8], pts: f64) -> Result<Vec<HwFrame>, String>;
    fn describe(&self) -> &'static str;
    fn set_gpu_frames(&mut self, _device: Option<u64>) {}
}

#[cfg(target_os = "macos")]
pub type Platform = VideoToolbox;

#[cfg(target_os = "windows")]
pub type Platform = crate::mf::MfDecoder;

#[cfg(target_os = "linux")]
pub type Platform = crate::vaapi::Vaapi;

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub type Platform = Software;

#[cfg(target_os = "macos")]
pub struct VideoToolbox(crate::vt::VtDecoder);

#[cfg(target_os = "macos")]
impl HwDecoder for VideoToolbox {
    const AVAILABLE: bool = true;
    const NAME: &'static str = "VideoToolbox";

    fn new() -> Self {
        Self(crate::vt::VtDecoder::new())
    }

    fn is_ready(&self) -> bool {
        self.0.is_ready()
    }

    fn decode(&mut self, annexb: &[u8], pts: f64) -> Result<Vec<HwFrame>, String> {
        Ok(self
            .0
            .decode(annexb, pts)?
            .into_iter()
            .map(|(pts, pb)| {
                let (width, height) = crate::vt::VtDecoder::dimensions(&pb);
                HwFrame { pts, width, height, data: FrameData::Surface(pb) }
            })
            .collect())
    }

    fn describe(&self) -> &'static str {
        "VideoToolbox (GPU)"
    }
}

#[allow(dead_code)]
pub struct Software;

impl HwDecoder for Software {
    const AVAILABLE: bool = false;
    const NAME: &'static str = "no hardware decoder";

    fn new() -> Self {
        Software
    }

    fn is_ready(&self) -> bool {
        false
    }

    fn decode(&mut self, _: &[u8], _: f64) -> Result<Vec<HwFrame>, String> {
        Err("no hardware decoder on this platform".into())
    }

    fn describe(&self) -> &'static str {
        Self::NAME
    }
}
