use rayon::prelude::*;

#[test]
fn scan_preserves_sixteen_bit_alpha_and_intermediate_color_values() {
    use image::DynamicImage::*;
    let gray = image::ImageBuffer::from_fn(96, 32, |x, y| {
        image::LumaA([(x * 601 + y * 17) as u16, (x * 409 + y) as u16])
    });
    let output = smart_scan(ImageLumaA16(gray.clone()));
    let scanned = output.as_luma_alpha16().unwrap();
    assert!(scanned.pixels().zip(gray.pixels()).all(|(p, q)| p[1] == q[1]));
    assert!(scanned.pixels().any(|p| p[0] % 257 != 0));
    let color = ImageLumaA16(gray).into_rgba16();
    let output = smart_scan(ImageRgba16(color.clone()));
    let scanned = output.as_rgba16().unwrap();
    assert!(scanned.pixels().zip(color.pixels()).all(|(p, q)| p[3] == q[3]));
    assert!(scanned.pixels().any(|p| p[0] % 257 != 0));
}

#[test]
fn dev8_scan_checks_the_actual_depth_and_alpha_once_before_filtering() {
    use image::{ColorType::*, DynamicImage};
    for (color, opaque, scratch) in [
        (L8, false, 0), (La16, false, 0), (Rgb8, false, 8), (Rgb16, false, 16),
        (Rgba8, false, 3), (Rgba8, true, 8), (Rgba16, false, 6), (Rgba16, true, 16),
    ] {
        let mut img = DynamicImage::new(21, 13, color);
        if opaque {
            match &mut img {
                DynamicImage::ImageRgba8(b) => b.as_mut().fill(u8::MAX),
                DynamicImage::ImageRgba16(b) => b.as_mut().fill(u16::MAX),
                _ => unreachable!(),
            }
        }
        let mut calls = 0;
        let out = scan_with_budget(img, |resident, extra| {
            calls += 1;
            assert_eq!(resident, 21 * 13 * u64::from(color.bytes_per_pixel()));
            assert_eq!(extra, 21 * 13 * scratch);
            false
        });
        assert_eq!(calls, i32::from(scratch != 0));
        assert_eq!(out.color(), color);
    }
    assert_eq!(scratch_bytes(1, 1000, 2, false), 0);
}

#[test]
fn invisible_rgb_cannot_change_visible_scan_pixels() {
    for colors in [1, 3] {
        let run = |hidden: u16| {
            let mut pixels = Vec::new();
            for _ in 0..128 {
                for x in 0..128 {
                    let mut pixel = if x < 64 { [27000, 33000, 31000] } else { [hidden, 0, hidden] };
                    if colors == 1 && x < 64 { pixel[0] = 33000; }
                    pixels.extend_from_slice(&pixel[..colors]);
                    pixels.push(if x < 64 { 65535 } else { 0 });
                }
            }
            scan_planes(&mut pixels, 128, 128, colors + 1, colors, |_, _| true);
            pixels
        };
        let (a, b) = (run(0), run(65535));
        for (x, y) in a.chunks_exact(colors + 1).zip(b.chunks_exact(colors + 1)) {
            if x[colors] != 0 { assert_eq!(x, y); }
        }
    }
}

#[test]
fn scan_colour_on_lit_paper_keeps_sixteen_bit_gradient_and_alpha() {
    use image::{DynamicImage, ImageBuffer, Rgba};
    for paper in [[60000u16, 52000, 42000], [42000, 52000, 60000]] {
        let doc = ImageBuffer::from_fn(512, 320, |x, y| {
            let rgb = if (128..384).contains(&x) && (64..256).contains(&y) {
                [5100, 13000 + (x * 53) as u16, 56000]
            } else {
                paper.map(|v| (u32::from(v) * (768 + y / 2) / 1024) as u16)
            };
            Rgba([rgb[0], rgb[1], rgb[2], (41000 + 7 * x + y) as u16])
        });
        let out = smart_scan(DynamicImage::ImageRgba16(doc.clone()));
        let out = out.as_rgba16().unwrap();
        assert!(out.pixels().zip(doc.pixels()).all(|(a, b)| a[3] == b[3]));
        for y in 64..256 {
            assert!(out.get_pixel(48, y).0[..3].iter().all(|&v| v > 64000));
        }
        let mid = out.get_pixel(256, 144);
        assert!(mid[2] > 60000 && mid[0] < 6000);
        assert!(out.get_pixel(310, 144)[1] > out.get_pixel(200, 144)[1] + 3000);
        assert!((200..310).any(|x| out.get_pixel(x, 144)[1] % 257 != 0));
    }
}

