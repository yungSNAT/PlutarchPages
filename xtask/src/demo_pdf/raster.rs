//! A procedurally generated raster (so the showcase needs no third-party art).

use anyhow::Result;

/// Centre and width of the rendered region of the complex plane ("Seahorse Valley").
const CX: f64 = -0.743_643_887;
const CY: f64 = 0.131_825_904;
const SPAN: f64 = 0.018;
const MAX_ITER: u32 = 700;

/// The showcase palette from black to platinum. Choose a single entry after supersampling.
const PALETTE: [[u8; 3]; 7] = [[0, 0, 0], [102, 2, 60], [112, 41, 99], [0, 94, 184], [155, 119, 53], [255, 211, 42], [229, 228, 226]];

/// Render the Mandelbrot set (2×2 supersampled) and encode it as an RGB PNG.
pub fn mandelbrot_png(size: u32) -> Result<Vec<u8>> {
    let mut rgb = Vec::with_capacity((size * size * 3) as usize);
    let step = SPAN / f64::from(size);
    for py in 0..size {
        for px in 0..size {
            let mut shade = 0.0;
            for (sx, sy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                let re = CX + (f64::from(px) + sx - f64::from(size) / 2.0) * step;
                let im = CY - (f64::from(py) + sy - f64::from(size) / 2.0) * step;
                shade += tone(escape(re, im)) / 4.0;
            }
            rgb.extend(colour(shade));
        }
    }

    let img = craft_image_codecs::Image::from_u8(size, size, craft_image_codecs::ChannelLayout::Rgb, rgb)?;
    let png_bytes = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())?;
    Ok(png_bytes)
}

/// Smooth (continuous) iteration count, or `None` inside the set.
fn escape(re: f64, im: f64) -> Option<f64> {
    let (mut x, mut y) = (0.0f64, 0.0f64);
    for n in 0..MAX_ITER {
        let (x2, y2) = (x * x, y * y);
        if x2 + y2 > 256.0 {
            let log_zn = (x2 + y2).ln() / 2.0;
            let nu = (log_zn / std::f64::consts::LN_2).ln() / std::f64::consts::LN_2;
            return Some(f64::from(n) + 1.0 - nu);
        }
        y = 2.0 * x * y + im;
        x = x2 - y2 + re;
    }
    None
}

fn tone(mu: Option<f64>) -> f64 {
    let Some(mu) = mu else {
        return 0.0;
    };
    // Cycle the palette on a log scale so detail shows at every depth.
    let t = (mu.max(1.0).ln() * 0.9).fract();
    1.0 - (2.0 * t - 1.0).abs()
}

fn colour(shade: f64) -> [u8; 3] {
    PALETTE[(shade * (PALETTE.len() - 1) as f64).round() as usize]
}

/// Standard base64 (RFC 4648) with padding, for `data:` URIs.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_matches_rfc4648_vectors() {
        let cases = [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")];
        for (input, expected) in cases {
            assert_eq!(super::base64(input.as_bytes()), expected);
        }
    }

    #[test]
    fn mandelbrot_png_and_colour_helpers_render_valid_png() {
        assert!(super::escape(0.0, 0.0).is_none());
        assert!(super::escape(2.0, 2.0).is_some());
        assert_eq!(super::colour(super::tone(None)), [0, 0, 0]);
        assert_eq!(super::colour(super::tone(Some(1.0))), [0, 0, 0]);
        assert_eq!(super::colour(super::tone(Some(10.0))), [102, 2, 60]);
        assert_eq!(super::colour(super::tone(Some(f64::INFINITY))), [0, 0, 0]);
        assert_eq!(super::colour(super::tone(Some(2.0))), [255, 211, 42]);
        assert_eq!(super::colour(0.5), [0, 94, 184]);
        assert_eq!(super::colour(1.0), [229, 228, 226]);

        let png = super::mandelbrot_png(8).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let image = craft_image_codecs::decode(&png).unwrap();
        let pixels = image.as_u8().unwrap().as_chunks::<3>().0;
        assert_eq!(pixels.len(), 64);
        assert!(pixels.iter().all(|rgb| super::PALETTE.contains(rgb)));
        assert_eq!(pixels[0], [112, 41, 99]);
        assert_eq!(pixels[2], [102, 2, 60]);
        assert_eq!(pixels[28], [155, 119, 53]);
    }
}
