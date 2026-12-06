use anyhow::{bail, Result};
use image::{DynamicImage, GrayAlphaImage, ImageBuffer, LumaA, Rgba, Rgba32FImage, RgbaImage};

/// Alpha visibility thresholds (~6.3% opacity) chosen to reject residual neural
/// background noise (`0..=15` in BEN2 `--soft` output) while keeping soft edges.
pub(crate) const ALPHA_THRESHOLD_U8: u8 = 16;
pub(crate) const ALPHA_THRESHOLD_U16: u16 = 16 * 257; // 4112
pub(crate) const ALPHA_THRESHOLD_F32: f32 = 16.0 / 255.0;

pub(crate) const DEFAULT_PERCENT: f64 = 2.0;
pub(crate) const MAX_TRIM_PX: u32 = 5000;
pub(crate) const MAX_TRIM_PCT: f64 = 100.0;
pub(crate) const MAX_TRIM_MM: f64 = 500.0;
pub(crate) const MAX_CANVAS_DIM: u32 = 32768;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TrimMargin {
    Px(u32),
    Percent(f64),
    Mm(f64),
}

impl Default for TrimMargin {
    fn default() -> Self {
        Self::Percent(DEFAULT_PERCENT)
    }
}

impl TrimMargin {
    pub(crate) fn is_default(self) -> bool {
        matches!(self, Self::Percent(p) if (p - DEFAULT_PERCENT).abs() < 1e-9)
    }

    pub(crate) fn suffix_token(self) -> String {
        match self {
            Self::Px(px) => format!("trim{px}"),
            Self::Percent(_) if self.is_default() => "trim".to_string(),
            Self::Percent(p) => format!("trim{}p", crate::util::fmt_num3(p)),
            Self::Mm(mm) => format!("trim{}mm", crate::util::fmt_num3(mm)),
        }
    }

    pub(crate) fn format_banner(self) -> String {
        match self {
            Self::Px(px) => format!("{px} px"),
            Self::Percent(p) => format!("{}%", crate::util::fmt_num3(p)),
            Self::Mm(mm) => format!("{} mm", crate::util::fmt_num3(mm)),
        }
    }

    pub(crate) fn resolve_pad_px(self, bbox_w: u32, bbox_h: u32, dpi: u32) -> u32 {
        match self {
            Self::Px(px) => px,
            Self::Percent(pct) => {
                let long_side = bbox_w.max(bbox_h) as f64;
                ((long_side * pct / 100.0).round().max(0.0)) as u32
            }
            Self::Mm(mm) => {
                let d = dpi.max(1) as f64;
                (((mm / 25.4) * d).round().max(0.0)) as u32
            }
        }
    }
}

fn trim_invalid_err(raw: &str) -> anyhow::Error {
    anyhow::anyhow!("{}", crate::msg().err_trim_invalid.replacen("{}", raw, 1))
}

fn valid_decimal_digits(num: &str) -> Option<bool> {
    let mut parts = num.split('.');
    let int_part = parts.next()?;
    let frac_part = parts.next();
    if parts.next().is_some()
        || int_part.is_empty()
        || !int_part.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    if let Some(frac) = frac_part {
        if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        return Some(true);
    }
    Some(false)
}

pub(crate) fn parse_trim_margin(raw: &str) -> Result<TrimMargin> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(trim_invalid_err(raw));
    }

    let unit_start = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(trimmed.len());
    let num_str = &trimmed[..unit_start];
    let unit = trimmed[unit_start..].trim().to_ascii_lowercase();

    let Some(has_dot) = valid_decimal_digits(num_str) else {
        return Err(trim_invalid_err(raw));
    };

    match unit.as_str() {
        "" | "px" => {
            if has_dot {
                return Err(trim_invalid_err(raw));
            }
            let px: u32 = num_str.parse().map_err(|_| trim_invalid_err(raw))?;
            if px > MAX_TRIM_PX {
                return Err(trim_invalid_err(raw));
            }
            Ok(TrimMargin::Px(px))
        }
        "%" | "pct" | "p" => {
            let pct: f64 = num_str.parse().map_err(|_| trim_invalid_err(raw))?;
            if !pct.is_finite() || !(0.0..=MAX_TRIM_PCT).contains(&pct) {
                return Err(trim_invalid_err(raw));
            }
            Ok(TrimMargin::Percent(pct))
        }
        "mm" => {
            let mm: f64 = num_str.parse().map_err(|_| trim_invalid_err(raw))?;
            if !mm.is_finite() || !(0.0..=MAX_TRIM_MM).contains(&mm) {
                return Err(trim_invalid_err(raw));
            }
            Ok(TrimMargin::Mm(mm))
        }
        _ => bail!("{}", crate::msg().err_trim_invalid.replacen("{}", raw, 1)),
    }
}

