use tauri::image::Image;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayBadgeColor {
    Green, // LoggedIn & active
    Blue,  // Syncing / Provisioning
    Amber, // Paused / WaitingForQr / WaitingForPin / SessionExpired / Stopped
    Red,   // Error
}

/// Render a crisp 32x32 RGBA tray icon (ice-blue Glacier crystal tile + colored status dot).
pub fn build_tray_status_icon(badge: TrayBadgeColor) -> Image<'static> {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    let dot_rgb: [u8; 3] = match badge {
        TrayBadgeColor::Green => [34, 197, 94],  // #22c55e
        TrayBadgeColor::Blue => [56, 189, 248],  // #38bdf8
        TrayBadgeColor::Amber => [245, 158, 11], // #f59e0b
        TrayBadgeColor::Red => [239, 68, 68],    // #ef4444
    };

    for y in 0..size {
        for x in 0..size {
            let idx = (y * size + x) * 4;
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;

            // Status indicator dot in bottom-right corner (center 24.5, 24.5, radius 6.2)
            let dx_dot = fx - 24.5;
            let dy_dot = fy - 24.5;
            let dist_dot = (dx_dot * dx_dot + dy_dot * dy_dot).sqrt();
            if dist_dot <= 5.4 {
                rgba[idx] = dot_rgb[0];
                rgba[idx + 1] = dot_rgb[1];
                rgba[idx + 2] = dot_rgb[2];
                rgba[idx + 3] = 255;
                continue;
            } else if dist_dot <= 6.8 {
                // Dark halo border around status dot for legibility on both light & dark menu bars
                rgba[idx] = 15;
                rgba[idx + 1] = 23;
                rgba[idx + 2] = 42;
                rgba[idx + 3] = 240;
                continue;
            }

            // Rounded square Glacier tile (4..27, corner radius 6)
            let cx = fx.clamp(9.0, 22.0);
            let cy = fy.clamp(9.0, 22.0);
            let dist_box = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            if dist_box <= 6.0 {
                // Crisp snowflake cross / diamond inside the Glacier tile
                let gx = (fx - 15.5).abs();
                let gy = (fy - 15.5).abs();
                let on_snowflake = (gx <= 1.2 && gy <= 6.5)
                    || (gy <= 1.2 && gx <= 6.5)
                    || ((gx - gy).abs() <= 1.15 && gx <= 4.6);
                if on_snowflake {
                    rgba[idx] = 255;
                    rgba[idx + 1] = 255;
                    rgba[idx + 2] = 255;
                    rgba[idx + 3] = 255;
                } else {
                    rgba[idx] = 14;
                    rgba[idx + 1] = 116;
                    rgba[idx + 2] = 144;
                    rgba[idx + 3] = 235;
                }
            }
        }
    }

    Image::new_owned(rgba, size as u32, size as u32)
}
