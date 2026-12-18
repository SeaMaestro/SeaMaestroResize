//! Write complete, composited frames. Only the current encoded frame is retained.
use super::*;
type Sink<'a> = &'a mut BufWriter<fs::File>;

pub(super) enum Writer<'a> {
    Gif(gif::Encoder<Sink<'a>>),
    Png(Box<png::Writer<Sink<'a>>>),
    WebP {
        out: Sink<'a>,
        alpha: bool,
        bytes: u64,
    },
}

fn duration(d: Delay, unit: u64, max: u32) -> Result<u32> {
    let (n, q) = d.numer_denom_ms();
    let den = u64::from(q) * unit;
    let v = ((u64::from(n) + den / 2) / den).max(u64::from(n != 0));
    ensure!(
        v <= u64::from(max),
        "frame duration > {} ms",
        max as u64 * unit
    );
    Ok(v as u32)
}
fn seconds(d: Delay) -> Result<(u16, u16)> {
    let (n, q) = d.numer_denom_ms();
    let (mut a, mut b) = (u64::from(n), u64::from(q) * 1000);
    let (mut x, mut y) = (a, b);
    while y != 0 {
        (x, y) = (y, x % y);
    }
    a /= x;
    b /= x;
    if a > 65535 || b > 65535 {
        let scale = (65535 * b / a.max(1)).clamp(1, 65535);
        a = ((a * scale + b / 2) / b).max(1);
        b = scale;
    }
    Ok((a.try_into()?, b.try_into()?))
}
fn u24(v: u32) -> [u8; 3] {
    let [a, b, c, _] = v.to_le_bytes();
    [a, b, c]
}

// Some readers clear a disposed frame to opaque black if that frame had
// no transparency index. A later Cut frame must be able to reveal the canvas.
fn gif_transparency(frame: &mut gif::Frame<'_>, rgba: &RgbaImage) {
    let palette = frame.palette.as_mut().expect("local GIF palette");
    let indices = frame.buffer.to_mut();
    let clear = if let Some(slot) = frame.transparent {
        slot
    } else if palette.len() < 3 * 256 {
        frame.transparent = Some((palette.len() / 3) as u8);
        palette.extend_from_slice(&[0; 3]);
        return;
    } else {
        let mut counts = [0u32; 256];
        for &idx in indices.iter() {
            counts[idx as usize] += 1;
        }
        (0..=255u8).min_by_key(|&i| counts[i as usize]).unwrap()
    };
    // At most one opaque palette entry needs remapping. Keep the binary
    // mask exact even when the quantizer merged a colour with transparency.
    let (colours, _) = palette.as_chunks::<3>();
    let colour = &colours[clear as usize];
    let nearest = colours
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != clear as usize)
        .min_by_key(|(_, rgb)| {
            rgb.iter()
                .zip(colour)
                .map(|(&a, &b)| (a as i32 - b as i32).pow(2))
                .sum::<i32>()
        })
        .map_or(0, |(idx, _)| idx as u8);
    for (idx, pixel) in indices.iter_mut().zip(rgba.pixels()) {
        if pixel[3] == 0 {
            *idx = clear;
        } else if *idx == clear {
            *idx = nearest;
        }
    }
    // Grayscale ramps can be mistaken for plain luminance by GIF readers,
    // losing the alpha index. Only the unused RGB of that index changes.
    let offset = clear as usize * 3;
    palette[offset..offset + 3].fill(u8::from(clear == 0));
    frame.transparent = Some(clear);
}

