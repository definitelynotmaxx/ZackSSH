//! The start page (Hosts dashboard) wallpaper.
//!
//! The bundled PNG is decoded once at startup and uploaded as a texture. The
//! wallpaper is drawn with a cover crop so it fills the central area without
//! stretching, and a light theme-colored scrim keeps the foreground readable.

use eframe::egui::{
    self, Color32, CornerRadius, Painter, Pos2, Rect, TextureHandle, TextureOptions,
};

use crate::theme::Palette;

/// Bundled mountain landscape shown behind the Hosts dashboard.
const WALLPAPER_PNG: &[u8] = include_bytes!("../assets/wallpaper.png");

/// Decode the wallpaper and upload it as a texture.
pub fn load(ctx: &egui::Context) -> Result<TextureHandle, String> {
    let image = image::load_from_memory_with_format(WALLPAPER_PNG, image::ImageFormat::Png)
        .map_err(|err| format!("Could not decode the wallpaper: {err}"))?;
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let pixels = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Ok(ctx.load_texture("zack-wallpaper", pixels, TextureOptions::LINEAR))
}

/// Paint the wallpaper over `rect`, or the plain theme background when the
/// texture is unavailable.
pub fn paint(painter: &Painter, rect: Rect, palette: &Palette, texture: Option<&TextureHandle>) {
    let Some(texture) = texture else {
        crate::theme::paint_background(painter, rect, palette);
        return;
    };
    let size = texture.resolution_vec2();
    if size.x > 0.0 && size.y > 0.0 && rect.width() > 0.0 && rect.height() > 0.0 {
        let view_aspect = rect.width() / rect.height();
        let image_aspect = size.x / size.y;
        let (pad_x, pad_y) = if image_aspect > view_aspect {
            let pad = (1.0 - view_aspect / image_aspect) * 0.5;
            (pad, 0.0)
        } else {
            let pad = (1.0 - image_aspect / view_aspect) * 0.5;
            (0.0, pad)
        };
        let uv = Rect::from_min_max(Pos2::new(pad_x, pad_y), Pos2::new(1.0 - pad_x, 1.0 - pad_y));
        painter.image(texture.id(), rect, uv, Color32::WHITE);
    }

    let alpha = if palette.dark { 72 } else { 190 };
    let scrim =
        Color32::from_rgba_unmultiplied(palette.bg.r(), palette.bg.g(), palette.bg.b(), alpha);
    painter.rect_filled(rect, CornerRadius::ZERO, scrim);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_wallpaper_decodes() {
        let image =
            image::load_from_memory_with_format(WALLPAPER_PNG, image::ImageFormat::Png).unwrap();
        assert_eq!((image.width(), image.height()), (1409, 456));
    }
}
