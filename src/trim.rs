use anyhow::{bail, Result};
use fast_image_resize::{IntoImageView, ResizeOptions, Resizer};
use image::{DynamicImage, GrayAlphaImage, ImageBuffer, LumaA, Rgba, Rgba32FImage, RgbaImage};

/// Hysteresis alpha visibility thresholds:
/// - `STRONG` (~50.2% opacity, 128/255) seeds foreground components;
/// - `WEAK` (~6.3% opacity, 16/255) preserves connected soft shadows/smoke/hair
///   and serves as fallback when no pixel reaches `STRONG` (e.g. pale watermarks).
pub(crate) const ALPHA_STRONG_U8: u8 = 128;
pub(crate) const ALPHA_WEAK_U8: u8 = 16;
pub(crate) const ALPHA_STRONG_U16: u16 = 128 * 257; // 32896
pub(crate) const ALPHA_WEAK_U16: u16 = 16 * 257; // 4112
pub(crate) const ALPHA_STRONG_F32: f32 = 128.0 / 255.0;
pub(crate) const ALPHA_WEAK_F32: f32 = 16.0 / 255.0;

pub(crate) const DEFAULT_PERCENT: f64 = 2.0;
pub(crate) const MAX_TRIM_PX: u32 = 5000;
pub(crate) const MAX_TRIM_PCT: f64 = 100.0;
pub(crate) const MAX_TRIM_MM: f64 = 500.0;
pub(crate) const MAX_TRIM_CM: f64 = 50.0;
pub(crate) const MAX_CANVAS_DIM: u32 = 32768;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TrimMargin {
    Px(u32),
    Percent(f64),
    Mm(f64),
    Cm(f64),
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
            Self::Cm(cm) => format!("trim{}cm", crate::util::fmt_num3(cm)),
        }
    }

    pub(crate) fn format_banner(self) -> String {
        match self {
            Self::Px(px) => format!("{px} px"),
            Self::Percent(p) => format!("{}%", crate::util::fmt_num3(p)),
            Self::Mm(mm) => format!("{} mm", crate::util::fmt_num3(mm)),
            Self::Cm(cm) => format!("{} cm", crate::util::fmt_num3(cm)),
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
            Self::Cm(cm) => {
                let d = dpi.max(1) as f64;
                (((cm / 2.54) * d).round().max(0.0)) as u32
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
        "cm" => {
            let cm: f64 = num_str.parse().map_err(|_| trim_invalid_err(raw))?;
            if !cm.is_finite() || !(0.0..=MAX_TRIM_CM).contains(&cm) {
                return Err(trim_invalid_err(raw));
            }
            if cm == 0.0 {
                Ok(TrimMargin::Px(0))
            } else {
                Ok(TrimMargin::Cm(cm))
            }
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
/// `5in`, or decimal comma like `2,5%`) rather than an input file/folder path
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum AlphaClass {
    Transparent,
    Soft,
    Weak,
    Strong,
}

#[inline]
fn classify_u8(a: u8) -> AlphaClass {
    if a >= ALPHA_STRONG_U8 {
        AlphaClass::Strong
    } else if a >= ALPHA_WEAK_U8 {
        AlphaClass::Weak
    } else if a > 0 {
        AlphaClass::Soft
    } else {
        AlphaClass::Transparent
    }
}

#[inline]
fn classify_u16(a: u16) -> AlphaClass {
    if a >= ALPHA_STRONG_U16 {
        AlphaClass::Strong
    } else if a >= ALPHA_WEAK_U16 {
        AlphaClass::Weak
    } else if a > 0 {
        AlphaClass::Soft
    } else {
        AlphaClass::Transparent
    }
}

#[inline]
fn classify_f32(a: f32) -> AlphaClass {
    if a.is_nan() || a <= 0.0 {
        AlphaClass::Transparent
    } else if a >= ALPHA_STRONG_F32 {
        AlphaClass::Strong
    } else if a >= ALPHA_WEAK_F32 {
        AlphaClass::Weak
    } else if a > 1e-4 {
        AlphaClass::Soft
    } else {
        AlphaClass::Transparent
    }
}

#[derive(Clone, Copy)]
struct HystRun {
    x0: u32,
    x1: u32,
    cid: u32,
}

#[derive(Clone, Copy)]
struct HystComp {
    parent: u32,
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
    has_seed: bool,
}

#[inline]
fn dsu_find(comps: &mut [HystComp], mut id: u32) -> u32 {
    let mut root = id;
    while comps[root as usize].parent != root {
        root = comps[root as usize].parent;
    }
    while comps[id as usize].parent != root {
        let next = comps[id as usize].parent;
        comps[id as usize].parent = root;
        id = next;
    }
    root
}

#[inline]
fn dsu_union(comps: &mut [HystComp], a: u32, b: u32) -> u32 {
    let ra = dsu_find(comps, a);
    let rb = dsu_find(comps, b);
    if ra == rb {
        return ra;
    }
    let b_comp = comps[rb as usize];
    comps[rb as usize].parent = ra;
    let dst = &mut comps[ra as usize];
    dst.min_x = dst.min_x.min(b_comp.min_x);
    dst.min_y = dst.min_y.min(b_comp.min_y);
    dst.max_x = dst.max_x.max(b_comp.max_x);
    dst.max_y = dst.max_y.max(b_comp.max_y);
    dst.has_seed |= b_comp.has_seed;
    ra
}

#[inline]
fn merge_bbox(acc: &mut Option<(u32, u32, u32, u32)>, box_b: (u32, u32, u32, u32)) {
    match acc {
        Some((x0, y0, x1, y1)) => {
            *x0 = (*x0).min(box_b.0);
            *y0 = (*y0).min(box_b.1);
            *x1 = (*x1).max(box_b.2);
            *y1 = (*y1).max(box_b.3);
        }
        None => *acc = Some(box_b),
    }
}

/// Worst-case RAM in bytes for the row-wise hysteresis scanner scratch buffers
/// (`prev_runs`, `cur_runs`, `comps`, `next_comps`, `remap`) on a row of width `w`:
/// - `prev_runs` and `cur_runs`: up to `ceil(w / 2)` runs each (checkerboard),
/// - `comps` and `next_comps`: up to `w` active components before compaction (both buffers
///   retain high-water capacity across row swaps),
/// - `remap`: up to `w` `u32` entries.
pub(crate) fn hysteresis_scratch_bytes(w: usize) -> u64 {
    if w == 0 {
        return 0;
    }
    let w64 = w as u64;
    let max_runs = w64.div_ceil(2);
    let max_comps = w64;
    let run_bytes = std::mem::size_of::<HystRun>() as u64;
    let comp_bytes = std::mem::size_of::<HystComp>() as u64;
    let u32_bytes = std::mem::size_of::<u32>() as u64;
    max_runs
        .saturating_mul(2)
        .saturating_mul(run_bytes)
        .saturating_add(max_comps.saturating_mul(2).saturating_mul(comp_bytes))
        .saturating_add(max_comps.saturating_mul(u32_bytes))
}

/// Exact single-pass row-wise 8-connected hysteresis bbox detector (`O(width)` RAM).
///
/// Seeds components at `Strong` and extends through 8-connected `Weak` runs;
/// falls back to the union of all `Weak` pixels if no `Strong` pixel exists.
#[allow(clippy::too_many_arguments)]
fn scan_hysteresis_bbox<T: Copy>(
    raw: &[T],
    w: usize,
    h: usize,
    stride: usize,
    alpha_off: usize,
    need_soft_sides: bool,
    max_bytes: u64,
    reserve: &mut impl FnMut(u64) -> Result<()>,
    classify: impl Fn(T) -> AlphaClass,
) -> Result<Option<BboxScan>> {
    if w == 0 || h == 0 {
        return Ok(None);
    }
    let row_stride = w * stride;
    let last_x = w - 1;
    let last_y = h - 1;

    // O(1) fast path: opposite corners both Strong guarantees full-frame bbox with no soft bleed outside
    // and zero scratch buffer allocation.
    let tl = classify(raw[alpha_off]);
    let br = classify(raw[last_y * row_stride + last_x * stride + alpha_off]);
    if tl == AlphaClass::Strong && br == AlphaClass::Strong {
        return Ok(Some(BboxScan {
            bbox: (0, 0, last_x as u32, last_y as u32),
            soft_sides: [false; 4],
            #[cfg(test)]
            scratch_cap_bytes: 0,
        }));
    }
    let tr = classify(raw[last_x * stride + alpha_off]);
    let bl = classify(raw[last_y * row_stride + alpha_off]);
    if tr == AlphaClass::Strong && bl == AlphaClass::Strong {
        return Ok(Some(BboxScan {
            bbox: (0, 0, last_x as u32, last_y as u32),
            soft_sides: [false; 4],
            #[cfg(test)]
            scratch_cap_bytes: 0,
        }));
    }

    let src_bytes = (raw.len() as u64).saturating_mul(std::mem::size_of::<T>() as u64);
    let scratch_budget = hysteresis_scratch_bytes(w);
    let scan_peak = src_bytes.saturating_add(scratch_budget);
    if scan_peak > max_bytes {
        return Err(crate::mem_too_large_err(scan_peak, max_bytes));
    }
    reserve(scan_peak)?;

    let max_runs = w.div_ceil(2);
    let max_comps = w;
    let mut prev_runs: Vec<HystRun> = Vec::new();
    let mut cur_runs: Vec<HystRun> = Vec::new();
    let mut comps: Vec<HystComp> = Vec::new();
    let mut next_comps: Vec<HystComp> = Vec::new();
    let mut remap: Vec<u32> = Vec::new();
    let oom = |_| crate::mem_too_large_err(scan_peak, max_bytes);
    prev_runs.try_reserve_exact(max_runs).map_err(oom)?;
    cur_runs.try_reserve_exact(max_runs).map_err(oom)?;
    comps.try_reserve_exact(max_comps).map_err(oom)?;
    next_comps.try_reserve_exact(max_comps).map_err(oom)?;
    remap.try_reserve_exact(max_comps).map_err(oom)?;

    let mut strong_bbox: Option<(u32, u32, u32, u32)> = None;
    let mut weak_bbox: Option<(u32, u32, u32, u32)> = None;
    let mut has_soft = false;

    for y in 0..h {
        let row = &raw[y * row_stride..(y + 1) * row_stride];
        let y_u32 = y as u32;
        cur_runs.clear();
        let mut p = 0usize;
        let prev_len = prev_runs.len();

        let mut x = 0usize;
        while x < w {
            match classify(row[x * stride + alpha_off]) {
                AlphaClass::Transparent => {
                    x += 1;
                }
                AlphaClass::Soft => {
                    has_soft = true;
                    x += 1;
                }
                cls @ (AlphaClass::Weak | AlphaClass::Strong) => {
                    let x0 = x as u32;
                    let mut x1 = x0;
                    let mut run_seed = cls == AlphaClass::Strong;
                    if cls == AlphaClass::Weak {
                        has_soft = true;
                    }
                    x += 1;
                    while x < w {
                        match classify(row[x * stride + alpha_off]) {
                            AlphaClass::Strong => {
                                run_seed = true;
                                x1 = x as u32;
                                x += 1;
                            }
                            AlphaClass::Weak => {
                                has_soft = true;
                                x1 = x as u32;
                                x += 1;
                            }
                            AlphaClass::Soft => {
                                has_soft = true;
                                x += 1;
                                break;
                            }
                            AlphaClass::Transparent => {
                                x += 1;
                                break;
                            }
                        }
                    }

                    merge_bbox(&mut weak_bbox, (x0, y_u32, x1, y_u32));

                    while p < prev_len && prev_runs[p].x1.saturating_add(1) < x0 {
                        p += 1;
                    }
                    let mut j = p;
                    let x1_plus_1 = x1.saturating_add(1);
                    let mut cid: Option<u32> = None;
                    while j < prev_len && prev_runs[j].x0 <= x1_plus_1 {
                        let prev_cid = prev_runs[j].cid;
                        cid = Some(match cid {
                            None => dsu_find(&mut comps, prev_cid),
                            Some(cur_c) => dsu_union(&mut comps, cur_c, prev_cid),
                        });
                        j += 1;
                    }
                    if j > p {
                        p = j - 1;
                    }

                    let final_cid = match cid {
                        Some(root) => {
                            let c = &mut comps[root as usize];
                            c.min_x = c.min_x.min(x0);
                            c.min_y = c.min_y.min(y_u32);
                            c.max_x = c.max_x.max(x1);
                            c.max_y = c.max_y.max(y_u32);
                            c.has_seed |= run_seed;
                            root
                        }
                        None => {
                            let id = comps.len() as u32;
                            comps.push(HystComp {
                                parent: id,
                                min_x: x0,
                                min_y: y_u32,
                                max_x: x1,
                                max_y: y_u32,
                                has_seed: run_seed,
                            });
                            id
                        }
                    };
                    cur_runs.push(HystRun {
                        x0,
                        x1,
                        cid: final_cid,
                    });
                }
            }
        }

        if cur_runs.is_empty() {
            if !comps.is_empty() {
                for (idx, c) in comps.iter().enumerate() {
                    if c.parent as usize == idx && c.has_seed {
                        merge_bbox(&mut strong_bbox, (c.min_x, c.min_y, c.max_x, c.max_y));
                    }
                }
                comps.clear();
                prev_runs.clear();
            }
            continue;
        }

        remap.clear();
        remap.resize(comps.len(), u32::MAX);
        next_comps.clear();
        for run in &mut cur_runs {
            let root = dsu_find(&mut comps, run.cid) as usize;
            let mapped = remap[root];
            let new_id = if mapped == u32::MAX {
                let id = next_comps.len() as u32;
                let mut c = comps[root];
                c.parent = id;
                next_comps.push(c);
                remap[root] = id;
                id
            } else {
                mapped
            };
            run.cid = new_id;
        }
        for (idx, c) in comps.iter().enumerate() {
            if c.parent as usize == idx && remap[idx] == u32::MAX && c.has_seed {
                merge_bbox(&mut strong_bbox, (c.min_x, c.min_y, c.max_x, c.max_y));
            }
        }
        std::mem::swap(&mut comps, &mut next_comps);
        std::mem::swap(&mut prev_runs, &mut cur_runs);
    }

    for c in &comps {
        if c.has_seed {
            merge_bbox(&mut strong_bbox, (c.min_x, c.min_y, c.max_x, c.max_y));
        }
    }

    #[cfg(any(debug_assertions, test))]
    let scratch_cap_bytes = (prev_runs.capacity() as u64 + cur_runs.capacity() as u64)
        .saturating_mul(std::mem::size_of::<HystRun>() as u64)
        .saturating_add(
            (comps.capacity() as u64 + next_comps.capacity() as u64)
                .saturating_mul(std::mem::size_of::<HystComp>() as u64),
        )
        .saturating_add((remap.capacity() as u64).saturating_mul(std::mem::size_of::<u32>() as u64));
    #[cfg(any(debug_assertions, test))]
    debug_assert!(
        scratch_cap_bytes <= scratch_budget,
        "hysteresis scratch exceeded budget: {scratch_cap_bytes} > {scratch_budget}"
    );

    let Some(bbox) = strong_bbox.or(weak_bbox) else {
        return Ok(None);
    };
    let soft_sides = if need_soft_sides && has_soft {
        detect_soft_bleed_sides(raw, w, h, stride, alpha_off, bbox, |a| {
            classify(a) != AlphaClass::Transparent
        })
    } else {
        [false; 4]
    };
    Ok(Some(BboxScan {
        bbox,
        soft_sides,
        #[cfg(test)]
        scratch_cap_bytes,
    }))
}

fn scan_image_bbox(
    img: &DynamicImage,
    need_soft_sides: bool,
    max_bytes: u64,
    reserve: &mut impl FnMut(u64) -> Result<()>,
) -> Result<Option<BboxScan>> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    if let Some(rgba) = img.as_rgba8() {
        return scan_hysteresis_bbox(
            rgba.as_raw(),
            w,
            h,
            4,
            3,
            need_soft_sides,
            max_bytes,
            reserve,
            classify_u8,
        );
    }
    if let Some(la) = img.as_luma_alpha8() {
        return scan_hysteresis_bbox(
            la.as_raw(),
            w,
            h,
            2,
            1,
            need_soft_sides,
            max_bytes,
            reserve,
            classify_u8,
        );
    }
    if let Some(rgba16) = img.as_rgba16() {
        return scan_hysteresis_bbox(
            rgba16.as_raw(),
            w,
            h,
            4,
            3,
            need_soft_sides,
            max_bytes,
            reserve,
            classify_u16,
        );
    }
    if let Some(la16) = img.as_luma_alpha16() {
        return scan_hysteresis_bbox(
            la16.as_raw(),
            w,
            h,
            2,
            1,
            need_soft_sides,
            max_bytes,
            reserve,
            classify_u16,
        );
    }
    if let Some(rgba32f) = img.as_rgba32f() {
        return scan_hysteresis_bbox(
            rgba32f.as_raw(),
            w,
            h,
            4,
            3,
            need_soft_sides,
            max_bytes,
            reserve,
            classify_f32,
        );
    }
    Ok(None)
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

    let Some(BboxScan { bbox, .. }) = scan_image_bbox(&img, false, max_bytes, &mut reserve)? else {
        return Ok(img);
    };
    let Some(plan) = plan_blit(src_w, src_h, bbox, margin, dpi) else {
        return Ok(img);
    };

    if let Some(rgba) = img.as_rgba8() {
        let dst = blit_region(rgba.as_raw(), src_w as usize, 4, &plan, max_bytes, &mut reserve)?;
        let buf = RgbaImage::from_raw(plan.out_w, plan.out_h, dst)
            .expect("trim Rgba8 buffer size mismatch");
        return Ok(DynamicImage::ImageRgba8(buf));
    }

    if let Some(la) = img.as_luma_alpha8() {
        let dst = blit_region(la.as_raw(), src_w as usize, 2, &plan, max_bytes, &mut reserve)?;
        let buf = GrayAlphaImage::from_raw(plan.out_w, plan.out_h, dst)
            .expect("trim LumaA8 buffer size mismatch");
        return Ok(DynamicImage::ImageLumaA8(buf));
    }

    if let Some(rgba16) = img.as_rgba16() {
        let dst = blit_region(rgba16.as_raw(), src_w as usize, 4, &plan, max_bytes, &mut reserve)?;
        let buf = ImageBuffer::<Rgba<u16>, Vec<u16>>::from_raw(plan.out_w, plan.out_h, dst)
            .expect("trim Rgba16 buffer size mismatch");
        return Ok(DynamicImage::ImageRgba16(buf));
    }

    if let Some(la16) = img.as_luma_alpha16() {
        let dst = blit_region(la16.as_raw(), src_w as usize, 2, &plan, max_bytes, &mut reserve)?;
        let buf = ImageBuffer::<LumaA<u16>, Vec<u16>>::from_raw(plan.out_w, plan.out_h, dst)
            .expect("trim LumaA16 buffer size mismatch");
        return Ok(DynamicImage::ImageLumaA16(buf));
    }

    if let Some(rgba32f) = img.as_rgba32f() {
        let dst = blit_region(rgba32f.as_raw(), src_w as usize, 4, &plan, max_bytes, &mut reserve)?;
        let buf = Rgba32FImage::from_raw(plan.out_w, plan.out_h, dst)
            .expect("trim Rgba32F buffer size mismatch");
        return Ok(DynamicImage::ImageRgba32F(buf));
    }

    Ok(img)
}

const MAX_BLEED_DST_PX: u32 = 4;
const MAX_BLEED_SRC_PX: f64 = 64.0;

#[derive(Debug, Clone, Copy)]
pub(crate) struct TrimFitOptions {
    pub margin: TrimMargin,
    pub dpi: u32,
    pub pad_scale: Option<f64>,
    pub downscale_to_8bit: bool,
}

pub(crate) struct TrimFitOutcome {
    pub img: DynamicImage,
    pub handled_resize: bool,
    pub upscale: Option<(u32, u32, u32, u32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FitPlan {
    pub out_w: u32,
    pub out_h: u32,
    pub inner_w: u32,
    pub inner_h: u32,
    pub dst_x: u32,
    pub dst_y: u32,
    pub pad: u32,
}

fn trim_margin_too_large_err(pad: u32, target: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "{}",
        crate::msg()
            .err_trim_margin_too_large
            .replacen("{}", &pad.to_string(), 1)
            .replacen("{}", target, 1)
    )
}

fn check_canvas_dims(w: u32, h: u32) -> Result<()> {
    if w > MAX_CANVAS_DIM || h > MAX_CANVAS_DIM {
        bail!(
            "Target image dimensions {}×{} exceed the {} px limit",
            w,
            h,
            MAX_CANVAS_DIM
        );
    }
    Ok(())
}

fn scaled_f64_checked(value: f64, scale: f64, known_other: u32, other_is_w: bool) -> Result<u32> {
    let v = (value * scale).round();
    if !v.is_finite() || v > MAX_CANVAS_DIM as f64 {
        let display_v = if v.is_finite() && v >= 0.0 && v <= u32::MAX as f64 {
            v as u32
        } else {
            u32::MAX
        };
        let (w, h) = if other_is_w {
            (known_other, display_v)
        } else {
            (display_v, known_other)
        };
        bail!(
            "Target image dimensions {}×{} exceed the {} px limit",
            w,
            h,
            MAX_CANVAS_DIM
        );
    }
    Ok((v as u32).max(1))
}

fn scaled_dim_checked(base: u32, scale: f64, known_other: u32, other_is_w: bool) -> Result<u32> {
    scaled_f64_checked(base as f64, scale, known_other, other_is_w)
}

fn checked_padded_dim(inner: u32, pad: u32) -> u32 {
    let pad2 = pad.saturating_mul(2);
    inner.saturating_add(pad2)
}

fn resolve_fixed_pad_px(margin: TrimMargin, dpi: u32, pad_scale: Option<f64>) -> Option<u32> {
    let base = match margin {
        TrimMargin::Px(px) => px as f64,
        TrimMargin::Mm(mm) => (mm / 25.4) * (dpi.max(1) as f64),
        TrimMargin::Cm(cm) => (cm / 2.54) * (dpi.max(1) as f64),
        TrimMargin::Percent(_) => return None,
    };
    let scaled = match pad_scale {
        Some(s) => base * s.clamp(0.0, 1.0),
        None => base,
    };
    Some(scaled.round().max(0.0) as u32)
}

pub(crate) fn plan_trim_fit(
    bbox_w: u32,
    bbox_h: u32,
    size: &crate::Size,
    margin: TrimMargin,
    dpi: u32,
    pad_scale: Option<f64>,
) -> Result<FitPlan> {
    let bw = bbox_w.max(1);
    let bh = bbox_h.max(1);
    let b_long = bw.max(bh);
    let fixed_pad = resolve_fixed_pad_px(margin, dpi, pad_scale);
    let auto_scaled = pad_scale.is_some();

    match size {
        crate::Size::Percent(p) => {
            let p = (*p).max(0.0);
            let iw_f = (bw as f64 * p).round();
            let ih_f = (bh as f64 * p).round();
            if !iw_f.is_finite()
                || !ih_f.is_finite()
                || iw_f > MAX_CANVAS_DIM as f64
                || ih_f > MAX_CANVAS_DIM as f64
            {
                let dw = if iw_f.is_finite() && iw_f >= 0.0 && iw_f <= u32::MAX as f64 {
                    iw_f as u32
                } else {
                    u32::MAX
                };
                let dh = if ih_f.is_finite() && ih_f >= 0.0 && ih_f <= u32::MAX as f64 {
                    ih_f as u32
                } else {
                    u32::MAX
                };
                bail!(
                    "Target image dimensions {}×{} exceed the {} px limit",
                    dw,
                    dh,
                    MAX_CANVAS_DIM
                );
            }
            let inner_w = (iw_f as u32).max(1);
            let inner_h = (ih_f as u32).max(1);
            let pad = match fixed_pad {
                Some(px) => px,
                None => match margin {
                    TrimMargin::Percent(pct) => {
                        ((inner_w.max(inner_h) as f64 * pct / 100.0).round().max(0.0)) as u32
                    }
                    _ => unreachable!(),
                },
            };
            let out_w = checked_padded_dim(inner_w, pad);
            let out_h = checked_padded_dim(inner_h, pad);
            check_canvas_dims(out_w, out_h)?;
            Ok(FitPlan {
                out_w,
                out_h,
                inner_w,
                inner_h,
                dst_x: pad,
                dst_y: pad,
                pad,
            })
        }
        crate::Size::Width(w_target) => {
            let tw = (*w_target).max(1);
            if let Some(p) = fixed_pad {
                let pad = if (p as u64).saturating_mul(2) >= tw as u64 {
                    if auto_scaled {
                        tw.saturating_sub(1) / 2
                    } else {
                        return Err(trim_margin_too_large_err(p, &tw.to_string()));
                    }
                } else {
                    p
                };
                let inner_w = tw - 2 * pad;
                let inner_h = scaled_dim_checked(bh, inner_w as f64 / bw as f64, tw, true)?;
                let out_w = tw;
                let out_h = checked_padded_dim(inner_h, pad);
                check_canvas_dims(out_w, out_h)?;
                Ok(FitPlan {
                    out_w,
                    out_h,
                    inner_w,
                    inner_h,
                    dst_x: pad,
                    dst_y: pad,
                    pad,
                })
            } else {
                let pct = match margin {
                    TrimMargin::Percent(pct) => pct,
                    _ => unreachable!(),
                };
                let src_pad = b_long as f64 * pct / 100.0;
                let comp_w = bw as f64 + 2.0 * src_pad;
                let comp_h = bh as f64 + 2.0 * src_pad;
                let scale = tw as f64 / comp_w;
                let out_w = tw;
                let inner_w = ((bw as f64 * scale).round() as u32).clamp(1, out_w);
                let inner_h = scaled_dim_checked(bh, scale, out_w, true)?;
                let out_h = scaled_f64_checked(comp_h, scale, out_w, true)?.max(inner_h);
                check_canvas_dims(out_w, out_h)?;
                let dst_x = (out_w - inner_w) / 2;
                let dst_y = (out_h - inner_h) / 2;
                let pad = ((src_pad * scale).round().max(0.0) as u32)
                    .min(dst_x)
                    .min(dst_y);
                Ok(FitPlan {
                    out_w,
                    out_h,
                    inner_w,
                    inner_h,
                    dst_x,
                    dst_y,
                    pad,
                })
            }
        }
        crate::Size::Height(h_target) => {
            let th = (*h_target).max(1);
            if let Some(p) = fixed_pad {
                let pad = if (p as u64).saturating_mul(2) >= th as u64 {
                    if auto_scaled {
                        th.saturating_sub(1) / 2
                    } else {
                        return Err(trim_margin_too_large_err(p, &th.to_string()));
                    }
                } else {
                    p
                };
                let inner_h = th - 2 * pad;
                let inner_w = scaled_dim_checked(bw, inner_h as f64 / bh as f64, th, false)?;
                let out_w = checked_padded_dim(inner_w, pad);
                let out_h = th;
                check_canvas_dims(out_w, out_h)?;
                Ok(FitPlan {
                    out_w,
                    out_h,
                    inner_w,
                    inner_h,
                    dst_x: pad,
                    dst_y: pad,
                    pad,
                })
            } else {
                let pct = match margin {
                    TrimMargin::Percent(pct) => pct,
                    _ => unreachable!(),
                };
                let src_pad = b_long as f64 * pct / 100.0;
                let comp_w = bw as f64 + 2.0 * src_pad;
                let comp_h = bh as f64 + 2.0 * src_pad;
                let scale = th as f64 / comp_h;
                let out_h = th;
                let inner_h = ((bh as f64 * scale).round() as u32).clamp(1, out_h);
                let inner_w = scaled_dim_checked(bw, scale, out_h, false)?;
                let out_w = scaled_f64_checked(comp_w, scale, out_h, false)?.max(inner_w);
                check_canvas_dims(out_w, out_h)?;
                let dst_x = (out_w - inner_w) / 2;
                let dst_y = (out_h - inner_h) / 2;
                let pad = ((src_pad * scale).round().max(0.0) as u32)
                    .min(dst_x)
                    .min(dst_y);
                Ok(FitPlan {
                    out_w,
                    out_h,
                    inner_w,
                    inner_h,
                    dst_x,
                    dst_y,
                    pad,
                })
            }
        }
        crate::Size::LongEdge(l_target) | crate::Size::MaxLongEdge(l_target) => {
            let tl = (*l_target).max(1);
            let is_max = matches!(size, crate::Size::MaxLongEdge(_));
            if let Some(p) = fixed_pad {
                let pad = if (p as u64).saturating_mul(2) >= tl as u64 {
                    if auto_scaled {
                        tl.saturating_sub(1) / 2
                    } else {
                        return Err(trim_margin_too_large_err(p, &tl.to_string()));
                    }
                } else {
                    p
                };
                if is_max
                    && (b_long as u64).saturating_add((pad as u64).saturating_mul(2))
                        <= tl as u64
                {
                    let out_w = checked_padded_dim(bw, pad);
                    let out_h = checked_padded_dim(bh, pad);
                    check_canvas_dims(out_w, out_h)?;
                    return Ok(FitPlan {
                        out_w,
                        out_h,
                        inner_w: bw,
                        inner_h: bh,
                        dst_x: pad,
                        dst_y: pad,
                        pad,
                    });
                }
                let inner_long = tl - 2 * pad;
                let (inner_w, inner_h) = if bw >= bh {
                    let ih = ((bh as f64 * (inner_long as f64 / bw as f64)).round() as u32)
                        .clamp(1, inner_long);
                    (inner_long, ih)
                } else {
                    let iw = ((bw as f64 * (inner_long as f64 / bh as f64)).round() as u32)
                        .clamp(1, inner_long);
                    (iw, inner_long)
                };
                let out_w = checked_padded_dim(inner_w, pad);
                let out_h = checked_padded_dim(inner_h, pad);
                check_canvas_dims(out_w, out_h)?;
                Ok(FitPlan {
                    out_w,
                    out_h,
                    inner_w,
                    inner_h,
                    dst_x: pad,
                    dst_y: pad,
                    pad,
                })
            } else {
                let pct = match margin {
                    TrimMargin::Percent(pct) => pct,
                    _ => unreachable!(),
                };
                let natural_pad = ((b_long as f64 * pct / 100.0).round().max(0.0)) as u32;
                if is_max
                    && (b_long as u64).saturating_add((natural_pad as u64).saturating_mul(2))
                        <= tl as u64
                {
                    let out_w = checked_padded_dim(bw, natural_pad);
                    let out_h = checked_padded_dim(bh, natural_pad);
                    check_canvas_dims(out_w, out_h)?;
                    return Ok(FitPlan {
                        out_w,
                        out_h,
                        inner_w: bw,
                        inner_h: bh,
                        dst_x: natural_pad,
                        dst_y: natural_pad,
                        pad: natural_pad,
                    });
                }
                let src_pad = b_long as f64 * pct / 100.0;
                let comp_w = bw as f64 + 2.0 * src_pad;
                let comp_h = bh as f64 + 2.0 * src_pad;
                let scale = tl as f64 / comp_w.max(comp_h);
                let (out_w, out_h) = if bw >= bh {
                    (tl, ((comp_h * scale).round() as u32).clamp(1, tl))
                } else {
                    (((comp_w * scale).round() as u32).clamp(1, tl), tl)
                };
                let inner_w = ((bw as f64 * scale).round() as u32).clamp(1, out_w);
                let inner_h = ((bh as f64 * scale).round() as u32).clamp(1, out_h);
                check_canvas_dims(out_w, out_h)?;
                let dst_x = (out_w - inner_w) / 2;
                let dst_y = (out_h - inner_h) / 2;
                let pad = ((src_pad * scale).round().max(0.0) as u32)
                    .min(dst_x)
                    .min(dst_y);
                Ok(FitPlan {
                    out_w,
                    out_h,
                    inner_w,
                    inner_h,
                    dst_x,
                    dst_y,
                    pad,
                })
            }
        }
        crate::Size::Dimensions(w_target, h_target) => {
            let tw = (*w_target).max(1);
            let th = (*h_target).max(1);
            check_canvas_dims(tw, th)?;
            if let Some(p) = fixed_pad {
                let pad = if (p as u64).saturating_mul(2) >= tw as u64
                    || (p as u64).saturating_mul(2) >= th as u64
                {
                    if auto_scaled {
                        tw.min(th).saturating_sub(1) / 2
                    } else {
                        return Err(trim_margin_too_large_err(p, &format!("{tw}×{th}")));
                    }
                } else {
                    p
                };
                let avail_w = tw - 2 * pad;
                let avail_h = th - 2 * pad;
                let scale = (avail_w as f64 / bw as f64).min(avail_h as f64 / bh as f64);
                let inner_w = ((bw as f64 * scale).round() as u32).clamp(1, avail_w);
                let inner_h = ((bh as f64 * scale).round() as u32).clamp(1, avail_h);
                let dst_x = (tw - inner_w) / 2;
                let dst_y = (th - inner_h) / 2;
                Ok(FitPlan {
                    out_w: tw,
                    out_h: th,
                    inner_w,
                    inner_h,
                    dst_x,
                    dst_y,
                    pad,
                })
            } else {
                let pct = match margin {
                    TrimMargin::Percent(pct) => pct,
                    _ => unreachable!(),
                };
                let src_pad = b_long as f64 * pct / 100.0;
                let comp_w = bw as f64 + 2.0 * src_pad;
                let comp_h = bh as f64 + 2.0 * src_pad;
                let scale = (tw as f64 / comp_w).min(th as f64 / comp_h);
                let inner_w = ((bw as f64 * scale).round() as u32).clamp(1, tw);
                let inner_h = ((bh as f64 * scale).round() as u32).clamp(1, th);
                let dst_x = (tw - inner_w) / 2;
                let dst_y = (th - inner_h) / 2;
                let pad = ((src_pad * scale).round().max(0.0) as u32)
                    .min(dst_x)
                    .min(dst_y);
                Ok(FitPlan {
                    out_w: tw,
                    out_h: th,
                    inner_w,
                    inner_h,
                    dst_x,
                    dst_y,
                    pad,
                })
            }
        }
    }
}

fn detect_soft_bleed_sides<T: Copy>(
    raw: &[T],
    w: usize,
    h: usize,
    stride: usize,
    alpha_off: usize,
    bbox: (u32, u32, u32, u32),
    has_soft: impl Fn(T) -> bool,
) -> [bool; 4] {
    let (min_x, min_y, max_x, max_y) = (
        bbox.0 as usize,
        bbox.1 as usize,
        bbox.2 as usize,
        bbox.3 as usize,
    );
    let row_stride = w * stride;
    let left = min_x > 0
        && (min_y..=max_y).any(|y| has_soft(raw[y * row_stride + (min_x - 1) * stride + alpha_off]));
    let right = max_x + 1 < w
        && (min_y..=max_y).any(|y| has_soft(raw[y * row_stride + (max_x + 1) * stride + alpha_off]));
    let top = min_y > 0
        && (min_x..=max_x).any(|x| has_soft(raw[(min_y - 1) * row_stride + x * stride + alpha_off]));
    let bottom = max_y + 1 < h
        && (min_x..=max_x).any(|x| has_soft(raw[(max_y + 1) * row_stride + x * stride + alpha_off]));
    [left, right, top, bottom]
}

struct BboxScan {
    bbox: (u32, u32, u32, u32),
    soft_sides: [bool; 4],
    #[cfg(test)]
    scratch_cap_bytes: u64,
}

fn scan_bbox_and_soft(
    img: &DynamicImage,
    max_bytes: u64,
    reserve: &mut impl FnMut(u64) -> Result<()>,
) -> Result<Option<BboxScan>> {
    scan_image_bbox(img, true, max_bytes, reserve)
}

/// Estimates peak RAM in bytes held during a `fast_image_resize 6.1.0` convolution resize with an
/// explicit source crop box `(crop_left, crop_top, crop_w, crop_h)`:
/// - live `src` buffer (`src_w × src_h × bpp`),
/// - premultiplication copy (`alpha_buffer`, same size as `src`, ONLY when `has_alpha`),
/// - intermediate 2-pass separable convolution buffer (`convolution_buffer`), allocated whenever
///   BOTH horizontal and vertical passes run (per `fast_image_resize 6.1.0` `src/resizer.rs:378-455`:
///   `need_h = crop_w != dst_w || crop_left != crop_left.round()`,
///   `need_v = crop_h != dst_h || crop_top != crop_top.round()`):
///   `u8` runs vertical pass first (`<= ceil(crop_w) × dst_h`), while `u16`/`f32` runs horizontal
///   pass first (`<= dst_w × ceil(crop_h)`); taking `max(ceil(crop_w) × dst_h, dst_w × ceil(crop_h))`
///   upper-bounds both paths,
/// - live `dst` buffer (`dst_w × dst_h × bpp`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn resize_peak_bytes_cropped(
    src_w: u32,
    src_h: u32,
    crop_left: f64,
    crop_top: f64,
    crop_w: f64,
    crop_h: f64,
    dst_w: u32,
    dst_h: u32,
    bpp: u64,
    has_alpha: bool,
) -> u64 {
    let bpp = bpp.max(1);
    let src_bytes = (src_w as u64)
        .saturating_mul(src_h as u64)
        .saturating_mul(bpp);
    let dst_bytes = (dst_w as u64)
        .saturating_mul(dst_h as u64)
        .saturating_mul(bpp);
    let premul_bytes = if has_alpha { src_bytes } else { 0 };
    let need_h = crop_w != dst_w as f64 || crop_left != crop_left.round();
    let need_v = crop_h != dst_h as f64 || crop_top != crop_top.round();
    let conv_bytes = if need_h && need_v {
        // fast_image_resize default ResizeOptions uses Lanczos3 (support = 3.0) with
        // adaptive_kernel_size = true. Mirror precompute_coefficients() support bounds
        // [floor(in_center(0) - r), ceil(in_center(dst - 1) + r)] clamped to [0, src_len].
        let support_span = |src_len: u32, crop_start: f64, crop_len: f64, dst_len: u32| -> u64 {
            if src_len == 0 || dst_len == 0 {
                return 0;
            }
            if !crop_start.is_finite() || !crop_len.is_finite() || crop_len <= 0.0 {
                return src_len as u64;
            }
            let in1 = crop_start + crop_len;
            let scale = (in1 - crop_start) / dst_len as f64;
            if !scale.is_finite() || scale <= 0.0 {
                return src_len as u64;
            }
            let radius = 3.0 * scale.max(1.0);
            let first_center = crop_start + 0.5 * scale;
            let last_center = crop_start + ((dst_len - 1) as f64 + 0.5) * scale;
            let min_idx = (first_center - radius).floor().clamp(0.0, src_len as f64) as u64;
            let max_idx = (last_center + radius).ceil().clamp(0.0, src_len as f64) as u64;
            max_idx.saturating_sub(min_idx).clamp(1, src_len as u64)
        };
        let cw = support_span(src_w, crop_left, crop_w, dst_w);
        let ch = support_span(src_h, crop_top, crop_h, dst_h);
        let v_first = cw.saturating_mul(dst_h as u64);
        let h_first = (dst_w as u64).saturating_mul(ch);
        // fast_image_resize runs vertical-first only when P::components_is_u8() (bpp <= 4);
        // wider pixel types (u16x3/u16x4/f32x2..4, bpp > 4) always run horizontal-first.
        let conv_px = if bpp > 4 { h_first } else { v_first.max(h_first) };
        conv_px.saturating_mul(bpp)
    } else {
        0
    };
    src_bytes
        .saturating_add(premul_bytes)
        .saturating_add(conv_bytes)
        .saturating_add(dst_bytes)
}

/// Convenience wrapper for full-frame resizes without cropping or sub-pixel offset.
pub(crate) fn resize_peak_bytes(
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    bpp: u64,
    has_alpha: bool,
) -> u64 {
    resize_peak_bytes_cropped(
        src_w,
        src_h,
        0.0,
        0.0,
        src_w as f64,
        src_h as f64,
        dst_w,
        dst_h,
        bpp,
        has_alpha,
    )
}

fn downscale_alpha_to_8bit(img: DynamicImage) -> DynamicImage {
    match img.color() {
        image::ColorType::La16 => DynamicImage::ImageLumaA8(img.to_luma_alpha8()),
        image::ColorType::Rgba16 | image::ColorType::Rgba32F => {
            DynamicImage::ImageRgba8(img.to_rgba8())
        }
        _ => img,
    }
}

fn alloc_zeroed_vec<T: Copy + Default>(
    w: u32,
    h: u32,
    channels: usize,
    peak: u64,
    max_bytes: u64,
) -> Result<Vec<T>> {
    let total_elems = (w as usize)
        .checked_mul(h as usize)
        .and_then(|px| px.checked_mul(channels))
        .ok_or_else(|| crate::mem_too_large_err(peak, max_bytes))?;
    let mut dst = Vec::new();
    dst.try_reserve_exact(total_elems)
        .map_err(|_| crate::mem_too_large_err(peak, max_bytes))?;
    dst.resize(total_elems, T::default());
    Ok(dst)
}

fn alloc_zeroed_dynamic(
    w: u32,
    h: u32,
    color: image::ColorType,
    peak: u64,
    max_bytes: u64,
) -> Result<DynamicImage> {
    match color {
        image::ColorType::Rgba8 => {
            let buf = alloc_zeroed_vec::<u8>(w, h, 4, peak, max_bytes)?;
            Ok(DynamicImage::ImageRgba8(
                RgbaImage::from_raw(w, h, buf).expect("Rgba8 buffer size mismatch"),
            ))
        }
        image::ColorType::La8 => {
            let buf = alloc_zeroed_vec::<u8>(w, h, 2, peak, max_bytes)?;
            Ok(DynamicImage::ImageLumaA8(
                GrayAlphaImage::from_raw(w, h, buf).expect("LumaA8 buffer size mismatch"),
            ))
        }
        image::ColorType::Rgba16 => {
            let buf = alloc_zeroed_vec::<u16>(w, h, 4, peak, max_bytes)?;
            Ok(DynamicImage::ImageRgba16(
                ImageBuffer::<Rgba<u16>, Vec<u16>>::from_raw(w, h, buf)
                    .expect("Rgba16 buffer size mismatch"),
            ))
        }
        image::ColorType::La16 => {
            let buf = alloc_zeroed_vec::<u16>(w, h, 2, peak, max_bytes)?;
            Ok(DynamicImage::ImageLumaA16(
                ImageBuffer::<LumaA<u16>, Vec<u16>>::from_raw(w, h, buf)
                    .expect("LumaA16 buffer size mismatch"),
            ))
        }
        image::ColorType::Rgba32F => {
            let buf = alloc_zeroed_vec::<f32>(w, h, 4, peak, max_bytes)?;
            Ok(DynamicImage::ImageRgba32F(
                Rgba32FImage::from_raw(w, h, buf).expect("Rgba32F buffer size mismatch"),
            ))
        }
        _ => Ok(DynamicImage::new(w, h, color)),
    }
}

#[derive(Clone, Copy)]
struct SubrectCopy {
    sx0: usize,
    sy0: usize,
    dx0: usize,
    dy0: usize,
    w: usize,
    h: usize,
}

fn copy_subrect<T: Copy>(
    src: &[T],
    src_w: usize,
    dst: &mut [T],
    dst_w: usize,
    channels: usize,
    r: SubrectCopy,
) {
    let src_stride = src_w * channels;
    let dst_stride = dst_w * channels;
    let row_len = r.w * channels;
    let sx_off = r.sx0 * channels;
    let dx_off = r.dx0 * channels;
    for row in 0..r.h {
        let s0 = (r.sy0 + row) * src_stride + sx_off;
        let d0 = (r.dy0 + row) * dst_stride + dx_off;
        dst[d0..d0 + row_len].copy_from_slice(&src[s0..s0 + row_len]);
    }
}

fn copy_dynamic_subrect(src: &DynamicImage, dst: &mut DynamicImage, r: SubrectCopy) {
    if r.w == 0 || r.h == 0 {
        return;
    }
    let src_w = src.width() as usize;
    let dst_w = dst.width() as usize;
    match (src, dst) {
        (DynamicImage::ImageRgba8(s), DynamicImage::ImageRgba8(d)) => {
            copy_subrect(s.as_raw(), src_w, d.as_mut(), dst_w, 4, r);
        }
        (DynamicImage::ImageLumaA8(s), DynamicImage::ImageLumaA8(d)) => {
            copy_subrect(s.as_raw(), src_w, d.as_mut(), dst_w, 2, r);
        }
        (DynamicImage::ImageRgba16(s), DynamicImage::ImageRgba16(d)) => {
            copy_subrect(s.as_raw(), src_w, d.as_mut(), dst_w, 4, r);
        }
        (DynamicImage::ImageLumaA16(s), DynamicImage::ImageLumaA16(d)) => {
            copy_subrect(s.as_raw(), src_w, d.as_mut(), dst_w, 2, r);
        }
        (DynamicImage::ImageRgba32F(s), DynamicImage::ImageRgba32F(d)) => {
            copy_subrect(s.as_raw(), src_w, d.as_mut(), dst_w, 4, r);
        }
        _ => {}
    }
}

fn extract_window(
    img: &DynamicImage,
    win_x0: i64,
    win_y0: i64,
    win_w: u32,
    win_h: u32,
    peak: u64,
    max_bytes: u64,
) -> Result<DynamicImage> {
    let src_w = img.width() as i64;
    let src_h = img.height() as i64;
    let win_x1 = win_x0 + win_w as i64;
    let win_y1 = win_y0 + win_h as i64;

    let copy_sx0 = win_x0.max(0);
    let copy_sy0 = win_y0.max(0);
    let copy_sx1 = win_x1.min(src_w);
    let copy_sy1 = win_y1.min(src_h);
    let copy_w = (copy_sx1 - copy_sx0).max(0) as usize;
    let copy_h = (copy_sy1 - copy_sy0).max(0) as usize;
    let dx0 = (copy_sx0 - win_x0) as usize;
    let dy0 = (copy_sy0 - win_y0) as usize;

    let mut out = alloc_zeroed_dynamic(win_w, win_h, img.color(), peak, max_bytes)?;
    copy_dynamic_subrect(
        img,
        &mut out,
        SubrectCopy {
            sx0: copy_sx0 as usize,
            sy0: copy_sy0 as usize,
            dx0,
            dy0,
            w: copy_w,
            h: copy_h,
        },
    );
    Ok(out)
}

fn blit_into_canvas(
    src: &DynamicImage,
    out_w: u32,
    out_h: u32,
    dst_x: u32,
    dst_y: u32,
    peak: u64,
    max_bytes: u64,
) -> Result<DynamicImage> {
    let mut dst = alloc_zeroed_dynamic(out_w, out_h, src.color(), peak, max_bytes)?;
    copy_dynamic_subrect(
        src,
        &mut dst,
        SubrectCopy {
            sx0: 0,
            sy0: 0,
            dx0: dst_x as usize,
            dy0: dst_y as usize,
            w: src.width() as usize,
            h: src.height() as usize,
        },
    );
    Ok(dst)
}

fn clamp_crop_span(offset: f64, span: f64, limit: f64) -> f64 {
    let mut s = span.min((limit - offset).max(0.0));
    while offset + s > limit && s > 0.0 {
        s = f64::from_bits(s.to_bits() - 1);
    }
    s
}

/// Auto-trims transparent margins around visible pixels and fits the trimmed
/// subject directly into `size` with exact final margins and aspect-fit
/// (`contain`) centering for two-sided sizes (`Dimensions(W, H)`).
///
/// - Images without an alpha channel or fully transparent images are returned
///   unchanged with `handled_resize: false` so the standard resize stage runs.
/// - Preserves 16-bit/32F depth when `opts.downscale_to_8bit` is `false` (PNG);
///   downscales to 8-bit before resizing when `opts.downscale_to_8bit` is `true`.
/// - Uses premultiplied alpha resampling (`fast_image_resize` default) and
///   optional soft-edge bleed when `pad > 0` and semi-transparent edge pixels
///   border `bbox`.
pub(crate) fn trim_and_fit_with_guard(
    mut img: DynamicImage,
    size: &crate::Size,
    opts: TrimFitOptions,
    max_bytes: u64,
    mut reserve: impl FnMut(u64) -> Result<()>,
) -> Result<TrimFitOutcome> {
    if !img.color().has_alpha() || img.width() == 0 || img.height() == 0 {
        return Ok(TrimFitOutcome {
            img,
            handled_resize: false,
            upscale: None,
        });
    }

    let Some(BboxScan {
        bbox, soft_sides, ..
    }) = scan_bbox_and_soft(&img, max_bytes, &mut reserve)?
    else {
        return Ok(TrimFitOutcome {
            img,
            handled_resize: false,
            upscale: None,
        });
    };

    let (min_x, min_y, max_x, max_y) = bbox;
    let bw = max_x - min_x + 1;
    let bh = max_y - min_y + 1;
    let plan = plan_trim_fit(bw, bh, size, opts.margin, opts.dpi, opts.pad_scale)?;

    let upscale = if plan.inner_w > bw || plan.inner_h > bh {
        Some((bw, bh, plan.inner_w, plan.inner_h))
    } else {
        None
    };

    // Downscale 16-bit / 32F to 8-bit before allocating crop/resize/canvas
    // buffers when output format does not preserve high bit depth.
    if opts.downscale_to_8bit {
        let downscaled_bpp: Option<u64> = match img.color() {
            image::ColorType::La16 => Some(2),
            image::ColorType::Rgba16 | image::ColorType::Rgba32F => Some(4),
            _ => None,
        };
        if let Some(dst_bpp) = downscaled_bpp {
            let src_bpp = u64::from(img.color().bytes_per_pixel()).max(1);
            let px = (img.width() as u64).saturating_mul(img.height() as u64);
            let cur_src_bytes = px.saturating_mul(src_bpp);
            let downscaled_8bit_bytes = px.saturating_mul(dst_bpp);
            let downscale_peak = cur_src_bytes.saturating_add(downscaled_8bit_bytes);
            if downscale_peak > max_bytes {
                return Err(crate::mem_too_large_err(downscale_peak, max_bytes));
            }
            reserve(downscale_peak)?;
        }
        img = downscale_alpha_to_8bit(img);
    }

    let bpp = u64::from(img.color().bytes_per_pixel()).max(1);
    let src_w = img.width();
    let src_h = img.height();
    let src_bytes = (src_w as u64)
        .saturating_mul(src_h as u64)
        .saturating_mul(bpp);

    let sx = bw as f64 / plan.inner_w as f64;
    let sy = bh as f64 / plan.inner_h as f64;
    let max_bleed_x = if plan.pad == 0 {
        0
    } else {
        plan.pad
            .min(MAX_BLEED_DST_PX)
            .min((MAX_BLEED_SRC_PX / sx).floor() as u32)
    };
    let max_bleed_y = if plan.pad == 0 {
        0
    } else {
        plan.pad
            .min(MAX_BLEED_DST_PX)
            .min((MAX_BLEED_SRC_PX / sy).floor() as u32)
    };

    let mut bleed_l = if soft_sides[0] {
        max_bleed_x.min(plan.dst_x)
    } else {
        0
    };
    let mut bleed_r = if soft_sides[1] {
        max_bleed_x.min(plan.out_w - plan.dst_x - plan.inner_w)
    } else {
        0
    };
    let mut bleed_t = if soft_sides[2] {
        max_bleed_y.min(plan.dst_y)
    } else {
        0
    };
    let mut bleed_b = if soft_sides[3] {
        max_bleed_y.min(plan.out_h - plan.dst_y - plan.inner_h)
    } else {
        0
    };

    // Fast path: 1:1 subject scale (no resize needed) -> direct blit into target canvas.
    if plan.inner_w == bw && plan.inner_h == bh {
        let win_x0 = min_x as i64 - bleed_l as i64;
        let win_y0 = min_y as i64 - bleed_t as i64;
        let copy_w = bw + bleed_l + bleed_r;
        let copy_h = bh + bleed_t + bleed_b;
        let dst_x0 = plan.dst_x - bleed_l;
        let dst_y0 = plan.dst_y - bleed_t;

        // If the source canvas already matches the target canvas and placement
        // with no cropping/padding needed (e.g. tight crop already exact), return as-is.
        if bleed_l == 0
            && bleed_r == 0
            && bleed_t == 0
            && bleed_b == 0
            && plan.out_w == src_w
            && plan.out_h == src_h
            && min_x == plan.dst_x
            && min_y == plan.dst_y
            && plan.pad == 0
        {
            return Ok(TrimFitOutcome {
                img,
                handled_resize: true,
                upscale: None,
            });
        }

        let dst_bytes = (plan.out_w as u64)
            .checked_mul(plan.out_h as u64)
            .and_then(|px| px.checked_mul(bpp))
            .ok_or_else(|| crate::mem_too_large_err(u64::MAX, max_bytes))?;
        let peak = src_bytes.saturating_add(dst_bytes);
        if dst_bytes > max_bytes || peak > max_bytes {
            return Err(crate::mem_too_large_err(peak, max_bytes));
        }
        reserve(peak)?;

        let mut dst = alloc_zeroed_dynamic(plan.out_w, plan.out_h, img.color(), peak, max_bytes)?;
        let copy_sx0 = win_x0.max(0);
        let copy_sy0 = win_y0.max(0);
        let copy_sx1 = (win_x0 + copy_w as i64).min(src_w as i64);
        let copy_sy1 = (win_y0 + copy_h as i64).min(src_h as i64);
        let cw = (copy_sx1 - copy_sx0).max(0) as usize;
        let ch = (copy_sy1 - copy_sy0).max(0) as usize;
        let dx = (dst_x0 as i64 + (copy_sx0 - win_x0)) as usize;
        let dy = (dst_y0 as i64 + (copy_sy0 - win_y0)) as usize;

        copy_dynamic_subrect(
            &img,
            &mut dst,
            SubrectCopy {
                sx0: copy_sx0 as usize,
                sy0: copy_sy0 as usize,
                dx0: dx,
                dy0: dy,
                w: cw,
                h: ch,
            },
        );
        return Ok(TrimFitOutcome {
            img: dst,
            handled_resize: true,
            upscale: None,
        });
    }

    // Compute source crop box with soft-edge bleed (ensuring win_w/win_h stay within MAX_CANVAS_DIM).
    let compute_win = |bl: u32, br: u32, bt: u32, bb: u32| {
        let rw = plan.inner_w + bl + br;
        let rh = plan.inner_h + bt + bb;
        let sl = min_x as f64 - (bl as f64) * sx;
        let st = min_y as f64 - (bt as f64) * sy;
        let scw = (rw as f64) * sx;
        let sch = (rh as f64) * sy;
        let wx0 = sl.floor() as i64;
        let wy0 = st.floor() as i64;
        let wx1 = (sl + scw).ceil() as i64;
        let wy1 = (st + sch).ceil() as i64;
        let ww = (wx1 - wx0).max(1) as u32;
        let wh = (wy1 - wy0).max(1) as u32;
        (rw, rh, sl, st, scw, sch, wx0, wy0, ww, wh)
    };

    let (mut res_w, mut res_h, mut src_left, mut src_top, mut src_crop_w, mut src_crop_h, mut win_x0, mut win_y0, mut win_w, mut win_h) =
        compute_win(bleed_l, bleed_r, bleed_t, bleed_b);
    if win_w > MAX_CANVAS_DIM {
        bleed_l = 0;
        bleed_r = 0;
        (res_w, res_h, src_left, src_top, src_crop_w, src_crop_h, win_x0, win_y0, win_w, win_h) =
            compute_win(bleed_l, bleed_r, bleed_t, bleed_b);
    }
    if win_h > MAX_CANVAS_DIM {
        bleed_t = 0;
        bleed_b = 0;
        (res_w, res_h, src_left, src_top, src_crop_w, src_crop_h, win_x0, win_y0, win_w, win_h) =
            compute_win(bleed_l, bleed_r, bleed_t, bleed_b);
    }

    check_canvas_dims(win_w, win_h)?;
    check_canvas_dims(res_w, res_h)?;

    let win_bytes = (win_w as u64)
        .checked_mul(win_h as u64)
        .and_then(|px| px.checked_mul(bpp))
        .ok_or_else(|| crate::mem_too_large_err(u64::MAX, max_bytes))?;
    let res_bytes = (res_w as u64)
        .checked_mul(res_h as u64)
        .and_then(|px| px.checked_mul(bpp))
        .ok_or_else(|| crate::mem_too_large_err(u64::MAX, max_bytes))?;
    let dst_bytes = (plan.out_w as u64)
        .checked_mul(plan.out_h as u64)
        .and_then(|px| px.checked_mul(bpp))
        .ok_or_else(|| crate::mem_too_large_err(u64::MAX, max_bytes))?;

    let crop_left = (src_left - win_x0 as f64).clamp(0.0, (win_w as f64 - 1e-6).max(0.0));
    let crop_top = (src_top - win_y0 as f64).clamp(0.0, (win_h as f64 - 1e-6).max(0.0));
    let crop_w = clamp_crop_span(crop_left, src_crop_w, win_w as f64);
    let crop_h = clamp_crop_span(crop_top, src_crop_h, win_h as f64);

    let needs_canvas = res_w != plan.out_w || res_h != plan.out_h;
    // Live memory peaks across the 3 phases:
    //   1) extract_window: src + win_buf
    //   2) resize (src dropped): win_buf + premul(win_buf) + conv_buf + resized
    //   3) blit to canvas (win_buf dropped): resized + dst
    let peak_extract = src_bytes.saturating_add(win_bytes);
    let peak_resize = resize_peak_bytes_cropped(
        win_w,
        win_h,
        crop_left,
        crop_top,
        crop_w,
        crop_h,
        res_w,
        res_h,
        bpp,
        img.color().has_alpha(),
    );
    let peak_canvas = if needs_canvas {
        res_bytes.saturating_add(dst_bytes)
    } else {
        res_bytes
    };
    let peak = peak_extract.max(peak_resize).max(peak_canvas);
    if dst_bytes > max_bytes || peak > max_bytes {
        return Err(crate::mem_too_large_err(peak, max_bytes));
    }
    reserve(peak)?;

    let color = img.color();
    let win_buf = extract_window(&img, win_x0, win_y0, win_w, win_h, peak, max_bytes)?;
    drop(img);

    let resized = if win_buf.pixel_type().is_some() {
        let mut dst = alloc_zeroed_dynamic(res_w, res_h, color, peak, max_bytes)?;
        let resize_opts = ResizeOptions::new().crop(crop_left, crop_top, crop_w, crop_h);
        let mut resizer = Resizer::new();
        if resizer.resize(&win_buf, &mut dst, &resize_opts).is_ok() {
            dst
        } else {
            drop(resizer);
            drop(dst);
            let fallback_peak = win_bytes.saturating_add(res_bytes);
            if fallback_peak > max_bytes {
                return Err(crate::mem_too_large_err(fallback_peak, max_bytes));
            }
            reserve(fallback_peak)?;
            win_buf.resize_exact(res_w, res_h, image::imageops::FilterType::Lanczos3)
        }
    } else {
        let fallback_peak = win_bytes.saturating_add(res_bytes);
        if fallback_peak > max_bytes {
            return Err(crate::mem_too_large_err(fallback_peak, max_bytes));
        }
        reserve(fallback_peak)?;
        win_buf.resize_exact(res_w, res_h, image::imageops::FilterType::Lanczos3)
    };
    drop(win_buf);

    let final_img = if needs_canvas {
        let place_x = plan.dst_x - bleed_l;
        let place_y = plan.dst_y - bleed_t;
        blit_into_canvas(&resized, plan.out_w, plan.out_h, place_x, place_y, peak, max_bytes)?
    } else {
        resized
    };

    Ok(TrimFitOutcome {
        img: final_img,
        handled_resize: true,
        upscale,
    })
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

        assert_eq!(parse_trim_margin("1cm").unwrap(), TrimMargin::Cm(1.0));
        assert_eq!(parse_trim_margin("0.5cm").unwrap(), TrimMargin::Cm(0.5));
        assert_eq!(parse_trim_margin("5CM").unwrap(), TrimMargin::Cm(5.0));
        assert_eq!(parse_trim_margin("50cm").unwrap(), TrimMargin::Cm(50.0));
        assert_eq!(parse_trim_margin("0cm").unwrap(), TrimMargin::Px(0));

        assert_eq!(TrimMargin::Px(0).suffix_token(), "trim0");
        assert_eq!(TrimMargin::Px(20).suffix_token(), "trim20");
        assert_eq!(TrimMargin::Percent(5.0).suffix_token(), "trim5p");
        assert_eq!(TrimMargin::Percent(2.5).suffix_token(), "trim2.5p");
        assert_eq!(TrimMargin::Mm(5.0).suffix_token(), "trim5mm");
        assert_eq!(TrimMargin::Cm(1.0).suffix_token(), "trim1cm");
        assert_eq!(TrimMargin::Cm(0.5).suffix_token(), "trim0.5cm");

        assert_eq!(TrimMargin::Px(0).format_banner(), "0 px");
        assert_eq!(TrimMargin::Px(20).format_banner(), "20 px");
        assert_eq!(TrimMargin::Percent(2.5).format_banner(), "2.5%");
        assert_eq!(TrimMargin::Mm(5.0).format_banner(), "5 mm");
        assert_eq!(TrimMargin::Cm(1.0).format_banner(), "1 cm");
        assert_eq!(TrimMargin::Cm(0.5).format_banner(), "0.5 cm");
    }

    #[test]
    fn parse_trim_margin_rejects_invalid_negative_and_oversized_values() {
        for bad in [
            "",
            "   ",
            "-1",
            "-5%",
            "-5mm",
            "-1cm",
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
            "50.1cm",
            "51cm",
            "NaN",
            "nan%",
            "inf%",
            "1e2%",
            ".5%",
            "5.%",
            "1.2.3%",
            "5in",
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
        // 0.5cm @ 300 DPI = (0.5 / 2.54) * 300 = 59.055 -> 59 px
        assert_eq!(TrimMargin::Cm(0.5).resolve_pad_px(100, 200, 300), 59);
        // 1cm @ 300 DPI = (1.0 / 2.54) * 300 = 118.11 -> 118 px
        assert_eq!(TrimMargin::Cm(1.0).resolve_pad_px(100, 200, 300), 118);
        // 0.5cm @ 150 DPI = 29.527 -> 30 px
        assert_eq!(TrimMargin::Cm(0.5).resolve_pad_px(100, 200, 150), 30);
        // 2% of long side 500 = 10 px
        assert_eq!(TrimMargin::Percent(2.0).resolve_pad_px(200, 500, 300), 10);
        // 2.5% of long side 400 = 10 px
        assert_eq!(TrimMargin::Percent(2.5).resolve_pad_px(400, 100, 300), 10);
    }

    #[test]
    fn cli_trim_value_distinguishes_margins_from_paths() {
        for val in [
            "0", "20", "20px", "5%", "5pct", "5p", "2.5%", "5mm", "1cm", "0.5cm", "5cm",
            "-5", "99999", "200%", "2.5px", "5in", "2,5%", "10pt",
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
        // Low sub-weak background haze (alpha 1..=15) across the whole frame is ignored even when adjacent.
        for y in 0..80 {
            for x in 0..100 {
                let noise = ((x + y) % 15 + 1) as u8;
                rgba.put_pixel(x, y, Rgba([10, 20, 30, noise]));
            }
        }
        // Detached noise up to 127 (including typical BEN2 corner spikes 47/74 and upper bound 127) must be ignored.
        rgba.put_pixel(0, 0, Rgba([10, 20, 30, 47]));
        rgba.put_pixel(99, 0, Rgba([10, 20, 30, 74]));
        rgba.put_pixel(99, 79, Rgba([10, 20, 30, 127]));
        rgba.put_pixel(10, 70, Rgba([10, 20, 30, 120]));
        // Solid object in [30..=49, 20..=39] -> 20x20, with connected soft halo (alpha=16) at (29, 25)
        // and bottom-right corner at alpha=16 connected to strong core.
        for y in 20..=39 {
            for x in 30..=49 {
                rgba.put_pixel(x, y, Rgba([255, 0, 0, 200]));
            }
        }
        rgba.put_pixel(49, 39, Rgba([255, 0, 0, 16]));
        // Connected soft shadow/halo >= 16 at (29, 25) becomes part of bbox: x in [29..=49] (21px), y in [20..=39] (20px).
        rgba.put_pixel(29, 25, Rgba([255, 0, 0, 16]));
        // Adjacent sub-weak fringe (alpha = 15) at (28, 25) is outside bbox, yet preserved in padding.
        rgba.put_pixel(28, 25, Rgba([255, 0, 0, 15]));

        let out = trim_image(DynamicImage::ImageRgba8(rgba), TrimMargin::Px(5), 300).unwrap();
        let out_rgba = out.as_rgba8().expect("stays Rgba8");
        assert_eq!((out_rgba.width(), out_rgba.height()), (31, 30));
        // Object bbox starts at x=29 -> dst x=5; solid core starts at x=30 -> dst x=6.
        assert_eq!(out_rgba.get_pixel(5, 10).0, [255, 0, 0, 16]);
        assert_eq!(out_rgba.get_pixel(6, 5).0, [255, 0, 0, 200]);
        assert_eq!(out_rgba.get_pixel(25, 24).0, [255, 0, 0, 16]);
        // Sub-weak fringe (alpha=15) survives inside the 5px transparent margin at (4, 10).
        assert_eq!(out_rgba.get_pixel(4, 10).0, [255, 0, 0, 15]);
        assert!(out_rgba.get_pixel(0, 0).0[3] < ALPHA_WEAK_U8);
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
        la.put_pixel(0, 0, LumaA([200, 47])); // detached corner noise -> ignored
        la.put_pixel(2, 2, LumaA([200, 127])); // detached below strong seed -> ignored
        for y in 10..=19 {
            for x in 12..=21 {
                la.put_pixel(x, y, LumaA([180, 128])); // strong seed core
            }
        }
        la.put_pixel(21, 19, LumaA([180, 16])); // connected weak edge pixel
        let out_la = trim_image(DynamicImage::ImageLumaA8(la), TrimMargin::Px(0), 300).unwrap();
        let la_buf = out_la.as_luma_alpha8().expect("stays LumaA8");
        assert_eq!((la_buf.width(), la_buf.height()), (10, 10));
        assert_eq!(la_buf.get_pixel(0, 0).0, [180, 128]);
        assert_eq!(la_buf.get_pixel(9, 9).0, [180, 16]);

        // Rgba16 preserves 16-bit depth and expands symmetrically
        let mut rgba16 = ImageBuffer::<Rgba<u16>, Vec<u16>>::from_pixel(30, 30, Rgba([0, 0, 0, 0]));
        rgba16.put_pixel(0, 0, Rgba([1000, 2000, 3000, ALPHA_STRONG_U16 - 1])); // detached < strong -> ignored
        for y in 20..=29 {
            for x in 0..=9 {
                rgba16.put_pixel(x, y, Rgba([50000, 40000, 30000, ALPHA_STRONG_U16]));
            }
        }
        rgba16.put_pixel(9, 29, Rgba([50000, 40000, 30000, ALPHA_WEAK_U16]));
        let out16 = trim_image(DynamicImage::ImageRgba16(rgba16), TrimMargin::Px(4), 300).unwrap();
        let buf16 = out16.as_rgba16().expect("preserves 16-bit Rgba16 depth");
        assert_eq!((buf16.width(), buf16.height()), (18, 18));
        assert_eq!(buf16.get_pixel(0, 0).0, [0, 0, 0, 0]);
        assert_eq!(buf16.get_pixel(4, 4).0, [50000, 40000, 30000, ALPHA_STRONG_U16]);
        assert_eq!(buf16.get_pixel(13, 13).0, [50000, 40000, 30000, ALPHA_WEAK_U16]);
        assert_eq!(buf16.get_pixel(13, 14).0, [0, 0, 0, 0]);
    }

    #[test]
    fn transparent_and_opaque_non_alpha_images_return_unchanged() {
        // Fully transparent Rgba8 (with sub-weak haze < 16)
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

    #[test]
    fn plan_trim_fit_exact_geometry_across_size_variants() {
        // 1) w20cm (2362 px) + 5mm @ 300 DPI (59 px) on 200x100 subject.
        let p_w = plan_trim_fit(
            200,
            100,
            &crate::Size::Width(2362),
            TrimMargin::Mm(5.0),
            300,
            None,
        )
        .unwrap();
        assert_eq!(p_w.out_w, 2362);
        assert_eq!(p_w.pad, 59);
        assert_eq!(p_w.inner_w, 2244);
        assert_eq!(p_w.inner_h, 1122);
        assert_eq!(p_w.out_h, 1122 + 2 * 59);
        assert_eq!((p_w.dst_x, p_w.dst_y), (59, 59));

        // 1b) Equivalent w200mm (2362 px) + 0.5cm @ 300 DPI (59 px) gives identical plan.
        let p_w_cm = plan_trim_fit(
            200,
            100,
            &crate::Size::Width(2362),
            TrimMargin::Cm(0.5),
            300,
            None,
        )
        .unwrap();
        assert_eq!(p_w_cm, p_w);

        // 2) 500x500 + 20px on 300x100 subject -> contain 460x153 centered.
        let p_dim = plan_trim_fit(
            300,
            100,
            &crate::Size::Dimensions(500, 500),
            TrimMargin::Px(20),
            300,
            None,
        )
        .unwrap();
        assert_eq!((p_dim.out_w, p_dim.out_h), (500, 500));
        assert_eq!((p_dim.inner_w, p_dim.inner_h), (460, 153));
        assert_eq!(p_dim.dst_x, 20);
        assert_eq!(p_dim.dst_y, 173);
        assert_eq!(p_dim.pad, 20);

        // 3) 50% + w1000 on square subject -> 1000x1000 with pad=250, inner=500x500.
        let p_pct = plan_trim_fit(
            100,
            100,
            &crate::Size::Width(1000),
            TrimMargin::Percent(50.0),
            300,
            None,
        )
        .unwrap();
        assert_eq!((p_pct.out_w, p_pct.out_h), (1000, 1000));
        assert_eq!((p_pct.inner_w, p_pct.inner_h), (500, 500));
        assert_eq!(p_pct.pad, 250);

        // 4) 100% + w1000 on square subject -> valid, continuous scale gives pad=333, inner=333, centered.
        let p_pct100 = plan_trim_fit(
            100,
            100,
            &crate::Size::Width(1000),
            TrimMargin::Percent(100.0),
            300,
            None,
        )
        .unwrap();
        assert_eq!((p_pct100.out_w, p_pct100.out_h), (1000, 1000));
        assert_eq!(p_pct100.pad, 333);
        assert_eq!((p_pct100.inner_w, p_pct100.inner_h), (333, 333));
        assert_eq!((p_pct100.dst_x, p_pct100.dst_y), (333, 333));

        // 5) MaxLongEdge no-upscale when bbox_long + 2*pad <= L.
        let p_max = plan_trim_fit(
            200,
            100,
            &crate::Size::MaxLongEdge(500),
            TrimMargin::Px(20),
            300,
            None,
        )
        .unwrap();
        assert_eq!((p_max.inner_w, p_max.inner_h), (200, 100));
        assert_eq!((p_max.out_w, p_max.out_h), (240, 140));
        assert_eq!(p_max.pad, 20);

        // 6) Impossible fixed pad errors when pad_scale is None, succeeds when Stage 5 auto-scaled.
        assert!(
            plan_trim_fit(200, 200, &crate::Size::Width(100), TrimMargin::Px(60), 300, None)
                .is_err()
        );
        assert!(plan_trim_fit(
            200,
            200,
            &crate::Size::Dimensions(100, 500),
            TrimMargin::Px(50),
            300,
            None
        )
        .is_err());
        let p_scaled = plan_trim_fit(
            1000,
            1000,
            &crate::Size::MaxLongEdge(500),
            TrimMargin::Px(300),
            300,
            Some(500.0 / 1600.0),
        )
        .unwrap();
        assert_eq!(p_scaled.out_w, 500);
        assert_eq!(p_scaled.pad, 94);
        assert_eq!(p_scaled.inner_w, 312);
    }

    #[test]
    fn trim_and_fit_preserves_soft_edge_bleed_and_16bit_depth_for_png() {
        // 1) Soft-edge halo (alpha=10) right next to subject survives when pad > 0 and is cut when pad == 0.
        let mut rgba = RgbaImage::from_pixel(100, 100, Rgba([0, 0, 0, 0]));
        for y in 30..70 {
            for x in 30..70 {
                rgba.put_pixel(x, y, Rgba([255, 220, 40, 255]));
            }
            // Soft anti-aliased fringe along left edge (x=29, alpha=10)
            rgba.put_pixel(29, y, Rgba([255, 220, 40, 10]));
        }
        let with_pad = trim_and_fit_with_guard(
            DynamicImage::ImageRgba8(rgba.clone()),
            &crate::Size::Width(120),
            TrimFitOptions {
                margin: TrimMargin::Px(20),
                dpi: 300,
                pad_scale: None,
                downscale_to_8bit: false,
            },
            crate::decode::max_alloc(),
            |_| Ok(()),
        )
        .unwrap();
        assert!(with_pad.handled_resize);
        assert_eq!(with_pad.upscale, Some((40, 40, 80, 80)));
        let out_buf = with_pad.img.as_rgba8().unwrap();
        assert_eq!((out_buf.width(), out_buf.height()), (120, 120));
        // Soft fringe pixel just outside left subject edge (x=19, y=60) has smooth non-zero alpha
        // and clean yellow RGB (no dark premul artifact).
        let fringe = out_buf.get_pixel(19, 60).0;
        assert!(fringe[3] > 0, "soft fringe pixel should smoothly bleed into padding");
        assert!(fringe[0] >= 200 && fringe[1] >= 180, "premultiplied resize must not darken fringe RGB: {fringe:?}");
        // Far outer margin (x=0..15) remains completely pure transparent.
        assert_eq!(out_buf.get_pixel(0, 60).0, [0, 0, 0, 0]);
        assert_eq!(out_buf.get_pixel(10, 60).0, [0, 0, 0, 0]);

        // 2) 16-bit RGBA preserves 16-bit for PNG (downscale_to_8bit=false) and downscales for non-PNG (true).
        let mut rgba16 = ImageBuffer::<Rgba<u16>, Vec<u16>>::from_pixel(60, 60, Rgba([0, 0, 0, 0]));
        for y in 20..40 {
            for x in 20..40 {
                rgba16.put_pixel(x, y, Rgba([60000, 40000, 20000, 65535]));
            }
        }
        let keep16 = trim_and_fit_with_guard(
            DynamicImage::ImageRgba16(rgba16.clone()),
            &crate::Size::Width(100),
            TrimFitOptions {
                margin: TrimMargin::Px(10),
                dpi: 300,
                pad_scale: None,
                downscale_to_8bit: false,
            },
            crate::decode::max_alloc(),
            |_| Ok(()),
        )
        .unwrap();
        assert!(keep16.img.as_rgba16().is_some(), "PNG must keep 16-bit depth");
        assert_eq!((keep16.img.width(), keep16.img.height()), (100, 100));

        let drop16 = trim_and_fit_with_guard(
            DynamicImage::ImageRgba16(rgba16),
            &crate::Size::Width(100),
            TrimFitOptions {
                margin: TrimMargin::Px(10),
                dpi: 300,
                pad_scale: None,
                downscale_to_8bit: true,
            },
            crate::decode::max_alloc(),
            |_| Ok(()),
        )
        .unwrap();
        assert!(drop16.img.as_rgba8().is_some(), "non-PNG must downscale 16->8 bit before resize");
        assert_eq!((drop16.img.width(), drop16.img.height()), (100, 100));
    }

    #[test]
    fn resize_peak_bytes_accounts_for_premul_and_two_pass_convolution() {
        // RGBA16 (8 bpp, has_alpha=true), 2-axis resize 1000x500 -> 2000x1000:
        // src = 4_000_000, premul = 4_000_000, conv = max(1000*1000, 2000*500)*8 = 8_000_000, dst = 16_000_000.
        assert_eq!(
            resize_peak_bytes(1000, 500, 2000, 1000, 8, true),
            32_000_000
        );
        // RGBA8 (4 bpp, has_alpha=true), 2-axis resize 100x200 -> 300x400:
        // src = 80_000, premul = 80_000, conv = max(100*400, 300*200)*4 = 240_000, dst = 480_000.
        assert_eq!(
            resize_peak_bytes(100, 200, 300, 400, 4, true),
            880_000
        );
        // Opaque RGB8 (3 bpp, has_alpha=false): NO premultiplication copy!
        // src = 100*200*3 = 60_000, premul = 0, conv = 300*200*3 = 180_000, dst = 300*400*3 = 360_000.
        assert_eq!(
            resize_peak_bytes(100, 200, 300, 400, 3, false),
            600_000
        );
        // 1-axis resize (same height): NO 2-pass intermediate convolution buffer.
        assert_eq!(
            resize_peak_bytes(100, 200, 300, 200, 4, true),
            100 * 200 * 4 * 2 + 300 * 200 * 4
        );
        assert_eq!(
            resize_peak_bytes(100, 200, 300, 200, 3, false),
            100 * 200 * 3 + 300 * 200 * 3
        );
    }

    #[test]
    fn resize_peak_bytes_cropped_accounts_for_crop_box_and_fractional_offsets() {
        // 1) RGBA16 4000x2000 -> 4000x4000 with central 2000x2000 crop (left=1000, top=0):
        // bpp = 8 > 4 always runs horizontal-first (dst_w * ch = 4000 * 2000).
        // src = 64_000_000, premul = 64_000_000, conv = 4000*2000*8 = 64_000_000, dst = 128_000_000.
        // Total = 320_000_000 bytes (~305.18 MiB > 256 MiB at SEAMAESTRO_RAM_MB=400).
        let peak_cover = resize_peak_bytes_cropped(
            4000, 2000, 1000.0, 0.0, 2000.0, 2000.0, 4000, 4000, 8, true,
        );
        assert_eq!(peak_cover, 320_000_000);
        assert!(peak_cover > 256 * 1024 * 1024);

        // 2) Fractional crop_left = 0.5 with crop_w == dst_w and changing height triggers both passes.
        let peak_frac = resize_peak_bytes_cropped(
            4000, 2000, 0.5, 0.0, 2000.0, 2000.0, 2000, 1000, 8, true,
        );
        let peak_int = resize_peak_bytes_cropped(
            4000, 2000, 0.0, 0.0, 2000.0, 2000.0, 2000, 1000, 8, true,
        );
        // conv = dst_w * ch * 8 = 2000 * 2000 * 8 = 32_000_000
        assert_eq!(peak_frac - peak_int, 2000 * 2000 * 8);

        // 3) Horizontal cover-crop Lanczos3 support (u8 vertical-first pass):
        // 3000x2000 RGBA8 -> 6490x6490 with central crop [500, 2500) uses columns [497, 2503) = 2006.
        // Raster peak = 24_000_000 + 24_000_000 + 2006*6490*4 + 6490*6490*4 = 268_556_160 B (> 256 MiB).
        let peak_h_support = resize_peak_bytes_cropped(
            3000, 2000, 500.0, 0.0, 2000.0, 2000.0, 6490, 6490, 4, true,
        );
        assert_eq!(peak_h_support, 268_556_160);
        assert!(peak_h_support > 256 * 1024 * 1024);

        // 4) Symmetric vertical cover-crop Lanczos3 support (horizontal-first pass, both bpp <= 4 and bpp > 4):
        // 2000x3000 -> 6490x6490 RGBA8 uses rows [497, 2503) = 2006; 2000x3000 -> 4000x4000 RGBA16 uses 2006 rows.
        let peak_v_support_u8 = resize_peak_bytes_cropped(
            2000, 3000, 0.0, 500.0, 2000.0, 2000.0, 6490, 6490, 4, true,
        );
        assert_eq!(peak_v_support_u8, 268_556_160);
        let peak_v_support_u16 = resize_peak_bytes_cropped(
            2000, 3000, 0.0, 500.0, 2000.0, 2000.0, 4000, 4000, 8, true,
        );
        assert_eq!(
            peak_v_support_u16,
            2000 * 3000 * 8 * 2 + 4000 * 2006 * 8 + 4000 * 4000 * 8
        );

        // 5) Adaptive-kernel downscaling cover-crop: 4000x2000 RGB8 -> 500x500 (scale=4.0, radius=12.0)
        // expands horizontal support [1000, 3000) to [990, 3010) = 2020 columns.
        let peak_downscale = resize_peak_bytes_cropped(
            4000, 2000, 1000.0, 0.0, 2000.0, 2000.0, 500, 500, 3, false,
        );
        assert_eq!(
            peak_downscale,
            4000 * 2000 * 3 + 2020 * 500 * 3 + 500 * 500 * 3
        );

        // 6) Live fast_image_resize 6.2.0 Resizer internal-buffer check on a cropped RGBA8 upscale:
        // 60x40 crop [10, 50) -> 80x80 uses 46 columns ([7, 53)); actual internal buffers exceed geometric 40*80*4.
        let src_small = DynamicImage::ImageRgba8(ImageBuffer::from_pixel(60, 40, Rgba([10, 20, 30, 200])));
        let mut dst_small = DynamicImage::new(80, 80, image::ColorType::Rgba8);
        let opts_small = ResizeOptions::new().crop(10.0, 0.0, 40.0, 40.0);
        let mut resizer = Resizer::new();
        resizer.resize(&src_small, &mut dst_small, &opts_small).unwrap();
        let peak_small = resize_peak_bytes_cropped(60, 40, 10.0, 0.0, 40.0, 40.0, 80, 80, 4, true);
        let expected_internal = 60 * 40 * 4 + 46 * 80 * 4;
        assert_eq!(peak_small, 60 * 40 * 4 + expected_internal + 80 * 80 * 4);
        assert!(
            resizer.size_of_internal_buffers() as u64 >= expected_internal,
            "Resizer actually allocated {} B >= support estimate {} B (exceeding geometric {} B)",
            resizer.size_of_internal_buffers(),
            expected_internal,
            60 * 40 * 4 + 40 * 80 * 4
        );

        // 7) 1-axis resize without crop (4000x2000 -> 4000x1000, crop_left = 0.0) adds NO conv buffer.
        assert_eq!(
            resize_peak_bytes_cropped(4000, 2000, 0.0, 0.0, 4000.0, 2000.0, 4000, 1000, 8, true),
            4000 * 2000 * 8 * 2 + 4000 * 1000 * 8
        );
        assert_eq!(
            resize_peak_bytes_cropped(4000, 2000, 0.0, 0.0, 4000.0, 2000.0, 4000, 1000, 3, false),
            4000 * 2000 * 3 + 4000 * 1000 * 3
        );
    }

    #[test]
    fn trim_and_fit_guards_downscale_alpha_to_8bit_and_resize_peak_memory() {
        // 100x100 Rgba16 (8 bpp = 80_000 B) -> downscale_alpha_to_8bit needs src (80_000) + 8-bit (40_000) = 120_000 B.
        // With 100x100 subject resized to 20x20 Rgba8 (with pad=0), resize_peak_bytes(100,100,20,20,4,true) = 89_600 B < 120_000 B.
        // So the downscale peak (120_000 B) is the binding limit!
        let rgba16 = ImageBuffer::<Rgba<u16>, Vec<u16>>::from_pixel(
            100,
            100,
            Rgba([40000, 30000, 20000, 65535]),
        );
        let opts = TrimFitOptions {
            margin: TrimMargin::Px(0),
            dpi: 300,
            pad_scale: None,
            downscale_to_8bit: true,
        };
        let mut peaks = Vec::new();
        let err = trim_and_fit_with_guard(
            DynamicImage::ImageRgba16(rgba16.clone()),
            &crate::Size::Width(20),
            opts,
            119_999,
            |p| {
                peaks.push(p);
                Ok(())
            },
        );
        assert!(
            err.is_err(),
            "must reject before downscale_alpha_to_8bit when limit (119_999) < src16 + dst8 (120_000)"
        );

        let mut ok_peaks = Vec::new();
        let ok = trim_and_fit_with_guard(
            DynamicImage::ImageRgba16(rgba16),
            &crate::Size::Width(20),
            opts,
            120_000,
            |p| {
                ok_peaks.push(p);
                Ok(())
            },
        )
        .expect("must succeed at exact src16 + dst8 peak (120_000)");
        assert!(ok.img.as_rgba8().is_some());
        assert_eq!((ok.img.width(), ok.img.height()), (20, 20));
        assert!(
            ok_peaks.contains(&120_000),
            "reserve callback must observe exact downscale_alpha_to_8bit peak: {ok_peaks:?}"
        );
    }

    #[test]
    fn plan_trim_fit_percent_margin_keeps_single_continuous_scale_on_extreme_aspect() {
        // 1x1000 strip + --trim=100%: src_pad = 1000, comp = 2001 x 3000.
        // Dimensions(20, 1000): scale = min(20/2001, 1000/3000) = 20/2001 ~= 0.009995.
        // inner_w = 1, inner_h = round(1000 * 20 / 2001) = 10 (NOT 982!).
        let p_dim = plan_trim_fit(
            1,
            1000,
            &crate::Size::Dimensions(20, 1000),
            TrimMargin::Percent(100.0),
            300,
            None,
        )
        .unwrap();
        assert_eq!((p_dim.out_w, p_dim.out_h), (20, 1000));
        assert_eq!((p_dim.inner_w, p_dim.inner_h), (1, 10));
        assert_eq!((p_dim.dst_x, p_dim.dst_y), (9, 495));

        // Width(20): scale = 20 / 2001 -> inner_w = 1, inner_h = 10, out_h = round(3000 * 20 / 2001) = 30 (NOT 2018!).
        let p_w = plan_trim_fit(
            1,
            1000,
            &crate::Size::Width(20),
            TrimMargin::Percent(100.0),
            300,
            None,
        )
        .unwrap();
        assert_eq!((p_w.out_w, p_w.out_h), (20, 30));
        assert_eq!((p_w.inner_w, p_w.inner_h), (1, 10));
        assert_eq!((p_w.dst_x, p_w.dst_y), (9, 10));
    }

    #[test]
    fn trim_and_fit_zero_bleed_when_downscale_exceeds_max_bleed_src_px() {
        // 3000x3000 canvas with a 2998x2998 subject + 1px soft halo around it.
        // --trim=1 --size 3 => inner = 1x1, sx = 2998 / 1 = 2998 >> 64 => max_bleed = floor(64 / 2998) = 0.
        // Must NOT expand the source window to 9000x9000!
        let mut rgba = RgbaImage::from_pixel(3000, 3000, Rgba([0, 0, 0, 0]));
        for y in 1..2999 {
            for x in 1..2999 {
                rgba.put_pixel(x, y, Rgba([200, 100, 50, 255]));
            }
            rgba.put_pixel(0, y, Rgba([200, 100, 50, 8]));
            rgba.put_pixel(2999, y, Rgba([200, 100, 50, 8]));
        }
        let mut max_seen_peak = 0u64;
        let out = trim_and_fit_with_guard(
            DynamicImage::ImageRgba8(rgba),
            &crate::Size::LongEdge(3),
            TrimFitOptions {
                margin: TrimMargin::Px(1),
                dpi: 300,
                pad_scale: None,
                downscale_to_8bit: false,
            },
            200 * 1024 * 1024,
            |p| {
                max_seen_peak = max_seen_peak.max(p);
                Ok(())
            },
        )
        .expect("3000x3000 --trim=1 --size 3 must succeed with zero bleed");
        assert_eq!((out.img.width(), out.img.height()), (3, 3));
        // A 9000x9000 RGBA8 window would demand > 600 MB; zero bleed keeps peak near 2 * 3000^2 * 4 (~72 MB) + src (~36 MB).
        assert!(
            max_seen_peak < 150 * 1024 * 1024,
            "zero-bleed resize peak ({max_seen_peak}) unexpectedly inflated"
        );
    }

    fn scan_bbox_unbounded(img: &DynamicImage) -> Option<BboxScan> {
        scan_bbox_and_soft(img, u64::MAX, &mut |_| Ok(())).unwrap()
    }

    #[test]
    fn hysteresis_ignores_corner_noise_47_and_74_in_both_trim_paths() {
        let mut rgba = RgbaImage::from_pixel(200, 150, Rgba([0, 0, 0, 0]));
        rgba.put_pixel(0, 0, Rgba([80, 80, 80, 47]));
        rgba.put_pixel(1, 0, Rgba([80, 80, 80, 42]));
        rgba.put_pixel(199, 0, Rgba([80, 80, 80, 74]));
        rgba.put_pixel(0, 149, Rgba([80, 80, 80, 66]));
        rgba.put_pixel(199, 149, Rgba([80, 80, 80, 127]));
        for y in 50..100 {
            for x in 60..140 {
                rgba.put_pixel(x, y, Rgba([20, 140, 220, 255]));
            }
        }
        let img = DynamicImage::ImageRgba8(rgba);
        let scan = scan_bbox_unbounded(&img).expect("bbox found");
        assert_eq!(scan.bbox, (60, 50, 139, 99));

        let trimmed = trim_image(img.clone(), TrimMargin::Px(0), 300).unwrap();
        assert_eq!((trimmed.width(), trimmed.height()), (80, 50));

        let fitted = trim_and_fit_with_guard(
            img,
            &crate::Size::Width(80),
            TrimFitOptions {
                margin: TrimMargin::Px(0),
                dpi: 300,
                pad_scale: None,
                downscale_to_8bit: false,
            },
            crate::decode::max_alloc(),
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!((fitted.img.width(), fitted.img.height()), (80, 50));
    }

    #[test]
    fn hysteresis_preserves_connected_soft_shadow_90_to_10() {
        let mut rgba = RgbaImage::from_pixel(200, 160, Rgba([0, 0, 0, 0]));
        // Core at [80..120, 60..100]; linear shadow decays from 90 (d=1) to 10 (d=40).
        for y in 0..160u32 {
            for x in 0..200u32 {
                let dx = if x < 80 {
                    80 - x
                } else if x >= 120 {
                    x - 119
                } else {
                    0
                };
                let dy = if y < 60 {
                    60 - y
                } else if y >= 100 {
                    y - 99
                } else {
                    0
                };
                let d = dx.max(dy);
                if d == 0 {
                    rgba.put_pixel(x, y, Rgba([30, 90, 200, 255]));
                } else if d <= 40 {
                    let a = (90.0 - 80.0 * (d - 1) as f64 / 39.0).round() as u8;
                    rgba.put_pixel(x, y, Rgba([10, 10, 20, a]));
                }
            }
        }
        // d where a >= 16: 90 - 80*(d-1)/39 >= 15.5 => d <= 37 (a(37)=16, a(38)=14).
        let img = DynamicImage::ImageRgba8(rgba);
        let scan = scan_bbox_unbounded(&img).expect("bbox found");
        assert_eq!(scan.bbox, (80 - 37, 60 - 37, 119 + 37, 99 + 37));
        assert_eq!(scan.soft_sides, [true, true, true, true]);
    }

    #[test]
    fn hysteresis_keeps_detached_4x4_dots_and_pale_watermark_50() {
        // 1) Detached 4x4 alpha=255 dots 20 px from main block stay included.
        let mut dots = RgbaImage::from_pixel(300, 200, Rgba([0, 0, 0, 0]));
        for y in 80..120 {
            for x in 80..220 {
                dots.put_pixel(x, y, Rgba([20, 20, 20, 255]));
            }
        }
        for y in 56..60 {
            for x in 140..144 {
                dots.put_pixel(x, y, Rgba([20, 20, 20, 255]));
            }
        }
        for y in 98..102 {
            for x in 240..244 {
                dots.put_pixel(x, y, Rgba([20, 20, 20, 255]));
            }
        }
        let dots_img = DynamicImage::ImageRgba8(dots);
        assert_eq!(
            scan_bbox_unbounded(&dots_img).unwrap().bbox,
            (80, 56, 243, 119)
        );

        // 2) Pale watermark (max alpha = 50, no pixel >= 128) triggers >= 16 fallback.
        let mut wm = RgbaImage::from_pixel(200, 120, Rgba([0, 0, 0, 0]));
        for y in 40..80 {
            for x in 30..170 {
                wm.put_pixel(x, y, Rgba([255, 255, 255, 50]));
            }
        }
        wm.put_pixel(29, 60, Rgba([255, 255, 255, 16]));
        wm.put_pixel(28, 60, Rgba([255, 255, 255, 15]));
        let wm_img = DynamicImage::ImageRgba8(wm);
        let wm_scan = scan_bbox_unbounded(&wm_img).unwrap();
        assert_eq!(wm_scan.bbox, (29, 40, 169, 79));
        assert!(wm_scan.soft_sides[0]);
    }

    #[test]
    fn hysteresis_handles_1px_line_u_shape_and_exact_1024_1025_widths() {
        // 1) Thin 1-px diagonal + U-shape where left arm is weak (alpha=20) and seed (200) sits at bottom right.
        let mut u_img = RgbaImage::from_pixel(100, 60, Rgba([0, 0, 0, 0]));
        for y in 10..=50 {
            u_img.put_pixel(20, y, Rgba([0, 0, 0, 20]));
            u_img.put_pixel(70, y, Rgba([0, 0, 0, 20]));
        }
        for x in 20..=70 {
            u_img.put_pixel(x, 50, Rgba([0, 0, 0, 20]));
        }
        u_img.put_pixel(70, 50, Rgba([0, 0, 0, 200]));
        u_img.put_pixel(0, 0, Rgba([0, 0, 0, 90]));
        assert_eq!(
            scan_bbox_unbounded(&DynamicImage::ImageRgba8(u_img)).unwrap().bbox,
            (20, 10, 70, 50)
        );

        // 2) Exact 1-px vertical line on widths 1024 and 1025 (zero grid quantization error).
        for w in [1024u32, 1025u32] {
            let mut img = RgbaImage::from_pixel(w, 64, Rgba([0, 0, 0, 0]));
            for y in 10..54 {
                img.put_pixel(w - 1, y, Rgba([255, 255, 255, 255]));
            }
            img.put_pixel(0, 0, Rgba([255, 255, 255, 74]));
            let scan = scan_bbox_unbounded(&DynamicImage::ImageRgba8(img)).unwrap();
            assert_eq!(scan.bbox, (w - 1, 10, w - 1, 53), "width={w}");
        }
    }

    #[test]
    fn hysteresis_handles_objects_flush_to_each_edge_and_corner() {
        let cases = [
            ((0u32, 10u32, 19u32, 29u32), [false; 4]),
            ((40, 10, 59, 29), [false; 4]),
            ((20, 0, 39, 15), [false; 4]),
            ((20, 30, 39, 49), [false; 4]),
            ((0, 0, 59, 49), [false; 4]),
            ((0, 0, 0, 0), [false; 4]),
            ((59, 0, 59, 0), [false; 4]),
            ((0, 49, 0, 49), [false; 4]),
            ((59, 49, 59, 49), [false; 4]),
        ];
        for ((x0, y0, x1, y1), expected_soft) in cases {
            let mut rgba = RgbaImage::from_pixel(60, 50, Rgba([0, 0, 0, 0]));
            for y in y0..=y1 {
                for x in x0..=x1 {
                    rgba.put_pixel(x, y, Rgba([100, 150, 200, 255]));
                }
            }
            let scan = scan_bbox_unbounded(&DynamicImage::ImageRgba8(rgba)).unwrap();
            assert_eq!(scan.bbox, (x0, y0, x1, y1));
            assert_eq!(scan.soft_sides, expected_soft);
        }
    }

    #[test]
    fn hysteresis_handles_u16_and_f32_including_nan_and_infinities() {
        // LumaA16 native thresholds
        let mut la16 = ImageBuffer::<LumaA<u16>, Vec<u16>>::from_pixel(40, 30, LumaA([0, 0]));
        la16.put_pixel(0, 0, LumaA([50000, ALPHA_STRONG_U16 - 1]));
        la16.put_pixel(15, 10, LumaA([50000, ALPHA_STRONG_U16]));
        la16.put_pixel(16, 10, LumaA([50000, ALPHA_WEAK_U16]));
        la16.put_pixel(17, 10, LumaA([50000, ALPHA_WEAK_U16 - 1]));
        let la16_scan = scan_bbox_unbounded(&DynamicImage::ImageLumaA16(la16)).unwrap();
        assert_eq!(la16_scan.bbox, (15, 10, 16, 10));
        assert_eq!(la16_scan.soft_sides, [false, true, false, false]);

        // Rgba32F with NaN, -Inf, negative values, detached weak, connected weak, and +Inf seed
        let mut f32_img = Rgba32FImage::from_pixel(40, 30, Rgba([0.0, 0.0, 0.0, 0.0]));
        f32_img.put_pixel(0, 0, Rgba([1.0, 1.0, 1.0, f32::NAN]));
        f32_img.put_pixel(1, 0, Rgba([1.0, 1.0, 1.0, f32::NEG_INFINITY]));
        f32_img.put_pixel(2, 0, Rgba([1.0, 1.0, 1.0, -0.5]));
        f32_img.put_pixel(39, 29, Rgba([1.0, 1.0, 1.0, 0.45])); // detached < strong -> ignored
        f32_img.put_pixel(12, 14, Rgba([1.0, 0.5, 0.2, f32::INFINITY])); // +Inf -> strong seed
        f32_img.put_pixel(13, 15, Rgba([1.0, 0.5, 0.2, ALPHA_WEAK_F32])); // diagonal weak connected
        f32_img.put_pixel(14, 15, Rgba([1.0, 0.5, 0.2, ALPHA_WEAK_F32 * 0.5])); // sub-weak soft fringe
        let f32_scan = scan_bbox_unbounded(&DynamicImage::ImageRgba32F(f32_img)).unwrap();
        assert_eq!(f32_scan.bbox, (12, 14, 13, 15));
        assert_eq!(f32_scan.soft_sides, [false, true, false, false]);
    }

    #[test]
    fn hysteresis_checkerboard_stays_exact_under_row_compaction() {
        let mut rgba = RgbaImage::from_pixel(129, 65, Rgba([0, 0, 0, 0]));
        // 8-connected checkerboard inside [10..=118, 8..=56] with a single strong seed in the center.
        for y in 8..=56 {
            for x in 10..=118 {
                if (x + y) % 2 == 0 {
                    rgba.put_pixel(x, y, Rgba([200, 200, 200, 24]));
                }
            }
        }
        rgba.put_pixel(64, 32, Rgba([200, 200, 200, 255]));
        // Detached checkerboard island at top-left (weak only) must be ignored.
        rgba.put_pixel(0, 0, Rgba([200, 200, 200, 90]));
        rgba.put_pixel(1, 1, Rgba([200, 200, 200, 90]));

        let scan = scan_bbox_unbounded(&DynamicImage::ImageRgba8(rgba)).unwrap();
        assert_eq!(scan.bbox, (10, 8, 118, 56));
    }

    #[test]
    fn hysteresis_scratch_budget_guards_both_trim_paths_and_fast_path_skips_reserve() {
        assert_eq!(hysteresis_scratch_bytes(0), 0);
        // w=100: 2*50*12 + 2*100*24 + 100*4 = 1200 + 4800 + 400 = 6400 B
        assert_eq!(hysteresis_scratch_bytes(100), 6400);
        // w=101: 2*51*12 + 2*101*24 + 101*4 = 1224 + 4848 + 404 = 6476 B
        assert_eq!(hysteresis_scratch_bytes(101), 6476);

        // 100x10 Rgba8 => src_bytes = 4000 B; scratch = 6400 B => scan_peak = 10400 B.
        let src_bytes = 100u64 * 10 * 4;
        let scan_peak = src_bytes + hysteresis_scratch_bytes(100);
        assert_eq!(scan_peak, 10_400);

        let mut centered = RgbaImage::from_pixel(100, 10, Rgba([0, 0, 0, 0]));
        for y in 2..8 {
            for x in 10..90 {
                centered.put_pixel(x, y, Rgba([200, 100, 50, 255]));
            }
        }
        let centered_img = DynamicImage::ImageRgba8(centered);
        let fit_opts = TrimFitOptions {
            margin: TrimMargin::Px(0),
            dpi: 300,
            pad_scale: None,
            downscale_to_8bit: false,
        };

        // 1a) Tight max_bytes fits src (4000) + dst (80*6*4=1920) = 5920, but NOT src + scratch (10400).
        let mut trim_calls = 0usize;
        assert!(
            trim_image_with_guard(
                centered_img.clone(),
                TrimMargin::Px(0),
                300,
                scan_peak - 1,
                |_| {
                    trim_calls += 1;
                    Ok(())
                },
            )
            .is_err(),
            "trim_image_with_guard must reject when max_bytes < src + scratch"
        );
        assert_eq!(trim_calls, 0);

        let mut fit_calls = 0usize;
        assert!(
            trim_and_fit_with_guard(
                centered_img.clone(),
                &crate::Size::Width(80),
                fit_opts,
                scan_peak - 1,
                |_| {
                    fit_calls += 1;
                    Ok(())
                },
            )
            .is_err(),
            "trim_and_fit_with_guard must reject when max_bytes < src + scratch"
        );
        assert_eq!(fit_calls, 0);

        // 1b) Reserve callback rejection before allocating scanner buffers.
        let mut seen_trim_peaks = Vec::new();
        assert!(
            trim_image_with_guard(
                centered_img.clone(),
                TrimMargin::Px(0),
                300,
                u64::MAX,
                |p| {
                    seen_trim_peaks.push(p);
                    bail!("budget denied");
                },
            )
            .is_err()
        );
        assert_eq!(seen_trim_peaks, vec![scan_peak]);

        let mut seen_fit_peaks = Vec::new();
        assert!(
            trim_and_fit_with_guard(
                centered_img.clone(),
                &crate::Size::Width(80),
                fit_opts,
                u64::MAX,
                |p| {
                    seen_fit_peaks.push(p);
                    bail!("budget denied");
                },
            )
            .is_err()
        );
        assert_eq!(seen_fit_peaks, vec![scan_peak]);

        // 1c) Exact scan_peak succeeds in both paths (and scratch is freed before blit).
        let mut ok_trim_peaks = Vec::new();
        let trimmed_ok = trim_image_with_guard(
            centered_img.clone(),
            TrimMargin::Px(0),
            300,
            scan_peak,
            |p| {
                ok_trim_peaks.push(p);
                Ok(())
            },
        )
        .expect("trim_image_with_guard succeeds at exact scan_peak");
        assert_eq!((trimmed_ok.width(), trimmed_ok.height()), (80, 6));
        assert!(ok_trim_peaks.contains(&scan_peak));

        let mut ok_fit_peaks = Vec::new();
        let fitted_ok = trim_and_fit_with_guard(
            centered_img,
            &crate::Size::Width(80),
            fit_opts,
            scan_peak,
            |p| {
                ok_fit_peaks.push(p);
                Ok(())
            },
        )
        .expect("trim_and_fit_with_guard succeeds at exact scan_peak");
        assert_eq!((fitted_ok.img.width(), fitted_ok.img.height()), (80, 6));
        assert!(ok_fit_peaks.contains(&scan_peak));

        // 2) Under the SAME tight budget (max_bytes = src_bytes = 4000, reserve always fails),
        //    both opposite-Strong-corner pairs pass via O(1) fast path without reserving scratch.
        for corners in [((0u32, 0u32), (99u32, 9u32)), ((99, 0), (0, 9))] {
            let mut fast = RgbaImage::from_pixel(100, 10, Rgba([0, 0, 0, 0]));
            fast.put_pixel(corners.0 .0, corners.0 .1, Rgba([255, 255, 255, 255]));
            fast.put_pixel(corners.1 .0, corners.1 .1, Rgba([255, 255, 255, 255]));
            let fast_img = DynamicImage::ImageRgba8(fast);

            let out_trim = trim_image_with_guard(
                fast_img.clone(),
                TrimMargin::Px(0),
                300,
                src_bytes,
                |_| bail!("O(1) fast path must not call reserve"),
            )
            .expect("trim_image_with_guard O(1) fast path must succeed under tight budget");
            assert_eq!((out_trim.width(), out_trim.height()), (100, 10));

            let out_fit = trim_and_fit_with_guard(
                fast_img,
                &crate::Size::Width(100),
                fit_opts,
                src_bytes,
                |_| bail!("O(1) fast path must not call reserve"),
            )
            .expect("trim_and_fit_with_guard O(1) fast path must succeed under tight budget");
            assert!(out_fit.handled_resize);
            assert_eq!((out_fit.img.width(), out_fit.img.height()), (100, 10));
        }
    }

    #[test]
    fn hysteresis_exact_reservation_prevents_vec_growth_past_budget_at_16385() {
        let w = 16_385usize;
        let h = 2usize;
        let src_bytes = (w as u64) * (h as u64) * 4;
        let scratch_budget = hysteresis_scratch_bytes(w);
        let scan_peak = src_bytes + scratch_budget;
        let fit_opts = TrimFitOptions {
            margin: TrimMargin::Px(0),
            dpi: 300,
            pad_scale: None,
            downscale_to_8bit: false,
        };

        // 1) Aligned alternating columns (every second pixel active in both rows -> 8193 disjoint components,
        //    single Strong pixel at x=8192, y=0 => bbox = (8192, 0, 8192, 1)).
        let mut aligned = RgbaImage::from_pixel(w as u32, h as u32, Rgba([0, 0, 0, 0]));
        for x in (0..w as u32).step_by(2) {
            aligned.put_pixel(x, 0, Rgba([180, 180, 180, 24]));
            aligned.put_pixel(x, 1, Rgba([180, 180, 180, 24]));
        }
        aligned.put_pixel(8_192, 0, Rgba([255, 255, 255, 255]));
        let aligned_img = DynamicImage::ImageRgba8(aligned);

        // Tight max_bytes = scan_peak - 1 fails cleanly before allocating buffers.
        let mut reserve_calls = 0usize;
        assert!(scan_bbox_and_soft(&aligned_img, scan_peak - 1, &mut |_| {
            reserve_calls += 1;
            Ok(())
        })
        .is_err());
        assert_eq!(reserve_calls, 0);
        assert!(trim_image_with_guard(
            aligned_img.clone(),
            TrimMargin::Px(0),
            300,
            scan_peak - 1,
            |_| Ok(()),
        )
        .is_err());
        assert!(trim_and_fit_with_guard(
            aligned_img.clone(),
            &crate::Size::Width(1),
            fit_opts,
            scan_peak - 1,
            |_| Ok(()),
        )
        .is_err());

        // Exact max_bytes = scan_peak succeeds with zero capacity overshoot (0 bytes above hysteresis_scratch_bytes).
        let scan_aligned = scan_bbox_and_soft(&aligned_img, scan_peak, &mut |_| Ok(()))
            .expect("scan succeeds at exact scan_peak")
            .expect("bbox found");
        assert_eq!(scan_aligned.bbox, (8_192, 0, 8_192, 1));
        assert!(
            scan_aligned.scratch_cap_bytes <= scratch_budget,
            "actual 5-Vec capacity {} exceeded hysteresis_scratch_bytes({}) = {}",
            scan_aligned.scratch_cap_bytes,
            w,
            scratch_budget
        );
        let out_trim = trim_image_with_guard(
            aligned_img.clone(),
            TrimMargin::Px(0),
            300,
            scan_peak,
            |_| Ok(()),
        )
        .expect("trim_image_with_guard succeeds at exact scan_peak");
        assert_eq!((out_trim.width(), out_trim.height()), (1, 2));

        let out_fit = trim_and_fit_with_guard(
            aligned_img,
            &crate::Size::Width(1),
            fit_opts,
            scan_peak,
            |_| Ok(()),
        )
        .expect("trim_and_fit_with_guard succeeds at exact scan_peak");
        assert_eq!((out_fit.img.width(), out_fit.img.height()), (1, 2));

        // 2) Staggered checkerboard (row 0 even, row 1 odd -> single 8-connected component across all 16_385 px).
        let mut staggered = RgbaImage::from_pixel(w as u32, h as u32, Rgba([0, 0, 0, 0]));
        for x in (0..w as u32).step_by(2) {
            staggered.put_pixel(x, 0, Rgba([180, 180, 180, 24]));
        }
        for x in (1..w as u32).step_by(2) {
            staggered.put_pixel(x, 1, Rgba([180, 180, 180, 24]));
        }
        staggered.put_pixel(8_192, 0, Rgba([255, 255, 255, 255]));
        let staggered_img = DynamicImage::ImageRgba8(staggered);

        let scan_stag = scan_bbox_and_soft(&staggered_img, scan_peak, &mut |_| Ok(()))
            .expect("staggered scan succeeds at exact scan_peak")
            .expect("bbox found");
        assert_eq!(scan_stag.bbox, (0, 0, (w - 1) as u32, 1));
        assert!(
            scan_stag.scratch_cap_bytes <= scratch_budget,
            "staggered 5-Vec capacity {} exceeded hysteresis_scratch_bytes({}) = {}",
            scan_stag.scratch_cap_bytes,
            w,
            scratch_budget
        );
    }
}
