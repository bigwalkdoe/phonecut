use std::io::Cursor;
use std::sync::OnceLock;

use ab_glyph::{FontArc, PxScale};
use anyhow::{anyhow, Context, Result};
use image::{imageops, Rgba};
use imageproc::drawing::{draw_hollow_rect_mut, draw_text_mut, text_size};
use imageproc::rect::Rect as ImageRect;

use crate::driver::Rect;

const FONT_BYTES: &[u8] = include_bytes!("../../assets/JetBrainsMono-Regular.ttf");
const FONT_SIZE: f32 = 18.0;
const LABEL_PADDING: i32 = 2;

const PALETTE: [[u8; 3]; 8] = [
    [255, 64, 64],
    [64, 220, 120],
    [80, 150, 255],
    [255, 210, 64],
    [64, 220, 220],
    [240, 110, 240],
    [255, 150, 64],
    [180, 140, 255],
];

/// Downscale `png` so its longest side is at most `max_dimension` and, when
/// `annotate_refs` is set, draw a colored box and `[ref_id]` label for each
/// ref. Rects are expressed in `screen_size` coordinates; they are mapped into
/// the decoded image, scaled to the output, and clipped to its bounds.
pub fn annotate(
    png: &[u8],
    refs: &[(u32, Rect)],
    screen_size: (i32, i32),
    max_dimension: u32,
    annotate_refs: bool,
) -> Result<Vec<u8>> {
    let (screen_w, screen_h) = screen_size;
    if screen_w <= 0 || screen_h <= 0 {
        return Err(anyhow!(
            "screen_size must be positive, got {screen_w}x{screen_h}"
        ));
    }
    if max_dimension == 0 {
        return Err(anyhow!("max_dimension must be greater than 0"));
    }

    let dynamic = image::load_from_memory(png).context("decoding screenshot PNG")?;
    let rgba = dynamic.to_rgba8();
    let (img_w, img_h) = rgba.dimensions();

    let scale = (max_dimension as f32 / img_w as f32)
        .min(max_dimension as f32 / img_h as f32)
        .min(1.0);
    let new_width = ((img_w as f32 * scale).round() as u32).max(1);
    let new_height = ((img_h as f32 * scale).round() as u32).max(1);
    let mut resized =
        imageops::resize(&rgba, new_width, new_height, imageops::FilterType::Triangle);

    if annotate_refs && !refs.is_empty() {
        let font = font();
        let sx = new_width as f32 / img_w as f32 * (img_w as f32 / screen_w as f32);
        let sy = new_height as f32 / img_h as f32 * (img_h as f32 / screen_h as f32);
        for &(id, rect) in refs {
            let x1 = (rect.x1 as f32 * sx).round() as i32;
            let y1 = (rect.y1 as f32 * sy).round() as i32;
            let x2 = (rect.x2 as f32 * sx).round() as i32;
            let y2 = (rect.y2 as f32 * sy).round() as i32;
            let x1 = x1.max(0);
            let y1 = y1.max(0);
            let x2 = x2.min(new_width as i32 - 1);
            let y2 = y2.min(new_height as i32 - 1);
            if x2 <= x1 || y2 <= y1 {
                continue;
            }

            let color = ref_color(id);
            let image_rect =
                ImageRect::at(x1, y1).of_size((x2 - x1 + 1) as u32, (y2 - y1 + 1) as u32);
            draw_hollow_rect_mut(&mut resized, image_rect, color);

            let label = format!("[{id}]");
            let (text_w, text_h) = text_size(PxScale::from(FONT_SIZE), &font, &label);
            let text_w = text_w as i32;
            let text_h = text_h as i32;
            let lx = (x1 + LABEL_PADDING)
                .min(new_width as i32 - text_w - LABEL_PADDING)
                .max(0);
            let ly = (y1 + LABEL_PADDING)
                .min(new_height as i32 - text_h - LABEL_PADDING)
                .max(0);
            draw_text_mut(
                &mut resized,
                Rgba([255, 255, 255, 255]),
                lx,
                ly,
                PxScale::from(FONT_SIZE),
                &font,
                &label,
            );
        }
    }

    let mut cursor = Cursor::new(Vec::new());
    resized
        .write_to(&mut cursor, image::ImageFormat::Png)
        .context("encoding annotated PNG")?;
    Ok(cursor.into_inner())
}

fn font() -> &'static FontArc {
    static FONT: OnceLock<FontArc> = OnceLock::new();
    FONT.get_or_init(|| {
        FontArc::try_from_slice(FONT_BYTES).expect("embedded JetBrains Mono font is valid")
    })
}

