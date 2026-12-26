//! Device-independent bitmaps (the `CF_DIB` clipboard format) to and from PNG.
//!
//! Read: 24 and 32 bits per pixel, `BI_RGB` or `BI_BITFIELDS`, bottom-up or top-down, with
//! any of the header versions. That covers screenshots and what browsers and Office copy;
//! older formats with a palette are refused. Write: 32 bits per pixel, bottom-up, `BI_RGB`.

use std::io::Cursor;

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const INFO_HEADER: usize = 40;
/// Larger images would take too long to convert, and more memory than a clipboard is worth.
const MAX_PIXELS: usize = 1 << 28;

/// `None` for a bitmap that is broken or in a format we do not read.
pub(crate) fn to_png(dib: &[u8]) -> Option<Vec<u8>> {
    let (width, height, rgba) = decode(dib)?;
    let opaque = rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, width, height);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    if opaque {
        encoder.set_color(png::ColorType::Rgb);
        let rgb: Vec<u8> = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        encoder.write_header().ok()?.write_image_data(&rgb).ok()?;
    } else {
        encoder.set_color(png::ColorType::Rgba);
        encoder.write_header().ok()?.write_image_data(&rgba).ok()?;
    }
    Some(png)
}

/// A `CF_DIB` for the image, or why it is not a PNG we can read.
pub(crate) fn from_png(png: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(png),
        png::Limits {
            bytes: MAX_PIXELS * 4,
        },
    );
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let size = reader
        .output_buffer_size()
        .ok_or("the image is too large")?;
    let mut pixels = vec![0; size];
    let frame = reader.next_frame(&mut pixels).map_err(|e| e.to_string())?;
    let (width, height) = (frame.width as usize, frame.height as usize);
    let channels = frame.color_type.samples();
    let mut dib = Vec::with_capacity(INFO_HEADER + width * height * 4);
    dib.extend_from_slice(&(INFO_HEADER as u32).to_le_bytes());
    dib.extend_from_slice(&(frame.width as i32).to_le_bytes());
    dib.extend_from_slice(&(frame.height as i32).to_le_bytes()); // bottom-up
    dib.extend_from_slice(&1u16.to_le_bytes()); // planes
    dib.extend_from_slice(&32u16.to_le_bytes());
    dib.extend_from_slice(&BI_RGB.to_le_bytes());
    dib.extend_from_slice(&((width * height * 4) as u32).to_le_bytes());
    dib.extend_from_slice(&[0; 16]); // resolution and palette: none
    for row in pixels[..frame.line_size * height]
        .chunks_exact(frame.line_size)
        .rev()
    {
        for p in row[..width * channels].chunks_exact(channels) {
            let [r, g, b, a] = match *p {
                [y] => [y, y, y, 255],
                [y, a] => [y, y, y, a],
                [r, g, b] => [r, g, b, 255],
                [r, g, b, a] => [r, g, b, a],
                _ => return Err("unexpected PNG colour type".into()),
            };
            dib.extend_from_slice(&[b, g, r, a]);
        }
    }
    Ok(dib)
}

