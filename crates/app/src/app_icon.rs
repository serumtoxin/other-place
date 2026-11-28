use std::sync::Arc;

const TOPBAR: &[u8] = include_bytes!("../assets/icon/topbar/frog.png");
const DOCK: &[u8] = include_bytes!("../assets/icon/dock/frog.png");
const MENU_BAR: &[u8] = include_bytes!("../assets/icon/menubar/mark.png");

pub fn size(height: f32, _max_height: f32) -> gpui::Size<gpui::Pixels> {
    let (w, h) = (be_u32(&TOPBAR[16..20]) as f32, be_u32(&TOPBAR[20..24]) as f32);
    gpui::size(gpui::px(height * w / h), gpui::px(height))
}

fn be_u32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

pub fn image() -> Arc<gpui::Image> {
    thread_local! {
        static IMAGE: Arc<gpui::Image> = Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, TOPBAR.to_vec()));
    }
    IMAGE.with(|i| i.clone())
}

pub fn dock_png() -> &'static [u8] {
    DOCK
}

pub fn menu_bar_png() -> &'static [u8] {
    MENU_BAR
}