fn valid_decimal_or_comma_digits(num: &str) -> bool {
    let sep = if num.contains(',') { ',' } else { '.' };
    if num.contains('.') && num.contains(',') {
        return false;
    }
    let mut parts = num.split(sep);
    let Some(int_part) = parts.next() else {
        return false;
    };
    let frac_part = parts.next();
    if parts.next().is_some()
        || int_part.is_empty()
        || !int_part.bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    if let Some(frac) = frac_part {
        if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    true
}

/// Returns `true` when the CLI argument immediately following a bare `--trim`
/// looks like a numeric margin attempt (valid, out-of-range, mistyped unit like
/// `5cm`, or decimal comma like `2,5%`) rather than an input file/folder path
/// or another flag.
///
/// Rejects flags (`--format`, `-o`), paths with separators (`dir/20.png`,
/// `C:\pics\20.png`), filenames starting with digits (`001.png`,
/// `2024.05.jpg`, `100x200.png`), and plain directory names like `photos`.
pub(crate) fn is_cli_trim_value(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("--")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
    {
        return false;
    }
    let body = trimmed
        .strip_prefix('-')
        .or_else(|| trimmed.strip_prefix('+'))
        .unwrap_or(trimmed);
    if !body.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return false;
    }
    let unit_start = body
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != ',')
        .unwrap_or(body.len());
    let num_str = &body[..unit_start];
    if !valid_decimal_or_comma_digits(num_str) {
        return false;
    }
    let unit = body[unit_start..].trim().to_ascii_lowercase();
    if unit.is_empty() || unit == "%" {
        return true;
    }
    if unit.len() <= 4 && unit.bytes().all(|b| b.is_ascii_alphabetic()) {
        return !matches!(
            unit.as_str(),
            "jpg"
                | "jpeg"
                | "png"
                | "webp"
                | "avif"
                | "jxl"
                | "gif"
                | "bmp"
                | "tif"
                | "tiff"
                | "ico"
                | "qoi"
                | "svg"
                | "svgz"
                | "pdf"
                | "heic"
                | "heif"
                | "hif"
                | "tga"
                | "ppm"
                | "pgm"
                | "pbm"
                | "pam"
                | "pnm"
                | "dds"
                | "hdr"
                | "exr"
                | "ff"
                | "raw"
                | "dng"
                | "cr2"
                | "cr3"
                | "nef"
                | "arw"
                | "raf"
                | "orf"
                | "pef"
                | "rw2"
        );
    }
    false
}

/// Computes the worst-case output dimensions after Variant B trim expansion for
/// memory budgeting (when the opaque subject may be smaller than the full frame
/// on one axis while the other axis is already near `MAX_CANVAS_DIM`).
pub(crate) fn worst_case_dims(w: u32, h: u32, margin: TrimMargin, dpi: u32) -> (u32, u32) {
    let pad = margin.resolve_pad_px(w, h, dpi);
    let pad2 = pad.saturating_mul(2);
    (
        w.saturating_add(pad2).min(MAX_CANVAS_DIM),
        h.saturating_add(pad2).min(MAX_CANVAS_DIM),
    )
}

fn clamp_pad(pad: u32, bbox_w: u32, bbox_h: u32) -> u32 {
    let max_pad_w = MAX_CANVAS_DIM.saturating_sub(bbox_w) / 2;
    let max_pad_h = MAX_CANVAS_DIM.saturating_sub(bbox_h) / 2;
    pad.min(max_pad_w).min(max_pad_h)
}

