//! Runtime window/taskbar icon built from the bundled Rustune logo PNG.

use iced::window::Icon;

const LOGO_PNG: &[u8] = include_bytes!("../assets/rustune-logo.png");

/// Decodes the bundled square RGBA logo for the Iced window icon, which
/// Windows shows on the taskbar and in Alt+Tab.
pub fn taskbar_icon() -> Option<Icon> {
    decode_icon(LOGO_PNG)
}

fn decode_icon(bytes: &[u8]) -> Option<Icon> {
    let (rgba, width, height) = crate::theme::decode_png_rgba(bytes, 1024, 16 * 1024 * 1024)?;
    iced::window::icon::from_rgba(rgba, width, height).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_logo_decodes_to_square_rgba_icon() {
        let icon = taskbar_icon().expect("bundled logo should decode");
        let (rgba, size) = icon.into_raw();
        assert_eq!(size.width, 256);
        assert_eq!(size.height, 256);
        assert_eq!(rgba.len(), 256 * 256 * 4);
        assert!(rgba.iter().skip(3).step_by(4).any(|&alpha| alpha > 0));
    }
}