#[test]
fn small_sheet_on_a_differently_lit_desk_stays_white() {
    use image::{DynamicImage, ImageBuffer, Rgb};
    for left in [32, 160, 288] {
        for (paper, desk) in [([158u8, 195, 220], [220, 195, 158]),
                              ([220, 195, 158], [158, 195, 220])] {
            let photo = ImageBuffer::from_fn(512, 384, |x, y| {
                let on_page = (left..left + 192).contains(&x) && (96..288).contains(&y);
                if !on_page { return Rgb(desk); }
                if y % 16 == 0 { Rgb([18; 3]) } else { Rgb(paper) }
            });
            let out = smart_scan(DynamicImage::ImageRgb8(photo)).into_rgb8();
            for x in left + 64..left + 128 {
                assert!(out.get_pixel(x, 185).0.iter().all(|&v| v >= 250));
                assert!(out.get_pixel(x, 192).0.iter().all(|&v| v < 16));
            }
        }
    }
}

const DOWNSAMPLE: usize = 16;
const BLUR_RADIUS: usize = 2;
const BLACK_PT: f32 = 0.25;
const WHITE_PT: f32 = 0.95;
const TOP_FRACTION: f32 = 0.90;
const CHROMA_RADIUS: usize = 1;

trait ScanSample: Copy + Default + Send + Sync {
    const MAX: u32;
    fn value(self) -> u32;
    fn sample(value: u32) -> Self;
}

impl ScanSample for u8 {
    const MAX: u32 = u8::MAX as u32;
    fn value(self) -> u32 { self as u32 }
    fn sample(value: u32) -> Self { value as u8 }
}

impl ScanSample for u16 {
    const MAX: u32 = u16::MAX as u32;
    fn value(self) -> u32 { self as u32 }
    fn sample(value: u32) -> Self { value as u16 }
}

// Opaque RGB uses luma, two blurred planes and scratch for the widest pass.
// With transparency the alpha-weighted filter only needs a colour triplet.
pub(crate) fn scratch_bytes(w: u32, h: u32, sample_bytes: u64, transparent: bool) -> u64 {
    if w < 2 || h < 2 { return 0; }
    let planes = if transparent { 3 } else { 8 };
    u64::from(w).saturating_mul(u64::from(h)).saturating_mul(sample_bytes).saturating_mul(planes)
}

#[cfg(test)]
fn smart_scan(img: image::DynamicImage) -> image::DynamicImage {
    scan_with_budget(img, |_, _| true)
}

pub(crate) fn scan_with_budget(
    mut img: image::DynamicImage, reserve: impl FnOnce(u64, u64) -> bool,
) -> image::DynamicImage {
    use image::DynamicImage::*;
    let (w, h) = (img.width() as usize, img.height() as usize);
    let alpha = img.color().has_alpha();
    match &mut img {
        ImageLuma8(b) => scan_planes(b.as_mut(), w, h, 1, 1, reserve),
        ImageLumaA8(b) => scan_planes(b.as_mut(), w, h, 2, 1, reserve),
        ImageRgb8(b) => scan_planes(b.as_mut(), w, h, 3, 3, reserve),
        ImageRgba8(b) => scan_planes(b.as_mut(), w, h, 4, 3, reserve),
        ImageLuma16(b) => scan_planes(b.as_mut(), w, h, 1, 1, reserve),
        ImageLumaA16(b) => scan_planes(b.as_mut(), w, h, 2, 1, reserve),
        ImageRgb16(b) => scan_planes(b.as_mut(), w, h, 3, 3, reserve),
        ImageRgba16(b) => scan_planes(b.as_mut(), w, h, 4, 3, reserve),
        _ if alpha => return scan_with_budget(ImageRgba16(img.into_rgba16()), reserve),
        _ => return scan_with_budget(ImageRgb16(img.into_rgb16()), reserve),
    }
    img
}

