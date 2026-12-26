use image::imageops::FilterType;
use tray_icon::Icon;

const RAW_ICON: &[u8] = include_bytes!("../../assets/icon.png");
const TRAY_SIZE: u32 = 32;

pub struct TrayIcons {
    pub active: Icon,
    pub inactive: Icon,
}

impl TrayIcons {
    pub fn load() -> Result<Self, String> {
        let img = image::load_from_memory_with_format(RAW_ICON, image::ImageFormat::Png)
            .map_err(|e| format!("failed to decode embedded icon: {e}"))?;
        let resized = img
            .resize_exact(TRAY_SIZE, TRAY_SIZE, FilterType::Lanczos3)
            .to_rgba8();

        let active_rgba = resized.clone().into_raw();
        let active = Icon::from_rgba(active_rgba, TRAY_SIZE, TRAY_SIZE)
            .map_err(|e| format!("failed to create active tray icon: {e}"))?;

        let mut inactive_rgba = resized.into_raw();
        for pixel in inactive_rgba.as_chunks_mut::<4>().0 {
            let luma =
                ((u16::from(pixel[0]) * 30 + u16::from(pixel[1]) * 59 + u16::from(pixel[2]) * 11)
                    / 100) as u8;
            pixel[0] = luma;
            pixel[1] = luma;
            pixel[2] = luma;
            pixel[3] = (u16::from(pixel[3]) * 65 / 100) as u8;
        }
        let inactive = Icon::from_rgba(inactive_rgba, TRAY_SIZE, TRAY_SIZE)
            .map_err(|e| format!("failed to create inactive tray icon: {e}"))?;

        Ok(Self { active, inactive })
    }
}