fn ref_color(id: u32) -> Rgba<u8> {
    let [r, g, b] = PALETTE[(id % PALETTE.len() as u32) as usize];
    Rgba([r, g, b, 255])
}

#[cfg(test)]
mod tests {
    use super::annotate;
    use crate::driver::Rect;
    use image::{Rgba, RgbaImage};

    const BG: Rgba<u8> = Rgba([40, 40, 40, 255]);

    fn solid_png(width: u32, height: u32, color: Rgba<u8>) -> Vec<u8> {
        let buffer = RgbaImage::from_pixel(width, height, color);
        let mut cursor = std::io::Cursor::new(Vec::new());
        buffer
            .write_to(&mut cursor, image::ImageFormat::Png)
            .unwrap();
        cursor.into_inner()
    }

    fn decode(png: &[u8]) -> RgbaImage {
        image::load_from_memory(png).unwrap().to_rgba8()
    }

    #[test]
    fn annotate_downscales_and_draws_boxes_and_labels() {
        let png = solid_png(400, 300, BG);
        let refs = [(
            1,
            Rect {
                x1: 100,
                y1: 100,
                x2: 200,
                y2: 200,
            },
        )];

        let out = annotate(&png, &refs, (400, 300), 200, true).unwrap();
        let image = decode(&out);
        assert_eq!(image.dimensions(), (200, 150));

        let differs = |x: u32, y: u32| image.get_pixel(x, y) != &BG;
        assert!(
            differs(50, 75),
            "scaled box border at x1=50 should differ from the background"
        );
        assert!(
            (51..100).any(|x| (51..100).any(|y| differs(x, y))),
            "label or box should change pixels inside the scaled ref"
        );
        assert_eq!(
            image.get_pixel(150, 140),
            &BG,
            "a far pixel must remain unchanged"
        );
    }

    #[test]
    fn annotate_without_refs_only_downscales() {
        let png = solid_png(400, 300, BG);
        let refs = [(
            1,
            Rect {
                x1: 100,
                y1: 100,
                x2: 200,
                y2: 200,
            },
        )];

        let out = annotate(&png, &refs, (400, 300), 200, false).unwrap();
        let image = decode(&out);
        assert_eq!(image.dimensions(), (200, 150));
        assert_eq!(image.get_pixel(50, 75), &BG, "no box should be drawn");
        assert_eq!(image.get_pixel(150, 140), &BG);
    }

    #[test]
    fn annotate_with_empty_refs_leaves_the_image_unchanged() {
        let png = solid_png(400, 300, BG);
        let out = annotate(&png, &[], (400, 300), 200, true).unwrap();
        let image = decode(&out);
        assert_eq!(image.dimensions(), (200, 150));
        assert_eq!(image.get_pixel(100, 100), &BG);
    }

    #[test]
    fn annotate_clips_out_of_bounds_rect() {
        let png = solid_png(400, 300, BG);
        let refs = [(
            7,
            Rect {
                x1: 350,
                y1: 250,
                x2: 500,
                y2: 400,
            },
        )];

        let out = annotate(&png, &refs, (400, 300), 200, true).unwrap();
        let image = decode(&out);
        assert_eq!(image.dimensions(), (200, 150));
        assert!(
            image.get_pixel(199, 140) != &BG,
            "clipped right border should be drawn"
        );
        assert!(
            image.get_pixel(180, 149) != &BG,
            "clipped bottom border should be drawn"
        );

        let fully_outside = annotate(
            &png,
            &[(
                8,
                Rect {
                    x1: 1000,
                    y1: 1000,
                    x2: 1100,
                    y2: 1100,
                },
            )],
            (400, 300),
            200,
            true,
        )
        .unwrap();
        let image = decode(&fully_outside);
        assert_eq!(image.get_pixel(100, 100), &BG);
    }

    #[test]
    fn annotate_does_not_upscale() {
        let png = solid_png(400, 300, BG);
        let out = annotate(
            &png,
            &[(
                1,
                Rect {
                    x1: 10,
                    y1: 10,
                    x2: 50,
                    y2: 50,
                },
            )],
            (400, 300),
            1024,
            true,
        )
        .unwrap();
        assert_eq!(decode(&out).dimensions(), (400, 300));
    }

    #[test]
    fn annotate_rejects_invalid_png() {
        let error = annotate(b"not a png", &[], (100, 100), 100, true).unwrap_err();
        assert!(format!("{error}").contains("decoding screenshot PNG"));
    }
}