fn scan_planes<T: ScanSample>(
    buf: &mut [T], w: usize, h: usize, ch: usize, ncolor: usize,
    reserve: impl FnOnce(u64, u64) -> bool,
) {
    if w == 0 || h == 0 || buf.len() < w * h * ch {
        return;
    }
    let stride = w * ch;

    let transparent = ch > ncolor && buf.chunks_exact(ch).any(|p| p[ncolor].value() < T::MAX);
    if ncolor == 3 {
        let scratch = scratch_bytes(w as u32, h as u32, size_of::<T>() as u64, transparent);
        if scratch != 0 && reserve(size_of_val(buf) as u64, scratch) {
            chroma_denoise(buf, w, h, ch, CHROMA_RADIUS, transparent);
        }
    }

    let bg_w = (w / DOWNSAMPLE).max(1);
    let bg_h = (h / DOWNSAMPLE).max(1);

    let mut bg_small = vec![T::default(); bg_w * bg_h * ncolor];
    let mut empty = Vec::new();
    let mut totals = [0u64; 3];
    for by in 0..bg_h {
        let y0 = by * h / bg_h;
        let y1 = ((by + 1) * h / bg_h).max(y0 + 1);
        for bx in 0..bg_w {
            let x0 = bx * w / bg_w;
            let x1 = ((bx + 1) * w / bg_w).max(x0 + 1);

            let mut max_l = 0u32;
            for y in y0..y1 {
                let row = &buf[y * stride..(y + 1) * stride];
                for x in x0..x1 {
                    if transparent && row[x * ch + ncolor].value() == 0 { continue; }
                    let l = luma(row, x, ch, ncolor);
                    if l > max_l {
                        max_l = l;
                    }
                }
            }

            let thresh = (max_l as f32 * TOP_FRACTION).round() as u32;
            let mut sums = [0u64; 3];
            let mut cnt = 0u64;
            for y in y0..y1 {
                let row = &buf[y * stride..(y + 1) * stride];
                for x in x0..x1 {
                    if luma(row, x, ch, ncolor) >= thresh {
                        let weight = if transparent { row[x * ch + ncolor].value() as u64 } else { 1 };
                        for c in 0..ncolor {
                            sums[c] += row[x * ch + c].value() as u64 * weight;
                        }
                        cnt += weight;
                    }
                }
            }

            let base = (by * bg_w + bx) * ncolor;
            if cnt == 0 {
                empty.push(base);
                continue;
            }
            for c in 0..ncolor {
                let value = sums[c] / cnt;
                totals[c] += value;
                bg_small[base + c] = T::sample(value as u32);
            }
        }
    }
    let valid = bg_w * bg_h - empty.len();
    if valid == 0 { return; }
    for base in empty {
        for c in 0..ncolor {
            bg_small[base + c] = T::sample((totals[c] / valid as u64) as u32);
        }
    }

    preserve_tile_colour(&mut bg_small, ncolor);
    let bg_blur = box_blur_chan(&bg_small, bg_w, bg_h, ncolor, ncolor, BLUR_RADIUS);

    let inv_range = 1.0 / (WHITE_PT - BLACK_PT);

    buf.par_chunks_mut(stride).enumerate().for_each(|(y, row)| {
        let fy = (y as f32 * (bg_h as f32 - 1.0) / (h as f32).max(1.0)).clamp(0.0, (bg_h - 1) as f32);
        let y0 = fy as usize;
        let y1 = (y0 + 1).min(bg_h - 1);
        let ty = fy - y0 as f32;

        for x in 0..w {
            let fx = (x as f32 * (bg_w as f32 - 1.0) / (w as f32).max(1.0)).clamp(0.0, (bg_w - 1) as f32);
            let x0 = fx as usize;
            let x1 = (x0 + 1).min(bg_w - 1);
            let tx = fx - x0 as f32;

            for c in 0..ncolor {
                let v00 = bg_blur[(y0 * bg_w + x0) * ncolor + c].value() as f32;
                let v10 = bg_blur[(y0 * bg_w + x1) * ncolor + c].value() as f32;
                let v01 = bg_blur[(y1 * bg_w + x0) * ncolor + c].value() as f32;
                let v11 = bg_blur[(y1 * bg_w + x1) * ncolor + c].value() as f32;

                let top = v00 + (v10 - v00) * tx;
                let bot = v01 + (v11 - v01) * tx;
                let bg_val = top + (bot - top) * ty;

                let normalized = row[x * ch + c].value() as f32 / bg_val.max(1.0);
                let t = ((normalized - BLACK_PT) * inv_range).clamp(0.0, 1.0);
                row[x * ch + c] = T::sample((t * T::MAX as f32).round() as u32);
            }
        }
    });
}