/// Width, height and RGBA rows from the top.
fn decode(dib: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let header = u32_at(dib, 0)? as usize;
    let width = i32_at(dib, 4)?;
    let height = i32_at(dib, 8)?;
    let bits = u16_at(dib, 14)?;
    let compression = u32_at(dib, 16)?;
    if header < INFO_HEADER || width <= 0 || height == 0 || height == i32::MIN {
        return None;
    }
    let (w, h) = (width as usize, height.unsigned_abs() as usize);
    if w.checked_mul(h)? > MAX_PIXELS {
        return None;
    }
    let masks = match (bits, compression) {
        (24 | 32, BI_RGB) => None,
        (32, BI_BITFIELDS) => {
            // In the larger headers, or right after the small one.
            let at = if header >= 52 { 40 } else { header };
            let alpha = if header >= 56 { u32_at(dib, 52)? } else { 0 };
            Some([
                u32_at(dib, at)?,
                u32_at(dib, at + 4)?,
                u32_at(dib, at + 8)?,
                alpha,
            ])
        }
        _ => return None,
    };
    let start = header
        + if header == INFO_HEADER && masks.is_some() {
            12
        } else {
            0
        };
    let bytes = bits as usize / 8;
    let stride = (w * bytes).div_ceil(4) * 4;
    let data = dib.get(start..start.checked_add(stride.checked_mul(h)?)?)?;
    let mut rgba = Vec::with_capacity(w * h * 4);
    let rows = data.chunks_exact(stride);
    let rows: Box<dyn Iterator<Item = &[u8]>> = if height > 0 {
        Box::new(rows.rev())
    } else {
        Box::new(rows)
    };
    for row in rows {
        for p in row[..w * bytes].chunks_exact(bytes) {
            let pixel = match masks {
                None if bytes == 3 => [p[2], p[1], p[0], 255],
                None => [p[2], p[1], p[0], p[3]],
                Some([r, g, b, a]) => {
                    let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                    [channel(v, r), channel(v, g), channel(v, b), alpha(v, a)]
                }
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    // A 32-bit BI_RGB bitmap often leaves the fourth byte at 0: that is opaque, not invisible.
    if masks.is_none() && bytes == 4 && rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
        rgba.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|p| p[3] = 255);
    }
    Some((w as u32, h as u32, rgba))
}

/// The bits under `mask`, scaled to 8 bits.
fn channel(v: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let max = u64::from(mask >> mask.trailing_zeros());
    let value = u64::from((v & mask) >> mask.trailing_zeros());
    (value * 255 / max) as u8
}

fn alpha(v: u32, mask: u32) -> u8 {
    if mask == 0 {
        255
    } else {
        channel(v, mask)
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn i32_at(b: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2×2 bitmap, rows from the bottom as stored: blue, green / red, white.
    fn bitmap(bits: u16, compression: u32, header: usize, top_down: bool) -> Vec<u8> {
        let mut dib = vec![0; header];
        dib[..4].copy_from_slice(&(header as u32).to_le_bytes());
        dib[4..8].copy_from_slice(&2i32.to_le_bytes());
        let height: i32 = if top_down { -2 } else { 2 };
        dib[8..12].copy_from_slice(&height.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&bits.to_le_bytes());
        dib[16..20].copy_from_slice(&compression.to_le_bytes());
        if compression == BI_BITFIELDS {
            let masks = [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff, 0xff00_0000];
            let bytes: Vec<u8> = masks.iter().flat_map(|m| m.to_le_bytes()).collect();
            if header == INFO_HEADER {
                dib.extend_from_slice(&bytes[..12]);
            } else {
                dib[40..56].copy_from_slice(&bytes);
            }
        }
        let bottom = [[255, 0, 0, 255], [0, 255, 0, 128]]; // BGRA
        let top = [[0, 0, 255, 255], [255, 255, 255, 255]];
        let rows = if top_down {
            [top, bottom]
        } else {
            [bottom, top]
        };
        for row in rows {
            let mut line = Vec::new();
            for p in row {
                line.extend_from_slice(&p[..bits as usize / 8]);
            }
            line.resize(line.len().div_ceil(4) * 4, 0);
            dib.extend_from_slice(&line);
        }
        dib
    }

    /// Top row first: red, white / blue, green.
    const RGBA: [u8; 16] = [
        255, 0, 0, 255, 255, 255, 255, 255, 0, 0, 255, 255, 0, 255, 0, 128,
    ];

    #[test]
    fn the_usual_bitmaps_are_read() {
        let opaque: Vec<u8> = RGBA
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();
        assert_eq!(decode(&bitmap(24, BI_RGB, 40, false)).unwrap().2, opaque);
        assert_eq!(decode(&bitmap(32, BI_RGB, 40, false)).unwrap().2, RGBA);
        assert_eq!(decode(&bitmap(32, BI_RGB, 40, true)).unwrap().2, RGBA);
        assert_eq!(
            decode(&bitmap(32, BI_BITFIELDS, 40, false)).unwrap().2[..3],
            RGBA[..3]
        );
        assert_eq!(
            decode(&bitmap(32, BI_BITFIELDS, 124, false)).unwrap().2,
            RGBA
        );
    }

    #[test]
    fn broken_or_unknown_bitmaps_are_refused() {
        let good = bitmap(32, BI_RGB, 40, false);
        assert!(decode(&good[..good.len() - 1]).is_none());
        assert!(decode(&bitmap(16, BI_RGB, 40, false)).is_none());
        assert!(decode(&bitmap(32, 1, 40, false)).is_none()); // RLE
        assert!(decode(&[]).is_none());
        let mut huge = good.clone();
        huge[4..8].copy_from_slice(&i32::MAX.to_le_bytes());
        assert!(decode(&huge).is_none());
    }

    #[test]
    fn png_round_trips_through_a_bitmap() {
        let png = to_png(&bitmap(32, BI_RGB, 40, false)).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let dib = from_png(&png).unwrap();
        assert_eq!(decode(&dib).unwrap(), (2, 2, RGBA.to_vec()));
        assert!(from_png(b"not a png").is_err());
    }
}