/// Scans an interleaved pixel slice with an alpha channel to find the inclusive
/// bounding box `(min_x, min_y, max_x, max_y)` of pixels passing `is_visible`.
fn scan_bbox<T: Copy>(
    raw: &[T],
    w: usize,
    h: usize,
    stride: usize,
    alpha_off: usize,
    is_visible: impl Fn(T) -> bool,
) -> Option<(u32, u32, u32, u32)> {
    if w == 0 || h == 0 {
        return None;
    }
    let row_stride = w * stride;

    let mut min_y = None;
    'top: for y in 0..h {
        let row = &raw[y * row_stride..(y + 1) * row_stride];
        let mut off = alpha_off;
        while off < row_stride {
            if is_visible(row[off]) {
                min_y = Some(y);
                break 'top;
            }
            off += stride;
        }
    }
    let min_y = min_y?;

    let mut max_y = min_y;
    'bottom: for y in (min_y..h).rev() {
        let row = &raw[y * row_stride..(y + 1) * row_stride];
        let mut off = alpha_off;
        while off < row_stride {
            if is_visible(row[off]) {
                max_y = y;
                break 'bottom;
            }
            off += stride;
        }
    }

    let mut min_x = w;
    let mut max_x = 0usize;
    for y in min_y..=max_y {
        let row = &raw[y * row_stride..(y + 1) * row_stride];
        for x in 0..min_x {
            if is_visible(row[x * stride + alpha_off]) {
                min_x = x;
                break;
            }
        }
        if max_x + 1 < w {
            for x in (max_x + 1..w).rev() {
                if is_visible(row[x * stride + alpha_off]) {
                    max_x = x;
                    break;
                }
            }
        }
        if min_x == 0 && max_x + 1 == w {
            break;
        }
    }

    Some((min_x as u32, min_y as u32, max_x as u32, max_y as u32))
}

struct BlitPlan {
    out_w: u32,
    out_h: u32,
    copy_sx0: usize,
    copy_sy0: usize,
    copy_w: usize,
    copy_h: usize,
    dst_x0: usize,
    dst_y0: usize,
}

fn plan_blit(
    src_w: u32,
    src_h: u32,
    bbox: (u32, u32, u32, u32),
    margin: TrimMargin,
    dpi: u32,
) -> Option<BlitPlan> {
    let (min_x, min_y, max_x, max_y) = bbox;
    let bbox_w = max_x - min_x + 1;
    let bbox_h = max_y - min_y + 1;
    let pad = clamp_pad(margin.resolve_pad_px(bbox_w, bbox_h, dpi), bbox_w, bbox_h);

    let out_w = bbox_w + 2 * pad;
    let out_h = bbox_h + 2 * pad;

    // Exact match with the existing canvas: no copy needed.
    if min_x == pad && min_y == pad && out_w == src_w && out_h == src_h {
        return None;
    }

    let win_x0 = min_x as i64 - pad as i64;
    let win_y0 = min_y as i64 - pad as i64;
    let win_x1 = max_x as i64 + pad as i64 + 1;
    let win_y1 = max_y as i64 + pad as i64 + 1;

    let copy_sx0 = win_x0.max(0) as u32;
    let copy_sy0 = win_y0.max(0) as u32;
    let copy_sx1 = win_x1.min(src_w as i64) as u32;
    let copy_sy1 = win_y1.min(src_h as i64) as u32;

    Some(BlitPlan {
        out_w,
        out_h,
        copy_sx0: copy_sx0 as usize,
        copy_sy0: copy_sy0 as usize,
        copy_w: (copy_sx1 - copy_sx0) as usize,
        copy_h: (copy_sy1 - copy_sy0) as usize,
        dst_x0: (copy_sx0 as i64 - win_x0) as usize,
        dst_y0: (copy_sy0 as i64 - win_y0) as usize,
    })
}

fn check_blit_memory(
    src_bytes: u64,
    plan: &BlitPlan,
    bpp: u64,
    max_bytes: u64,
) -> Result<u64> {
    if plan.out_w > MAX_CANVAS_DIM || plan.out_h > MAX_CANVAS_DIM {
        bail!(
            "Target image dimensions {}×{} exceed the {} px limit",
            plan.out_w,
            plan.out_h,
            MAX_CANVAS_DIM
        );
    }
    let dst_bytes = (plan.out_w as u64)
        .checked_mul(plan.out_h as u64)
        .and_then(|px| px.checked_mul(bpp))
        .ok_or_else(|| crate::mem_too_large_err(u64::MAX, max_bytes))?;
    let total_live = src_bytes.saturating_add(dst_bytes);
    if dst_bytes > max_bytes || total_live > max_bytes {
        return Err(crate::mem_too_large_err(total_live, max_bytes));
    }
    Ok(total_live)
}