// Bright in all three channels is better evidence of the illuminant
// than brightness in a single channel. Avoid a hard selection of white tiles.
fn preserve_tile_colour<T: ScanSample>(tiles: &mut [T], ncolor: usize) {
    if ncolor != 3 { return; }
    let max = T::MAX as f64;
    let mut paper = [0.0_f64; 3];
    for tile in tiles.chunks_exact(3) {
        let low = tile[0].value().min(tile[1].value()).min(tile[2].value());
        let weight = (low as f64 / max).powi(4);
        for (sum, channel) in paper.iter_mut().zip(tile) {
            *sum += weight * channel.value() as f64;
        }
    }
    let peak = paper[0].max(paper[1]).max(paper[2]);
    let white = paper.map(|v| v / peak.max(f64::MIN_POSITIVE));
    for tile in tiles.chunks_exact_mut(3) {
        let rgb = [tile[0].value() as f64, tile[1].value() as f64, tile[2].value() as f64];
        let high = rgb[0].max(rgb[1]).max(rgb[2]);
        let low = rgb[0].min(rgb[1]).min(rgb[2]);
        // Discount a shared colour cast. Never boost neutral ink or shade.
        let residual: [f64; 3] = std::array::from_fn(|i| rgb[i] - white[i] * high);
        let hi = residual[0].max(residual[1]).max(residual[2]);
        let lo = residual[0].min(residual[1]).min(residual[2]);
        let chroma = (hi - lo).min(high - low) / max;
        let t = (4.0 * chroma - 0.5).clamp(0.0, 1.0);
        // A slight cast is weak evidence of print, even under a different light.
        let saturation = (high - low) / high.max(1.0);
        let s = (4.0 * saturation - 1.0).clamp(0.0, 1.0);
        let weight = t * t * (3.0 - 2.0 * t) * s * s * (3.0 - 2.0 * s);
        for (channel, value) in tile.iter_mut().zip(rgb) {
            *channel = T::sample((value + weight * (high - value)).round() as u32);
        }
    }
}

fn luma<T: ScanSample>(row: &[T], x: usize, ch: usize, ncolor: usize) -> u32 {
    let p = x * ch;
    if ncolor == 1 {
        row[p].value()
    } else {
        let r = row[p].value();
        let g = row[p + 1].value();
        let b = row[p + 2].value();
        (r * 54 + g * 183 + b * 19) >> 8
    }
}

/// Blurs one plane into `out`, using `tmp` as scratch. Both slices are owned by the caller and reused
/// across calls: a fresh `w*h*ncolor` pair allocated per call was the part of `chroma_denoise` that the
/// memory budget did not account for. `tmp` is fully rewritten before it is read, so reusing it cannot
/// leak data between calls. Each slice must hold exactly `w*h*ncolor` samples.
#[allow(clippy::too_many_arguments)]
fn box_blur_chan_into<T: ScanSample>(
    src: &[T],
    w: usize,
    h: usize,
    stride: usize,
    ncolor: usize,
    r: usize,
    tmp: &mut [T],
    out: &mut [T],
) {
    let row_len = w * ncolor;
    // Horizontal pass: per-row integer running sum (exact, same truncating division as before).
    tmp[..row_len * h]
        .par_chunks_mut(row_len)
        .enumerate()
        .for_each(|(y, row)| {
            let line = &src[y * w * stride..y * w * stride + w * stride];
            for c in 0..ncolor {
                let mut acc = 0u32;
                for xx in 0..=r.min(w - 1) {
                    acc += line[xx * stride + c].value();
                }
                for x in 0..w {
                    let x0 = x.saturating_sub(r);
                    let x1 = (x + r).min(w - 1);
                    row[x * ncolor + c] = T::sample(acc / (x1 - x0 + 1) as u32);
                    if x + r + 1 < w {
                        acc += line[(x + r + 1) * stride + c].value();
                    }
                    if x >= r {
                        acc -= line[(x - r) * stride + c].value();
                    }
                }
            }
        });
    // Vertical pass: row-wise (cache friendly) window sum, parallel over output rows.
    let tmp_ro: &[T] = &tmp[..row_len * h];
    out[..row_len * h]
        .par_chunks_mut(row_len)
        .enumerate()
        .for_each_init(
            || vec![0u32; row_len],
            |acc, (y, orow)| {
                let y0 = y.saturating_sub(r);
                let y1 = (y + r).min(h - 1);
                acc.iter_mut().for_each(|a| *a = 0);
                for yy in y0..=y1 {
                    let trow = &tmp_ro[yy * row_len..(yy + 1) * row_len];
                    for (a, &v) in acc.iter_mut().zip(trow) {
                        *a += v.value();
                    }
                }
                let n = (y1 - y0 + 1) as u32;
                for (o, &a) in orow.iter_mut().zip(acc.iter()) {
                    *o = T::sample(a / n);
                }
            },
        );
}

