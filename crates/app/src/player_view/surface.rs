use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, Corners, Element, ElementId, GlobalElementId, LayoutId, Pixels,
    RenderImage, Style, WeakEntity, Window, point, px, relative, size,
};
use player::Player;

use super::PlayerView;

pub(super) enum FrameImage {
    Atlas { image: Arc<RenderImage>, buffer: (u32, u32) },
    #[cfg(target_os = "macos")]
    Surface(objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>),
    #[cfg(target_os = "windows")]
    D3d11(gpui::SharedNv12Texture),
    #[cfg(target_os = "linux")]
    Dmabuf(gpui::DmabufNv12),
}

pub(super) struct CurrentFrame {
    pub(super) image: FrameImage,
    pub(super) visible: (u32, u32),
}

pub(super) struct VideoSurface {
    pub(super) frame: Option<(FrameImage, (u32, u32))>,
    pub(super) bars: gpui::Hsla,
}

impl PlayerView {
    pub(super) fn schedule_redraw(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.player.next_frame_in().is_none() {
            if let Some((_, running)) = self.watching_refresh.take() {
                running.set(false);
            }
            self.wake = Some(cx.spawn(async move |this: WeakEntity<PlayerView>, cx| {
                cx.background_executor().timer(Duration::from_millis(10)).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            }));
            return;
        }
        self.wake = None;
        let here = window.window_handle();
        if let Some((on, running)) = &self.watching_refresh {
            if *on == here && running.get() {
                return;
            }
            running.set(false);
        }
        fn at_next_refresh(window: &Window, player: Arc<Player>, watching: Rc<Cell<bool>>, view: gpui::EntityId) {
            window.on_next_frame(move |window, cx| {
                if !watching.get() {
                    return;
                }
                player.displaying();
                match player.next_frame_in() {
                    Some(d) if d > Duration::from_millis(4) => at_next_refresh(window, player, watching, view),
                    _ => {
                        watching.set(false);
                        cx.notify(view);
                    }
                }
            });
        }
        let running = Rc::new(Cell::new(true));
        self.watching_refresh = Some((here, running.clone()));
        at_next_refresh(window, self.player.clone(), running, cx.entity_id());
    }