impl<'a> Writer<'a> {
    pub(super) fn new(
        out: Sink<'a>,
        (w, h): (u32, u32),
        c: &Config,
        count: u32,
        plays: u32,
    ) -> Result<Self> {
        ensure!(w > 0 && h > 0 && w <= 32768 && h <= 32768, "{w}×{h}");
        Ok(match c.format {
            Gif => {
                let mut enc = gif::Encoder::new(out, w as u16, h as u16, &[])?;
                match plays {
                    0 => enc.set_repeat(gif::Repeat::Infinite)?,
                    1 => {}
                    n => enc.set_repeat(gif::Repeat::Finite((n - 1).try_into()?))?,
                }
                Self::Gif(enc)
            }
            Png => {
                let mut enc = png::Encoder::new(out, w, h);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.set_animated(count, plays)?;
                enc.validate_sequence(true);
                Self::Png(Box::new(enc.write_header()?))
            }
            WebP => {
                ensure!(w <= 16383 && h <= 16383, "WebP 16383×16383");
                out.write_all(b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x12\0\0\0")?;
                out.write_all(&u24(w - 1))?;
                out.write_all(&u24(h - 1))?;
                out.write_all(b"ANIM\x06\0\0\0\0\0\0\0")?;
                out.write_all(&u16::try_from(plays)?.to_le_bytes())?;
                Self::WebP {
                    out,
                    alpha: false,
                    bytes: 44,
                }
            }
            _ => unreachable!(),
        })
    }

    pub(super) fn frame(&mut self, mut rgba: RgbaImage, delay: Delay, c: &Config) -> Result<()> {
        let (w, h) = rgba.dimensions();
        match self {
            Self::Gif(enc) => {
                // GIF has binary transparency. Avoid turning soft Cut edges opaque.
                for pixel in rgba.pixels_mut() {
                    if pixel[3] < 128 {
                        pixel.0 = [0; 4]
                    } else {
                        pixel[3] = 255
                    }
                }
                let mut frame = gif::Frame::from_rgba_speed(w as u16, h as u16, &mut rgba, 1);
                gif_transparency(&mut frame, &rgba);
                frame.delay = duration(delay, 10, 65535)? as u16;
                frame.dispose = gif::DisposalMethod::Background;
                enc.write_frame(&frame)?;
            }
            Self::Png(enc) => {
                let (n, d) = seconds(delay)?;
                enc.set_frame_delay(n, d)?;
                enc.write_image_data(&rgba)?;
            }
            Self::WebP {
                out,
                alpha,
                bytes: total,
            } => {
                *alpha = *alpha || rgba.pixels().any(|p| p[3] < 255);
                // The normal still encoder already handles lossless, quality and alpha.
                // Keep its ALPH + VP8 or VP8L subchunks, strip the outer RIFF and VP8X.
                let bytes = encode_to_vec(&DynamicImage::ImageRgba8(rgba), c, None, None)?;
                let chunks = bytes.get(12..).context("WebP RIFF")?;
                let data = if chunks.starts_with(b"VP8X") {
                    chunks.get(18..).context("WebP VP8X")?
                } else {
                    chunks
                };
                ensure!(
                    data.starts_with(b"ALPH")
                        || data.starts_with(b"VP8L")
                        || data.starts_with(b"VP8 "),
                    "WebP ANMF"
                );
                *total += 24 + data.len() as u64;
                ensure!(*total < u64::from(u32::MAX), "WebP > 4 GiB");
                out.write_all(b"ANMF")?;
                out.write_all(&u32::try_from(16 + data.len())?.to_le_bytes())?;
                out.write_all(&[0; 6])?;
                out.write_all(&u24(w - 1))?;
                out.write_all(&u24(h - 1))?;
                out.write_all(&u24(duration(delay, 1, 0xffffff)?))?;
                out.write_all(&[2])?; // overwrite, including transparent pixels
                out.write_all(data)?;
            }
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Result<()> {
        match self {
            Self::Gif(enc) => {
                enc.into_inner()?;
            }
            Self::Png(enc) => enc.finish()?,
            Self::WebP { out, alpha, bytes } => {
                ensure!(out.stream_position()? == bytes, "WebP RIFF size");
                let size = u32::try_from(out.stream_position()? - 8)?;
                out.seek(SeekFrom::Start(4))?;
                out.write_all(&size.to_le_bytes())?;
                if !alpha {
                    out.seek(SeekFrom::Start(20))?;
                    out.write_all(&[2])?;
                }
            }
        }
        Ok(())
    }
}