/// Allocating wrapper, kept for the one caller outside the hot path: the background plane at the top of
/// this file is a small downscaled image and its blur happens once, so a transient `tmp`/`out` pair is
/// negligible there. The path that *is* in a loop (`chroma_denoise`) uses `box_blur_chan_into` with
/// caller-owned buffers, so its scratch is covered by the memory reservation instead of allocated.
fn box_blur_chan<T: ScanSample>(src: &[T], w: usize, h: usize, stride: usize, ncolor: usize, r: usize) -> Vec<T> {
    let mut tmp = vec![T::default(); w * h * ncolor];
    let mut out = vec![T::default(); w * h * ncolor];
    box_blur_chan_into(src, w, h, stride, ncolor, r, &mut tmp, &mut out);
    out
}

fn chroma_denoise<T: ScanSample>(buf: &mut [T], w: usize, h: usize, ch: usize, r: usize, transparent: bool) {
    let stride = w * ch;
    if transparent {
        let mut color = vec![[T::default(); 3]; w * h];
        color.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, dst) in row.iter_mut().enumerate() {
                let pixel = &buf[(y * w + x) * ch..];
                if pixel[3].value() == 0 { continue; }
                let mut sums = [0i64; 3];
                let mut weight = 0i64;
                for sy in y.saturating_sub(r)..=(y + r).min(h - 1) {
                    for sx in x.saturating_sub(r)..=(x + r).min(w - 1) {
                        let p = &buf[(sy * w + sx) * ch..];
                        let a = i64::from(p[3].value());
                        let grey = i64::from(luma(p, 0, ch, 3));
                        weight += a;
                        for c in 0..3 {
                            sums[c] += (i64::from(p[c].value()) - grey) * a;
                        }
                    }
                }
                let grey = i64::from(luma(pixel, 0, ch, 3));
                for c in 0..3 {
                    dst[c] = T::sample((grey + sums[c] / weight).clamp(0, T::MAX.into()) as u32);
                }
            }
        });
        for (pixel, rgb) in buf.chunks_exact_mut(ch).zip(&color) {
            if pixel[3].value() != 0 { pixel[..3].copy_from_slice(rgb); }
        }
        return;
    }
    let mut luma_map = vec![T::default(); w * h];
    luma_map.par_chunks_mut(w).enumerate().for_each(|(y, lrow)| {
        let row = &buf[y * stride..(y + 1) * stride];
        for (x, l) in lrow.iter_mut().enumerate() {
            *l = T::sample(luma(row, x, ch, 3));
        }
    });

    let mut scratch = vec![T::default(); w * h * 3];
    let mut bl = vec![T::default(); w * h];
    let mut br = vec![T::default(); w * h * 3];
    box_blur_chan_into(&luma_map, w, h, 1, 1, r, &mut scratch[..w * h], &mut bl);
    box_blur_chan_into(buf, w, h, ch, 3, r, &mut scratch, &mut br);

    buf.par_chunks_mut(stride).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let l = luma_map[y * w + x].value() as i32;
            let bl_val = bl[y * w + x].value() as i32;
            for c in 0..3 {
                let v = l + br[(y * w + x) * 3 + c].value() as i32 - bl_val;
                row[x * ch + c] = T::sample(v.clamp(0, T::MAX as i32) as u32);
            }
        }
    });
}


