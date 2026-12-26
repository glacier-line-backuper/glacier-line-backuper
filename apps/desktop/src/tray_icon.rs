use tauri::image::Image;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayBadgeColor {
    Green, // LoggedIn & active
    Blue,  // Syncing / Provisioning
    Amber, // Paused / WaitingForQr / WaitingForPin / SessionExpired / Stopped
    Red,   // Error
}

/// Edge length of the rendered icon. The menu bar / system tray scales it down, so this is large
/// enough to stay sharp on high-density displays.
const SIZE: usize = 64;
/// Samples per pixel edge for anti-aliasing.
const SUPERSAMPLE: usize = 4;

// The app icon (`icons/icon.png`): a blue disc with a vertical gradient and a white diamond.
const DISC_RADIUS: f32 = 31.0;
const DISC_TOP_RGB: [f32; 3] = [52.0, 183.0, 245.0];
const DISC_BOTTOM_RGB: [f32; 3] = [17.0, 121.0, 212.0];
const DIAMOND_HALF_DIAGONAL: f32 = 13.85;

// Status dot in the bottom-right corner, with a dark ring so it reads on light and dark bars.
const DOT_CENTER: f32 = 50.0;
const DOT_RADIUS: f32 = 10.8;
const DOT_RING_RADIUS: f32 = 13.6;
const DOT_RING_RGB: [f32; 3] = [15.0, 23.0, 42.0];

/// Colour of the icon at a point, or `None` where it is transparent.
fn sample(x: f32, y: f32, dot_rgb: [f32; 3]) -> Option<[f32; 3]> {
    let center = SIZE as f32 / 2.0;
    let dot_distance = ((x - DOT_CENTER).powi(2) + (y - DOT_CENTER).powi(2)).sqrt();
    if dot_distance <= DOT_RADIUS {
        return Some(dot_rgb);
    }
    if dot_distance <= DOT_RING_RADIUS {
        return Some(DOT_RING_RGB);
    }
    let (dx, dy) = (x - center, y - center);
    if (dx * dx + dy * dy).sqrt() > DISC_RADIUS {
        return None;
    }
    if dx.abs() + dy.abs() <= DIAMOND_HALF_DIAGONAL {
        return Some([255.0; 3]);
    }
    let t = ((dy + DISC_RADIUS) / (2.0 * DISC_RADIUS)).clamp(0.0, 1.0);
    Some(std::array::from_fn(|i| {
        DISC_TOP_RGB[i] + (DISC_BOTTOM_RGB[i] - DISC_TOP_RGB[i]) * t
    }))
}

fn render_rgba(badge: TrayBadgeColor) -> Vec<u8> {
    let dot_rgb: [f32; 3] = match badge {
        TrayBadgeColor::Green => [34.0, 197.0, 94.0], // #22c55e
        TrayBadgeColor::Blue => [56.0, 189.0, 248.0], // #38bdf8
        TrayBadgeColor::Amber => [245.0, 158.0, 11.0], // #f59e0b
        TrayBadgeColor::Red => [239.0, 68.0, 68.0],   // #ef4444
    };
    let samples = (SUPERSAMPLE * SUPERSAMPLE) as f32;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    for (i, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (px, py) = (i % SIZE, i / SIZE);
        let mut sum = [0.0f32; 3];
        let mut covered = 0.0f32;
        for sy in 0..SUPERSAMPLE {
            for sx in 0..SUPERSAMPLE {
                let x = px as f32 + (sx as f32 + 0.5) / SUPERSAMPLE as f32;
                let y = py as f32 + (sy as f32 + 0.5) / SUPERSAMPLE as f32;
                if let Some(rgb) = sample(x, y, dot_rgb) {
                    covered += 1.0;
                    for (total, channel) in sum.iter_mut().zip(rgb) {
                        *total += channel;
                    }
                }
            }
        }
        if covered > 0.0 {
            for (out, total) in pixel.iter_mut().zip(sum) {
                *out = (total / covered).round() as u8;
            }
            pixel[3] = (covered / samples * 255.0).round() as u8;
        }
    }
    rgba
}

/// Render the menu bar / system tray icon: the app icon with a coloured status dot.
pub fn build_tray_status_icon(badge: TrayBadgeColor) -> Image<'static> {
    Image::new_owned(render_rgba(badge), SIZE as u32, SIZE as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(rgba: &[u8], x: usize, y: usize) -> [u8; 4] {
        let i = (y * SIZE + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    #[test]
    fn tray_icon_matches_the_app_icon_and_carries_the_status_dot() {
        let rgba = render_rgba(TrayBadgeColor::Green);
        assert_eq!(rgba.len(), SIZE * SIZE * 4);
        // White diamond in the middle of a blue disc that is lighter at the top.
        assert_eq!(pixel(&rgba, 32, 32), [255, 255, 255, 255]);
        let (top, bottom) = (pixel(&rgba, 32, 4), pixel(&rgba, 14, 52));
        assert_eq!((top[3], bottom[3]), (255, 255));
        assert!(top[2] > top[0] && top[1] > bottom[1]);
        // Transparent outside the disc, status dot in the bottom-right corner.
        assert_eq!(pixel(&rgba, 1, 1)[3], 0);
        assert_eq!(pixel(&rgba, 50, 50), [34, 197, 94, 255]);
        assert_eq!(
            pixel(&render_rgba(TrayBadgeColor::Red), 50, 50),
            [239, 68, 68, 255]
        );
    }
}
