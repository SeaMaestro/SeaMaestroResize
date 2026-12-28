//! Quarter turns for packed image buffers. Destination rows are disjoint,
//! including the last partial block. Rotation never changes sample values.
use image::{DynamicImage, ImageBuffer, Pixel};
use rayon::prelude::*;

pub(crate) fn rotate(img: &DynamicImage, clockwise: bool) -> DynamicImage {
    use DynamicImage::*;
    match img {
        ImageLuma8(b) => ImageLuma8(turn::<_, 1>(b, clockwise)),
        ImageLumaA8(b) => ImageLumaA8(turn::<_, 2>(b, clockwise)),
        ImageRgb8(b) => ImageRgb8(turn::<_, 3>(b, clockwise)),
        ImageRgba8(b) => ImageRgba8(turn::<_, 4>(b, clockwise)),
        ImageLuma16(b) => ImageLuma16(turn::<_, 1>(b, clockwise)),
        ImageLumaA16(b) => ImageLumaA16(turn::<_, 2>(b, clockwise)),
        ImageRgb16(b) => ImageRgb16(turn::<_, 3>(b, clockwise)),
        ImageRgba16(b) => ImageRgba16(turn::<_, 4>(b, clockwise)),
        _ if clockwise => img.rotate90(),
        _ => img.rotate270(),
    }
}

fn turn<P: Pixel, const N: usize>(
    src: &ImageBuffer<P, Vec<P::Subpixel>>,
    clockwise: bool,
) -> ImageBuffer<P, Vec<P::Subpixel>>
where
    P::Subpixel: Send + Sync,
{
    const BLOCK: usize = 32;
    debug_assert_eq!(usize::from(P::CHANNEL_COUNT), N);
    let (w, h) = src.dimensions();
    let mut dst = ImageBuffer::<P, _>::new(h, w);
    if w == 0 || h == 0 {
        return dst;
    }
    let (w, h) = (w as usize, h as usize);
    let input = src.as_raw().as_chunks::<N>().0;
    let output = dst.as_mut().as_chunks_mut::<N>().0;
    let stripe = |(i, rows): (usize, &mut [[P::Subpixel; N]])| {
        for y in (0..h).step_by(BLOCK) {
            let n = (h - y).min(BLOCK);
            for (j, r) in rows.chunks_exact_mut(h).enumerate() {
                let dx = i * BLOCK + j;
                let x = if clockwise { dx } else { w - 1 - dx };
                let block = &input[y * w..(y + n) * w];
                if clockwise {
                    for (out, line) in r[h - y - n..h - y]
                        .iter_mut()
                        .rev()
                        .zip(block.chunks_exact(w))
                    {
                        *out = line[x];
                    }
                } else {
                    for (out, line) in r[y..y + n].iter_mut().zip(block.chunks_exact(w)) {
                        *out = line[x];
                    }
                }
            }
        }
    };
    if output.len() >= 512 * 1024 {
        output
            .par_chunks_mut(BLOCK * h)
            .enumerate()
            .for_each(stripe);
    } else {
        output.chunks_mut(BLOCK * h).enumerate().for_each(stripe);
    }
    dst
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ColorType::*;

    #[test]
    fn dev7_turn_matches_image_at_tile_and_parallel_boundaries() {
        for color in [L8, La8, Rgb8, Rgba8, L16, La16, Rgb16, Rgba16] {
            for (w, h) in [
                (0, 9),
                (7, 0),
                (1, 73),
                (64, 1),
                (32, 32),
                (33, 65),
                (97, 31),
                (769, 683),
            ] {
                let mut img = DynamicImage::new(w, h, color);
                let mut seed = 31u32;
                macro_rules! fill {
                    ($b:expr) => {
                        for v in $b.iter_mut() {
                            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                            *v = (seed >> 16) as _;
                        }
                    };
                }
                use DynamicImage::*;
                match &mut img {
                    ImageLuma8(b) => fill!(b),
                    ImageLumaA8(b) => fill!(b),
                    ImageRgb8(b) => fill!(b),
                    ImageRgba8(b) => fill!(b),
                    ImageLuma16(b) => fill!(b),
                    ImageLumaA16(b) => fill!(b),
                    ImageRgb16(b) => fill!(b),
                    ImageRgba16(b) => fill!(b),
                    _ => unreachable!(),
                }
                assert_eq!(rotate(&img, true), img.rotate90(), "{color:?} {w}x{h}");
                assert_eq!(rotate(&img, false), img.rotate270(), "{color:?} {w}x{h}");
            }
        }
    }
}
