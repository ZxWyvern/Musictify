//! Runtime window/taskbar icon built from the bundled Rustune logo PNG.

use iced::window::Icon;

const LOGO_PNG: &[u8] = include_bytes!("../assets/rustune-logo.png");

/// Decodes the bundled square RGBA logo for the Iced window icon, which
/// Windows shows on the taskbar and in Alt+Tab.
pub fn taskbar_icon() -> Option<Icon> {
    decode_icon(LOGO_PNG)
}

fn decode_icon(bytes: &[u8]) -> Option<Icon> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0u8; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut buffer).ok()?;
    let pixels = &buffer[..frame.buffer_size()];

    let mut rgba = Vec::with_capacity((frame.width * frame.height * 4) as usize);
    match frame.color_type {
        png::ColorType::Rgba => rgba.extend_from_slice(pixels),
        png::ColorType::Rgb => {
            for pixel in pixels.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], u8::MAX]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for pixel in pixels.as_chunks::<2>().0 {
                rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
            }
        }
        png::ColorType::Grayscale => {
            for &gray in pixels {
                rgba.extend_from_slice(&[gray, gray, gray, u8::MAX]);
            }
        }
        png::ColorType::Indexed => return None,
    }

    iced::window::icon::from_rgba(rgba, frame.width, frame.height).ok()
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
