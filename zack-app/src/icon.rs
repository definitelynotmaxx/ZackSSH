//! Application icon shared by the window chrome and the system tray.
//!
//! The icon is rasterized at startup with signed-distance shapes, so no image
//! format decoder or embedded PNG is needed.

/// The window icon (64 px).
pub fn window_icon() -> eframe::egui::IconData {
    const SIZE: usize = 64;
    eframe::egui::IconData { rgba: rgba(SIZE), width: SIZE as u32, height: SIZE as u32 }
}

/// Raw RGBA pixels for a square app icon of `size` pixels.
pub fn rgba(size: usize) -> Vec<u8> {
    const ACCENT: [f32; 3] = [0x7a as f32, 0xa2 as f32, 0xf7 as f32];
    const GLYPH: [f32; 3] = [0x12 as f32, 0x15 as f32, 0x20 as f32];
    let size = size.max(1);
    let scale = 64.0 / size as f32;
    let mut rgba = vec![0u8; size * size * 4];
    for (y, row) in rgba.chunks_exact_mut(size * 4).enumerate() {
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let px = (x as f32 + 0.5) * scale;
            let py = (y as f32 + 0.5) * scale;
            let tile = rounded_rect_coverage(px, py, 32.0, 32.0, 28.0, 14.0);
            let prompt = [
                capsule_coverage(px, py, 20.0, 22.0, 31.0, 32.0, 3.0),
                capsule_coverage(px, py, 31.0, 32.0, 20.0, 42.0, 3.0),
                capsule_coverage(px, py, 35.0, 42.0, 45.0, 42.0, 3.0),
            ]
            .into_iter()
            .fold(0.0f32, f32::max)
            .min(tile);
            let mut rgb = [0u8; 3];
            for (channel, slot) in rgb.iter_mut().enumerate() {
                *slot =
                    (ACCENT[channel] + (GLYPH[channel] - ACCENT[channel]) * prompt).round() as u8;
            }
            pixel[0] = rgb[0];
            pixel[1] = rgb[1];
            pixel[2] = rgb[2];
            pixel[3] = (tile * 255.0).round() as u8;
        }
    }
    rgba
}

/// Anti-aliased coverage of a rounded square centered at `(cx, cy)`.
fn rounded_rect_coverage(px: f32, py: f32, cx: f32, cy: f32, half: f32, radius: f32) -> f32 {
    let qx = (px - cx).abs() - (half - radius);
    let qy = (py - cy).abs() - (half - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let dist = outside + qx.max(qy).min(0.0) - radius;
    (0.5 - dist).clamp(0.0, 1.0)
}

/// Anti-aliased coverage of a thick line segment with round caps.
fn capsule_coverage(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, half_width: f32) -> f32 {
    let vx = bx - ax;
    let vy = by - ay;
    let wx = px - ax;
    let wy = py - ay;
    let t = ((wx * vx + wy * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
    let dx = wx - vx * t;
    let dy = wy - vy * t;
    let dist = (dx * dx + dy * dy).sqrt() - half_width;
    (0.5 - dist).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_pixels_have_expected_shape() {
        let pixels = rgba(32);
        assert_eq!(pixels.len(), 32 * 32 * 4);
        // The tile center is opaque, the canvas corner is transparent.
        let center = (16 * 32 + 16) * 4;
        assert_eq!(pixels[center + 3], 255);
        assert_eq!(pixels[3], 0);
    }
}