fn blit_region<T: Copy + Default>(
    src: &[T],
    src_w: usize,
    channels: usize,
    plan: &BlitPlan,
    max_bytes: u64,
    reserve: &mut impl FnMut(u64) -> Result<()>,
) -> Result<Vec<T>> {
    let elem_bytes = std::mem::size_of::<T>() as u64;
    let bpp = (channels as u64).saturating_mul(elem_bytes);
    let src_bytes = (src.len() as u64).saturating_mul(elem_bytes);
    let total_live = check_blit_memory(src_bytes, plan, bpp, max_bytes)?;
    reserve(total_live)?;

    let out_w = plan.out_w as usize;
    let out_h = plan.out_h as usize;
    let total_elems = out_w
        .checked_mul(out_h)
        .and_then(|px| px.checked_mul(channels))
        .ok_or_else(|| crate::mem_too_large_err(total_live, max_bytes))?;
    let mut dst = Vec::new();
    dst.try_reserve_exact(total_elems)
        .map_err(|_| crate::mem_too_large_err(total_live, max_bytes))?;
    dst.resize(total_elems, T::default());

    let src_stride = src_w * channels;
    let dst_stride = out_w * channels;
    let row_len = plan.copy_w * channels;
    let sx_off = plan.copy_sx0 * channels;
    let dx_off = plan.dst_x0 * channels;
    for row in 0..plan.copy_h {
        let s0 = (plan.copy_sy0 + row) * src_stride + sx_off;
        let d0 = (plan.dst_y0 + row) * dst_stride + dx_off;
        dst[d0..d0 + row_len].copy_from_slice(&src[s0..s0 + row_len]);
    }
    Ok(dst)
}

/// Auto-trims transparent margins around visible pixels (alpha >= threshold) and
/// applies a symmetric transparent padding (`Variant B`, expanding the canvas
/// when the subject touches image edges).
///
/// - Images without an alpha channel are returned unchanged with zero allocation.
/// - Fully transparent images are returned unchanged.
/// - Preserves 8-bit, 16-bit, and 32F pixel depth and channel layout.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn trim_image(img: DynamicImage, margin: TrimMargin, dpi: u32) -> Result<DynamicImage> {
    trim_image_with_guard(img, margin, dpi, crate::decode::max_alloc(), |_| Ok(()))
}