    pub(super) fn pull_frame(&mut self, window: &mut Window) {
        self.player.set_gpu_frames(if window.gpu_frames_failed() { None } else { window.gpu_frame_device() });
        if let Some(f) = self.player.poll_frame() {
            self.presented += 1;
            let image = match f.data {
                player::FrameData::Bgra { buffer_width, buffer_height, bgra } => {
                    let Some(buf) = image::RgbaImage::from_raw(buffer_width, buffer_height, bgra) else { return };
                    FrameImage::Atlas {
                        image: Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(buf)])),
                        buffer: (buffer_width, buffer_height),
                    }
                }
                #[cfg(target_os = "macos")]
                player::FrameData::Surface(pb) => {
                    use core_foundation::base::TCFType;
                    let raw = pb.0.as_concrete_TypeRef();
                    let ptr = std::ptr::NonNull::new(raw.cast::<objc2_core_video::CVPixelBuffer>())
                        .expect("valid CVPixelBuffer");
                    // SAFETY: `pb.0` owns one +1 CoreFoundation retain; forgetting it
                    // transfers ownership directly to `CFRetained`.
                    std::mem::forget(pb);
                    FrameImage::Surface(unsafe { objc2_core_foundation::CFRetained::from_raw(ptr) })
                }
                #[cfg(target_os = "windows")]
                player::FrameData::Surface(frame) => FrameImage::D3d11(gpui::SharedNv12Texture {
                    id: frame.id(),
                    handle: frame.handle(),
                    size: frame.size(),
                    visible: frame.visible(),
                    bt709: frame.bt709(),
                    owner: Arc::new(frame),
                }),
                #[cfg(target_os = "linux")]
                player::FrameData::Surface(frame) => {
                    let d = &frame.dmabuf;
                    let plane = |i: usize| gpui::DmabufNv12Plane {
                        fd: std::os::fd::AsRawFd::as_raw_fd(&d.fd(i)),
                        offset: d.planes[i].offset,
                        pitch: d.planes[i].pitch,
                        modifier: d.planes[i].modifier,
                    };
                    let [x, y, w, h] = frame.crop;
                    FrameImage::Dmabuf(gpui::DmabufNv12 {
                        id: d.id,
                        size: (d.width, d.height),
                        visible: (x, y, w, h),
                        planes: [plane(0), plane(1)],
                        bt709: frame.bt709,
                        owner: frame.dmabuf.clone(),
                    })
                }
            };
            if let Some(old) = self.frame.replace(CurrentFrame { image, visible: (f.width, f.height) }) {
                if let FrameImage::Atlas { image, .. } = old.image {
                    self.retired.push_back(image);
                }
            }
        }
        while self.retired.len() > 1 {
            if let Some(old) = self.retired.pop_front() {
                window.drop_image(old).ok();
            }
        }
    }

    /// The current video frame: its width over its height, and a painter that stretches it over the given bounds.
    #[allow(clippy::type_complexity)]
    pub fn current_frame(&self) -> Option<(f32, Rc<dyn Fn(Bounds<Pixels>, &mut Window)>)> {
        let (image, (vw, vh)) = self.video_surface(false, gpui::transparent_black()).frame?;
        if vw == 0 || vh == 0 {
            return None;
        }
        let paint = move |bounds: Bounds<Pixels>, window: &mut Window| match &image {
            FrameImage::Atlas { image, buffer } => {
                let full = size(bounds.size.width * (buffer.0 as f32 / vw as f32), bounds.size.height * (buffer.1 as f32 / vh as f32));
                window.paint_image(bounds, Bounds::new(bounds.origin, full), Corners::default(), image.clone(), 0, false).ok();
            }
            #[cfg(target_os = "macos")]
            FrameImage::Surface(pb) => window.paint_surface(bounds, pb.clone()),
            #[cfg(target_os = "windows")]
            FrameImage::D3d11(texture) => window.paint_surface(bounds, texture.clone()),
            #[cfg(target_os = "linux")]
            FrameImage::Dmabuf(dmabuf) => window.paint_surface(bounds, dmabuf.clone()),
        };
        Some((vw as f32 / vh as f32, Rc::new(paint)))
    }

    pub(super) fn video_surface(&self, audio_only: bool, bars: gpui::Hsla) -> VideoSurface {
        VideoSurface {
            bars,
            frame: self.frame.as_ref().filter(|_| !audio_only).map(|f| {
                let image = match &f.image {
                    FrameImage::Atlas { image, buffer } => FrameImage::Atlas { image: image.clone(), buffer: *buffer },
                    #[cfg(target_os = "macos")]
                    FrameImage::Surface(pb) => FrameImage::Surface(pb.clone()),
                    #[cfg(target_os = "windows")]
                    FrameImage::D3d11(texture) => FrameImage::D3d11(texture.clone()),
                    #[cfg(target_os = "linux")]
                    FrameImage::Dmabuf(dmabuf) => FrameImage::Dmabuf(dmabuf.clone()),
                };
                (image, f.visible)
            }),
        }
    }
}

impl Element for VideoSurface {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        let Some((image, (vw, vh))) = self.frame.take() else { return };
        if vw == 0 || vh == 0 {
            return;
        }
        let aspect = vw as f32 / vh as f32;
        let (bwid, bhei) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let (w, h) = if bwid / bhei > aspect { (bhei * aspect, bhei) } else { (bwid, bwid / aspect) };
        let origin = point(
            bounds.origin.x + px((bwid - w) / 2.0),
            bounds.origin.y + px((bhei - h) / 2.0),
        );
        let visible = Bounds::new(origin, size(px(w), px(h)));
        window.paint_quad(gpui::fill(bounds, self.bars));
        match image {
            FrameImage::Atlas { image, buffer: (bw, bh) } => {
                let full = Bounds::new(origin, size(px(w * bw as f32 / vw as f32), px(h * bh as f32 / vh as f32)));
                window.paint_image(visible, full, Corners::default(), image, 0, false).ok();
            }
            #[cfg(target_os = "macos")]
            FrameImage::Surface(pb) => window.paint_surface(visible, pb),
            #[cfg(target_os = "windows")]
            FrameImage::D3d11(texture) => window.paint_surface(visible, texture),
            #[cfg(target_os = "linux")]
            FrameImage::Dmabuf(dmabuf) => window.paint_surface(visible, dmabuf),
        }
    }
}