pub(crate) fn trim_image_with_guard(
    img: DynamicImage,
    margin: TrimMargin,
    dpi: u32,
    max_bytes: u64,
    mut reserve: impl FnMut(u64) -> Result<()>,
) -> Result<DynamicImage> {
    if !img.color().has_alpha() {
        return Ok(img);
    }
    let (src_w, src_h) = (img.width(), img.height());
    if src_w == 0 || src_h == 0 {
        return Ok(img);
    }

    if let Some(rgba) = img.as_rgba8() {
        let Some(bbox) = scan_bbox(
            rgba.as_raw(),
            src_w as usize,
            src_h as usize,
            4,
            3,
            |a| a >= ALPHA_THRESHOLD_U8,
        ) else {
            return Ok(img);
        };
        let Some(plan) = plan_blit(src_w, src_h, bbox, margin, dpi) else {
            return Ok(img);
        };
        let dst = blit_region(rgba.as_raw(), src_w as usize, 4, &plan, max_bytes, &mut reserve)?;
        let buf = RgbaImage::from_raw(plan.out_w, plan.out_h, dst)
            .expect("trim Rgba8 buffer size mismatch");
        return Ok(DynamicImage::ImageRgba8(buf));
    }

    if let Some(la) = img.as_luma_alpha8() {
        let Some(bbox) = scan_bbox(
            la.as_raw(),
            src_w as usize,
            src_h as usize,
            2,
            1,
            |a| a >= ALPHA_THRESHOLD_U8,
        ) else {
            return Ok(img);
        };
        let Some(plan) = plan_blit(src_w, src_h, bbox, margin, dpi) else {
            return Ok(img);
        };
        let dst = blit_region(la.as_raw(), src_w as usize, 2, &plan, max_bytes, &mut reserve)?;
        let buf = GrayAlphaImage::from_raw(plan.out_w, plan.out_h, dst)
            .expect("trim LumaA8 buffer size mismatch");
        return Ok(DynamicImage::ImageLumaA8(buf));
    }

    if let Some(rgba16) = img.as_rgba16() {
        let Some(bbox) = scan_bbox(
            rgba16.as_raw(),
            src_w as usize,
            src_h as usize,
            4,
            3,
            |a| a >= ALPHA_THRESHOLD_U16,
        ) else {
            return Ok(img);
        };
        let Some(plan) = plan_blit(src_w, src_h, bbox, margin, dpi) else {
            return Ok(img);
        };
        let dst = blit_region(rgba16.as_raw(), src_w as usize, 4, &plan, max_bytes, &mut reserve)?;
        let buf = ImageBuffer::<Rgba<u16>, Vec<u16>>::from_raw(plan.out_w, plan.out_h, dst)
            .expect("trim Rgba16 buffer size mismatch");
        return Ok(DynamicImage::ImageRgba16(buf));
    }

    if let Some(la16) = img.as_luma_alpha16() {
        let Some(bbox) = scan_bbox(
            la16.as_raw(),
            src_w as usize,
            src_h as usize,
            2,
            1,
            |a| a >= ALPHA_THRESHOLD_U16,
        ) else {
            return Ok(img);
        };
        let Some(plan) = plan_blit(src_w, src_h, bbox, margin, dpi) else {
            return Ok(img);
        };
        let dst = blit_region(la16.as_raw(), src_w as usize, 2, &plan, max_bytes, &mut reserve)?;
        let buf = ImageBuffer::<LumaA<u16>, Vec<u16>>::from_raw(plan.out_w, plan.out_h, dst)
            .expect("trim LumaA16 buffer size mismatch");
        return Ok(DynamicImage::ImageLumaA16(buf));
    }

    if let Some(rgba32f) = img.as_rgba32f() {
        let Some(bbox) = scan_bbox(
            rgba32f.as_raw(),
            src_w as usize,
            src_h as usize,
            4,
            3,
            |a| a >= ALPHA_THRESHOLD_F32,
        ) else {
            return Ok(img);
        };
        let Some(plan) = plan_blit(src_w, src_h, bbox, margin, dpi) else {
            return Ok(img);
        };
        let dst = blit_region(rgba32f.as_raw(), src_w as usize, 4, &plan, max_bytes, &mut reserve)?;
        let buf = Rgba32FImage::from_raw(plan.out_w, plan.out_h, dst)
            .expect("trim Rgba32F buffer size mismatch");
        return Ok(DynamicImage::ImageRgba32F(buf));
    }

    Ok(img)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Luma, Rgb, RgbImage};

    #[test]
    fn parse_trim_margin_accepts_valid_units_and_default() {
        assert_eq!(TrimMargin::default(), TrimMargin::Percent(2.0));
        assert!(TrimMargin::default().is_default());
        assert_eq!(TrimMargin::default().suffix_token(), "trim");
        assert_eq!(TrimMargin::default().format_banner(), "2%");

        assert_eq!(parse_trim_margin("0").unwrap(), TrimMargin::Px(0));
        assert_eq!(parse_trim_margin("20").unwrap(), TrimMargin::Px(20));
        assert_eq!(parse_trim_margin("20px").unwrap(), TrimMargin::Px(20));
        assert_eq!(parse_trim_margin("20PX").unwrap(), TrimMargin::Px(20));
        assert_eq!(parse_trim_margin("5000").unwrap(), TrimMargin::Px(5000));
        assert_eq!(parse_trim_margin(" 20 px ").unwrap(), TrimMargin::Px(20));

        assert_eq!(parse_trim_margin("5%").unwrap(), TrimMargin::Percent(5.0));
        assert_eq!(parse_trim_margin("5pct").unwrap(), TrimMargin::Percent(5.0));
        assert_eq!(parse_trim_margin("5p").unwrap(), TrimMargin::Percent(5.0));
        assert_eq!(parse_trim_margin("2.5%").unwrap(), TrimMargin::Percent(2.5));
        assert_eq!(parse_trim_margin("0%").unwrap(), TrimMargin::Percent(0.0));
        assert_eq!(parse_trim_margin("100%").unwrap(), TrimMargin::Percent(100.0));

        assert_eq!(parse_trim_margin("5mm").unwrap(), TrimMargin::Mm(5.0));
        assert_eq!(parse_trim_margin("2.5MM").unwrap(), TrimMargin::Mm(2.5));
        assert_eq!(parse_trim_margin("500mm").unwrap(), TrimMargin::Mm(500.0));
        assert_eq!(parse_trim_margin("0mm").unwrap(), TrimMargin::Mm(0.0));

        assert_eq!(TrimMargin::Px(0).suffix_token(), "trim0");
        assert_eq!(TrimMargin::Px(20).suffix_token(), "trim20");
        assert_eq!(TrimMargin::Percent(5.0).suffix_token(), "trim5p");
        assert_eq!(TrimMargin::Percent(2.5).suffix_token(), "trim2.5p");
        assert_eq!(TrimMargin::Mm(5.0).suffix_token(), "trim5mm");

        assert_eq!(TrimMargin::Px(0).format_banner(), "0 px");
        assert_eq!(TrimMargin::Px(20).format_banner(), "20 px");
        assert_eq!(TrimMargin::Percent(2.5).format_banner(), "2.5%");
        assert_eq!(TrimMargin::Mm(5.0).format_banner(), "5 mm");
    }

    #[test]
    fn parse_trim_margin_rejects_invalid_negative_and_oversized_values() {
        for bad in [
            "",
            "   ",
            "-1",
            "-5%",
            "-5mm",
            "+5",
            "5001",
            "5001px",
            "999999",
            "2.5",
            "2.5px",
            "100.1%",
            "150p",
            "500.1mm",
            "999mm",
            "NaN",
            "nan%",
            "inf%",
            "1e2%",
            ".5%",
            "5.%",
            "1.2.3%",
            "5cm",
            "5pt",
            "photo.png",
            "abc",
        ] {
            assert!(parse_trim_margin(bad).is_err(), "must reject {bad:?}");
        }
    }

    #[test]
    fn resolve_pad_px_converts_mm_with_dpi_and_percent_from_long_side() {
        // 5mm @ 300 DPI = (5 / 25.4) * 300 = 59.055 -> 59 px
        assert_eq!(TrimMargin::Mm(5.0).resolve_pad_px(100, 200, 300), 59);
        // 5mm @ 150 DPI = (5 / 25.4) * 150 = 29.527 -> 30 px
        assert_eq!(TrimMargin::Mm(5.0).resolve_pad_px(100, 200, 150), 30);
        // 2.5mm @ 300 DPI = 29.527 -> 30 px
        assert_eq!(TrimMargin::Mm(2.5).resolve_pad_px(100, 200, 300), 30);
        // 2% of long side 500 = 10 px
        assert_eq!(TrimMargin::Percent(2.0).resolve_pad_px(200, 500, 300), 10);
        // 2.5% of long side 400 = 10 px
        assert_eq!(TrimMargin::Percent(2.5).resolve_pad_px(400, 100, 300), 10);
    }

    #[test]
    fn cli_trim_value_distinguishes_margins_from_paths() {
        for val in [
            "0", "20", "20px", "5%", "5pct", "5p", "2.5%", "5mm",
            "-5", "99999", "200%", "2.5px", "5cm", "2,5%", "10pt",
        ] {
            assert!(is_cli_trim_value(val), "must recognize {val:?} as CLI trim value");
        }
        for not_val in [
            "",
            "--format",
            "--bg",
            "-o",
            "photo.png",
            "001.png",
            "2024.05.12.jpg",
            "100x200.png",
            "photos",
            "C:\\pics\\20.png",
            "dir/20.png",
        ] {
            assert!(!is_cli_trim_value(not_val), "must NOT treat {not_val:?} as CLI trim value");
        }
    }

    #[test]
    fn rgba8_center_object_ignores_alpha_noise_and_keeps_exact_pad() {
        let mut rgba = RgbaImage::from_pixel(100, 80, Rgba([200, 100, 50, 0]));
        // Scatter neural background noise (alpha 1..=15) across the whole frame.
        for y in 0..80 {
            for x in 0..100 {
                let noise = ((x + y) % 15 + 1) as u8;
                rgba.put_pixel(x, y, Rgba([10, 20, 30, noise]));
            }
        }
        // Solid object in [30..=49, 20..=39] -> 20x20.
        for y in 20..=39 {
            for x in 30..=49 {
                rgba.put_pixel(x, y, Rgba([255, 0, 0, 200]));
            }
        }
        // Soft anti-aliased halo pixel (alpha = 10) right next to the object at (29, 25).
        rgba.put_pixel(29, 25, Rgba([255, 0, 0, 10]));

        let out = trim_image(DynamicImage::ImageRgba8(rgba), TrimMargin::Px(5), 300).unwrap();
        let out_rgba = out.as_rgba8().expect("stays Rgba8");
        assert_eq!((out_rgba.width(), out_rgba.height()), (30, 30));
        // Object starts at (5, 5) and ends at (24, 24).
        assert_eq!(out_rgba.get_pixel(5, 5).0, [255, 0, 0, 200]);
        assert_eq!(out_rgba.get_pixel(24, 24).0, [255, 0, 0, 200]);
        // Soft halo pixel inside the original image bounds is preserved at (4, 10).
        assert_eq!(out_rgba.get_pixel(4, 10).0, [255, 0, 0, 10]);
        // Threshold pixel (alpha == 15) outside object is not part of bbox.
        assert!(out_rgba.get_pixel(0, 0).0[3] < ALPHA_THRESHOLD_U8);
    }

    #[test]
    fn variant_b_expands_canvas_when_object_touches_left_and_bottom_edges() {
        let mut rgba = RgbaImage::from_pixel(50, 50, Rgba([0, 0, 0, 0]));
        // Object touches left (x=0..=19) and bottom (y=30..=49) -> 20x20.
        for y in 30..=49 {
            for x in 0..=19 {
                rgba.put_pixel(x, y, Rgba([10, 20, 30, 255]));
            }
        }
        let out = trim_image(DynamicImage::ImageRgba8(rgba), TrimMargin::Px(10), 300).unwrap();
        let out_rgba = out.as_rgba8().expect("stays Rgba8");
        assert_eq!((out_rgba.width(), out_rgba.height()), (40, 40));

        // Expanded left margin (x = 0..10) and bottom margin (y = 30..40) are pure transparent.
        assert_eq!(out_rgba.get_pixel(0, 15).0, [0, 0, 0, 0]);
        assert_eq!(out_rgba.get_pixel(9, 15).0, [0, 0, 0, 0]);
        assert_eq!(out_rgba.get_pixel(15, 30).0, [0, 0, 0, 0]);
        assert_eq!(out_rgba.get_pixel(15, 39).0, [0, 0, 0, 0]);

        // Object sits centered at [10..=29, 10..=29].
        assert_eq!(out_rgba.get_pixel(10, 10).0, [10, 20, 30, 255]);
        assert_eq!(out_rgba.get_pixel(29, 29).0, [10, 20, 30, 255]);
        assert_eq!(out_rgba.get_pixel(10, 9).0, [0, 0, 0, 0]);
        assert_eq!(out_rgba.get_pixel(30, 10).0, [0, 0, 0, 0]);
    }

    #[test]
    fn pad_zero_trims_tight_to_subject_and_handles_lumaa8_and_rgba16() {
        // LumaA8 tight crop
        let mut la = GrayAlphaImage::from_pixel(40, 30, LumaA([0, 0]));
        la.put_pixel(2, 2, LumaA([200, 15])); // noise below threshold
        for y in 10..=19 {
            for x in 12..=21 {
                la.put_pixel(x, y, LumaA([180, 16])); // exact threshold -> visible
            }
        }
        let out_la = trim_image(DynamicImage::ImageLumaA8(la), TrimMargin::Px(0), 300).unwrap();
        let la_buf = out_la.as_luma_alpha8().expect("stays LumaA8");
        assert_eq!((la_buf.width(), la_buf.height()), (10, 10));
        assert_eq!(la_buf.get_pixel(0, 0).0, [180, 16]);
        assert_eq!(la_buf.get_pixel(9, 9).0, [180, 16]);

        // Rgba16 preserves 16-bit depth and expands symmetrically
        let mut rgba16 = ImageBuffer::<Rgba<u16>, Vec<u16>>::from_pixel(30, 30, Rgba([0, 0, 0, 0]));
        rgba16.put_pixel(0, 0, Rgba([1000, 2000, 3000, 4111])); // below 4112 -> ignored
        for y in 20..=29 {
            for x in 0..=9 {
                rgba16.put_pixel(x, y, Rgba([50000, 40000, 30000, 4112])); // exact threshold
            }
        }
        let out16 = trim_image(DynamicImage::ImageRgba16(rgba16), TrimMargin::Px(4), 300).unwrap();
        let buf16 = out16.as_rgba16().expect("preserves 16-bit Rgba16 depth");
        assert_eq!((buf16.width(), buf16.height()), (18, 18));
        assert_eq!(buf16.get_pixel(0, 0).0, [0, 0, 0, 0]);
        assert_eq!(buf16.get_pixel(4, 4).0, [50000, 40000, 30000, 4112]);
        assert_eq!(buf16.get_pixel(13, 13).0, [50000, 40000, 30000, 4112]);
        assert_eq!(buf16.get_pixel(13, 14).0, [0, 0, 0, 0]);
    }

    #[test]
    fn transparent_and_opaque_non_alpha_images_return_unchanged() {
        // Fully transparent Rgba8 (with sub-threshold noise)
        let trans = RgbaImage::from_pixel(32, 24, Rgba([100, 100, 100, 15]));
        let out_trans = trim_image(DynamicImage::ImageRgba8(trans), TrimMargin::Px(0), 300).unwrap();
        assert_eq!((out_trans.width(), out_trans.height()), (32, 24));

        // Opaque Rgb8 (no alpha channel)
        let rgb = RgbImage::from_pixel(40, 30, Rgb([255, 255, 255]));
        let out_rgb = trim_image(DynamicImage::ImageRgb8(rgb), TrimMargin::Px(20), 300).unwrap();
        assert_eq!((out_rgb.width(), out_rgb.height()), (40, 30));
        assert!(out_rgb.as_rgb8().is_some());

        // Opaque Luma8
        let gray = GrayImage::from_pixel(25, 15, Luma([128]));
        let out_gray = trim_image(DynamicImage::ImageLuma8(gray), TrimMargin::Percent(5.0), 300).unwrap();
        assert_eq!((out_gray.width(), out_gray.height()), (25, 15));
        assert!(out_gray.as_luma8().is_some());
    }

    #[test]
    fn canvas_expansion_clamps_each_axis_independently_in_worst_case_dims() {
        let (w, h) = worst_case_dims(32000, 1000, TrimMargin::Px(5000), 300);
        assert_eq!(w, MAX_CANVAS_DIM);
        assert_eq!(h, 1000 + 2 * 5000);

        let (w2, h2) = worst_case_dims(32768, 1, TrimMargin::Px(5000), 300);
        assert_eq!(w2, MAX_CANVAS_DIM);
        assert_eq!(h2, 1 + 2 * 5000);
    }

    #[test]
    fn trim_image_with_guard_rejects_when_live_buffers_exceed_limit_by_bpp() {
        // 10x10 subject touching edges + pad 5 => 20x20 dst.
        // Rgba8: src = 10*10*4 = 400 B, dst = 20*20*4 = 1600 B => total = 2000 B.
        let rgba8 = RgbaImage::from_pixel(10, 10, Rgba([255, 0, 0, 255]));
        assert!(
            trim_image_with_guard(DynamicImage::ImageRgba8(rgba8.clone()), TrimMargin::Px(5), 300, 1999, |_| Ok(())).is_err(),
            "Rgba8 must fail when live src+dst (2000 B) exceeds limit (1999 B)"
        );
        assert!(
            trim_image_with_guard(DynamicImage::ImageRgba8(rgba8), TrimMargin::Px(5), 300, 2000, |_| Ok(())).is_ok(),
            "Rgba8 must succeed at exact live src+dst limit (2000 B)"
        );

        // Rgba16 (8 bpp): src = 800 B, dst = 3200 B => total = 4000 B.
        let rgba16 = ImageBuffer::<Rgba<u16>, Vec<u16>>::from_pixel(10, 10, Rgba([65535, 0, 0, 65535]));
        assert!(
            trim_image_with_guard(DynamicImage::ImageRgba16(rgba16), TrimMargin::Px(5), 300, 3999, |_| Ok(())).is_err(),
            "Rgba16 must account for 8 bytes/px"
        );

        // Rgba32F (16 bpp): src = 1600 B, dst = 6400 B => total = 8000 B.
        let rgba32f = Rgba32FImage::from_pixel(10, 10, Rgba([1.0, 0.0, 0.0, 1.0]));
        assert!(
            trim_image_with_guard(DynamicImage::ImageRgba32F(rgba32f), TrimMargin::Px(5), 300, 7999, |_| Ok(())).is_err(),
            "Rgba32F must account for 16 bytes/px"
        );
    }
}
