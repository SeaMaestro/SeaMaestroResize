use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) const MIN_LONG_SIDE: u32 = 500;

pub(crate) fn quality_floor(format: crate::ImageFormat) -> Option<u8> {
    match format {
        crate::ImageFormat::Jpeg | crate::ImageFormat::Pdf => Some(60),
        crate::ImageFormat::WebP => Some(55),
        crate::ImageFormat::Avif => Some(40),
        crate::ImageFormat::Jxl => Some(60),
        crate::ImageFormat::Png
        | crate::ImageFormat::Ico
        | crate::ImageFormat::Tiff
        | crate::ImageFormat::Qoi
        | crate::ImageFormat::Bmp
        | crate::ImageFormat::Gif => None,
    }
}

pub(crate) fn quality_adjustment_allowed(config: &crate::Config, is_vector_pdf: bool) -> bool {
    !is_vector_pdf
        && !config.quality_explicit
        && !config.format.is_lossless()
        && !crate::is_lossless_mode(config)
        && quality_floor(config.format).is_some()
}

// An estimate only chooses the next measurement. A result is accepted only
// after checking the actual byte count, including fixed pages and metadata.
fn quality_between(
    high: u8, low: u8, high_bytes: u64, low_bytes: u64, available: u64,
) -> Option<u8> {
    if low_bytes == 0 || high <= low.saturating_add(1) || high_bytes <= available
        || low_bytes as f64 >= available as f64 * 0.94
    {
        return None;
    }
    let ratio = high_bytes as f64 / low_bytes as f64;
    let target = available as f64 * 0.96 / low_bytes as f64;
    // Near a codec's size cliff a log extrapolation can overshoot badly.
    let fraction = if ratio > 8.0 { (target - 1.0) / (ratio - 1.0) }
        else { target.ln() / ratio.ln() };
    Some(low + ((high - low) as f64 * fraction).floor().clamp(1.0, f64::from(high - low - 1)) as u8)
}

pub(crate) fn search_quality(
    initial: u8, floor: u8, adjustable: u64, fixed: u64, limit: u64,
    mut measure: impl FnMut(u8) -> Option<u64>,
) {
    if initial <= floor || adjustable == 0 || adjustable.saturating_add(fixed) <= limit {
        return;
    }
    // Establish whether full resolution fits. If it doesn't, all the remaining
    // passes can be used for dimensions, with no guess about quality savings.
    let Some(total) = measure(floor) else { return };
    let available = limit.saturating_sub(fixed);
    let mut lower = (floor, total.saturating_sub(fixed));
    let mut upper = (initial, adjustable);
    for _ in 0..3 {
        let Some(q) = quality_between(upper.0, lower.0, upper.1, lower.1, available) else { break };
        let Some(size) = measure(q) else { break };
        let point = (q, size.saturating_sub(fixed));
        if size <= limit { lower = point; } else { upper = point; }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SizeItem {
    pub(crate) out_bytes: u64,
    pub(crate) long_side: u32,
    pub(crate) can_resize: bool,
}

pub(crate) fn estimate_total_bytes(items: &[SizeItem], cap_long_side: u32) -> f64 {
    items
        .iter()
        .map(|item| {
            let base = item.out_bytes as f64;
            if !item.can_resize || item.long_side <= cap_long_side || item.long_side == 0 {
                base
            } else {
                let r = cap_long_side as f64 / item.long_side as f64;
                base * r * r
            }
        })
        .sum()
}

pub(crate) fn plan_cap_long_side(
    items: &[SizeItem],
    max_bytes: u64,
    safety_margin: f64,
) -> Option<u32> {
    let max_long_side = items
        .iter()
        .filter(|i| i.can_resize)
        .map(|i| i.long_side)
        .max()
        .unwrap_or(0);
    if max_long_side <= MIN_LONG_SIDE {
        return None;
    }
    let target = max_bytes as f64 * safety_margin;
    if estimate_total_bytes(items, MIN_LONG_SIDE) > target {
        return Some(MIN_LONG_SIDE);
    }
    if estimate_total_bytes(items, max_long_side) <= target {
        return Some(max_long_side);
    }
    let mut lo = MIN_LONG_SIDE;
    let mut hi = max_long_side;
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        if estimate_total_bytes(items, mid) <= target {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    Some(lo)
}

// Keep a fitting candidate in staging while probing a larger one. Preserve
// the last pass for the minimum side if no measured result has fitted yet.
pub(crate) fn search_caps(
    items: &[SizeItem], limit: u64, mut measure: impl FnMut(u32) -> Option<u64>,
) {
    let Some(mut cap) = plan_cap_long_side(items, limit, 0.975) else { return };
    let largest = items.iter().filter(|i| i.can_resize).map(|i| i.long_side).max().unwrap();
    let fixed = items.iter().filter(|i| !i.can_resize || i.long_side <= MIN_LONG_SIDE)
        .map(|i| i.out_bytes).fold(0u64, u64::saturating_add);
    let available = limit.saturating_sub(fixed) as f64;
    let mut upper = (largest, estimate_total_bytes(items, largest) - fixed as f64);
    let mut lower = None;
    for attempt in 0..3 {
        if attempt == 2 && lower.is_none() { cap = MIN_LONG_SIDE; }
        let Some(size) = measure(cap) else { break };
        let bytes = size.saturating_sub(fixed) as f64;
        if size <= limit {
            if bytes >= 0.94 * available || bytes == 0.0 { break; }
            lower = Some((cap, bytes));
        } else {
            if cap == MIN_LONG_SIDE { break; }
            upper = (cap, bytes);
        }
        if let Some((lo, small)) = lower {
            if upper.0 <= lo + 1 { break; }
            let t = (0.97 * available / small).ln() / (upper.1 / small).ln();
            cap = (lo as f64 * (upper.0 as f64 / lo as f64).powf(t)).floor() as u32;
            cap = cap.clamp(lo + 1, upper.0 - 1);
        } else {
            let adjustable = estimate_total_bytes(items, cap) - fixed as f64;
            let initial = estimate_total_bytes(items, largest) - fixed as f64;
            let elasticity = if initial > bytes && adjustable > 0.0 && adjustable < initial {
                ((bytes / initial).ln() / (adjustable / initial).ln()).clamp(0.5, 1.0)
            } else {
                1.0
            };
            let target = fixed as f64 + adjustable * (0.94 * available / bytes).powf(1.0 / elasticity);
            cap = plan_cap_long_side(items, target as u64, 1.0).unwrap().min(cap - 1);
        }
    }
}

pub(crate) fn cap_dimensions(tw: u32, th: u32, cap_long_side: u32) -> (u32, u32) {
    let long = tw.max(th);
    if long <= cap_long_side || long == 0 {
        return (tw, th);
    }
    let scale = cap_long_side as f64 / long as f64;
    if tw >= th {
        (cap_long_side, ((th as f64 * scale).round() as u32).max(1))
    } else {
        (((tw as f64 * scale).round() as u32).max(1), cap_long_side)
    }
}

pub(crate) struct StagingDir {
    path: PathBuf,
    cleaned: bool,
}

impl StagingDir {
    pub(crate) fn create_near(anchor: &Path) -> Result<Self> {
        let parent_dir = if crate::fs_path(anchor).is_dir() {
            anchor.to_path_buf()
        } else if let Some(p) = anchor.parent() {
            if p.as_os_str().is_empty() {
                PathBuf::from(".")
            } else if crate::fs_path(p).is_dir() {
                p.to_path_buf()
            } else {
                fs::create_dir_all(crate::fs_path(anchor)).with_context(|| {
                    crate::msg()
                        .err_mkdir
                        .replacen("{}", &anchor.display().to_string(), 1)
                })?;
                anchor.to_path_buf()
            }
        } else {
            PathBuf::from(".")
        };

        let pid = std::process::id();
        for _ in 0..64 {
            let name = format!(".seamaestro_max_{}_{:08x}", pid, fastrand::u32(..));
            let candidate = parent_dir.join(name);
            match fs::create_dir(crate::fs_path(&candidate)) {
                Ok(()) => return Ok(Self { path: candidate, cleaned: false }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(e).with_context(|| {
                        crate::msg()
                            .err_mkdir
                            .replacen("{}", &candidate.display().to_string(), 1)
                    })
                }
            }
        }
        anyhow::bail!(
            "{}",
            crate::msg()
                .err_mkdir
                .replacen("{}", &parent_dir.display().to_string(), 1)
        )
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn cleanup(mut self) {
        self.cleaned = true;
        if let Err(err) = fs::remove_dir_all(crate::fs_path(&self.path)) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "  ⚠ failed to remove temporary staging dir {}: {}",
                    self.path.display(),
                    err
                );
            }
        }
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        if !self.cleaned {
            let _ = fs::remove_dir_all(crate::fs_path(&self.path));
        }
    }
}

pub(crate) fn prune_unused_staged_files(staging_dir: &Path, keep_paths: &[PathBuf]) {
    let mut keep_names: std::collections::HashSet<String> = std::collections::HashSet::new();
    for p in keep_paths {
        if p.parent().is_some_and(|parent| crate::same_path(parent, staging_dir)) {
            if let Some(name) = p.file_name() {
                keep_names.insert(crate::path_key(Path::new(name)));
            }
        }
    }
    let Ok(entries) = fs::read_dir(crate::fs_path(staging_dir)) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let name = entry.file_name();
        if !keep_names.contains(&crate::path_key(Path::new(&name))) {
            let _ = fs::remove_file(crate::fs_path(&entry.path()));
        }
    }
}

pub(crate) fn parse_max_size(raw: &str) -> Result<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        anyhow::bail!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1));
    }

    let unit_start = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(trimmed.len());
    let num_str = &trimmed[..unit_start];
    let rest = trimmed[unit_start..].trim();

    if num_str.is_empty() {
        anyhow::bail!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1));
    }

    let (mult, scale_digits): (u128, usize) = match rest.to_ascii_lowercase().as_str() {
        "" | "mb" | "m" => (1_000_000, 6),
        "kb" | "k" => (1_000, 3),
        _ => anyhow::bail!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1)),
    };

    let mut parts = num_str.split('.');
    let int_part = parts.next().unwrap_or("");
    let frac_part = parts.next();
    if parts.next().is_some()
        || int_part.is_empty()
        || !int_part.bytes().all(|b| b.is_ascii_digit())
    {
        anyhow::bail!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1));
    }
    if let Some(frac) = frac_part {
        if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
            anyhow::bail!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1));
        }
    }

    let int_val: u128 = int_part
        .parse()
        .map_err(|_| anyhow::anyhow!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1)))?;
    let mut total = int_val
        .checked_mul(mult)
        .ok_or_else(|| anyhow::anyhow!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1)))?;

    if let Some(frac) = frac_part {
        let bytes = frac.as_bytes();
        let mut frac_val: u128 = 0;
        for i in 0..scale_digits {
            let digit = if i < bytes.len() { (bytes[i] - b'0') as u128 } else { 0 };
            frac_val = frac_val * 10 + digit;
        }
        let round_up: u128 = if bytes.len() > scale_digits && bytes[scale_digits] >= b'5' {
            1
        } else {
            0
        };
        total = total
            .checked_add(frac_val)
            .and_then(|v| v.checked_add(round_up))
            .ok_or_else(|| anyhow::anyhow!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1)))?;
    }

    if total == 0 || total > u64::MAX as u128 {
        anyhow::bail!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1));
    }

    Ok(total as u64)
}

pub(crate) fn format_max_decimal(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        format!("{} MB", crate::util::fmt_num3(bytes as f64 / 1_000_000.0))
    } else if bytes >= 1_000 {
        format!("{} KB", crate::util::fmt_num3(bytes as f64 / 1_000.0))
    } else {
        format!("{} B", bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_max_size_accepts_decimal_units_case_spaces_and_fractions() {
        assert_eq!(parse_max_size("17").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("1.5").unwrap(), 1_500_000);
        assert_eq!(parse_max_size("17MB").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("17mb").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("17Mb").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("17m").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("17M").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("17 MB").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("  17   mb  ").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("500kb").unwrap(), 500_000);
        assert_eq!(parse_max_size("500KB").unwrap(), 500_000);
        assert_eq!(parse_max_size("500Kb").unwrap(), 500_000);
        assert_eq!(parse_max_size("500k").unwrap(), 500_000);
        assert_eq!(parse_max_size("500K").unwrap(), 500_000);
        assert_eq!(parse_max_size("500 KB").unwrap(), 500_000);
        assert_eq!(parse_max_size("1.5MB").unwrap(), 1_500_000);
        assert_eq!(parse_max_size("0.5MB").unwrap(), 500_000);
        assert_eq!(parse_max_size("2.5KB").unwrap(), 2_500);
        assert_eq!(parse_max_size("0.0005KB").unwrap(), 1);
        assert_eq!(parse_max_size("1.0004KB").unwrap(), 1_000);
        assert_eq!(parse_max_size("1.0005KB").unwrap(), 1_001);
        assert_eq!(parse_max_size("18446744073709.551615MB").unwrap(), u64::MAX);
    }

    #[test]
    fn parse_max_size_rejects_zero_negative_special_overflow_and_garbage() {
        for bad in [
            "",
            "   ",
            "0",
            "0MB",
            "0kb",
            "0.0",
            "0.0004kb",
            "-1",
            "-5MB",
            "-500kb",
            "+5MB",
            "NaN",
            "nan",
            "inf",
            "-inf",
            "Infinity",
            "1e5",
            "1e5MB",
            ".5MB",
            "5.MB",
            "1.2.3MB",
            "17GB",
            "17B",
            "MB",
            "kb",
            "abc",
            "17 MB extra",
            "18446744073709.551616MB",
            "18446744073710MB",
            "9999999999999999999999999999999999999999MB",
        ] {
            assert!(parse_max_size(bad).is_err(), "must reject {bad:?}");
        }
    }

    #[test]
    fn format_max_decimal_uses_decimal_units() {
        assert_eq!(format_max_decimal(17_000_000), "17 MB");
        assert_eq!(format_max_decimal(1_500_000), "1.5 MB");
        assert_eq!(format_max_decimal(500_000), "500 KB");
        assert_eq!(format_max_decimal(2_500), "2.5 KB");
        assert_eq!(format_max_decimal(500), "500 B");
    }

    #[test]
    fn quality_refinement_uses_measured_sizes_and_respects_the_quality_bracket() {
        let q = quality_between(85, 40, 59_657_926, 10_750_000, 20_000_000).unwrap();
        assert_eq!(q, 55);
        assert!(quality_between(85, 40, 59_657_926, 10_750_000, 16_000_000).unwrap() < q);
        for (high, low, cap) in [(12, 4, 12), (20, 0, 10), (20, 10, 10), (20, 12, 10), (20, 1, 0)] {
            assert_eq!(quality_between(85, 40, high, low, cap), None);
        }
        assert_eq!(quality_between(41, 40, 100, 10, 50), None);
    }

    #[test]
    fn quality_floors_match_agreed_thresholds() {
        use crate::ImageFormat;
        assert_eq!(quality_floor(ImageFormat::Jpeg), Some(60));
        assert_eq!(quality_floor(ImageFormat::Pdf), Some(60));
        assert_eq!(quality_floor(ImageFormat::WebP), Some(55));
        assert_eq!(quality_floor(ImageFormat::Avif), Some(40));
        assert_eq!(quality_floor(ImageFormat::Jxl), Some(60));
        assert_eq!(quality_floor(ImageFormat::Png), None);
        assert_eq!(quality_floor(ImageFormat::Ico), None);
        assert_eq!(quality_floor(ImageFormat::Tiff), None);
        assert_eq!(quality_floor(ImageFormat::Qoi), None);
        assert_eq!(quality_floor(ImageFormat::Bmp), None);
        assert_eq!(quality_floor(ImageFormat::Gif), None);
    }

    #[test]
    fn quality_adjustment_respects_explicit_quality_lossless_and_vector_pdf() {
        let mut cfg = crate::config_default();
        assert!(quality_adjustment_allowed(&cfg, false));
        assert!(!quality_adjustment_allowed(&cfg, true), "vector SVG->PDF is fixed weight");

        cfg.quality_explicit = true;
        assert!(!quality_adjustment_allowed(&cfg, false), "explicit q85 skips quality stage");

        cfg.quality_explicit = false;
        cfg.format = crate::ImageFormat::Png;
        assert!(!quality_adjustment_allowed(&cfg, false), "lossless format skips quality stage");

        cfg.format = crate::ImageFormat::WebP;
        cfg.lossless = true;
        assert!(!quality_adjustment_allowed(&cfg, false), "lossless webp skips quality stage");

        cfg.lossless = false;
        assert!(quality_adjustment_allowed(&cfg, false));
    }

    #[test]
    fn measured_quality_and_resize_share_a_bounded_pass_budget() {
        let mut trials = Vec::new();
        search_quality(85, 40, 59_657_926, 0, 20_000_000, |q| {
            trials.push(q);
            Some(if q == 40 { 10_724_174 } else { 19_836_327 })
        });
        assert_eq!(trials, [40, 55]);
        // A fitting batch, a locked quality or fixed-only inputs need no probes.
        for (start, adj, fixed) in [(85, 60, 40), (60, 120, 0), (85, 0, 120)] {
            search_quality(start, 60, adj, fixed, 100, |_| panic!("unexpected pass"));
        }
        let mut attempts = Vec::new();
        search_quality(85, 60, 1000, 200, 700, |q| {
            attempts.push(q);
            Some(if q == 60 { 430 } else { 730 })
        });
        assert!(attempts.len() <= 4 && attempts[1] > attempts[2]);
        let items = [SizeItem { out_bytes: 4_000_000, long_side: 2000, can_resize: true }];
        let mut caps = Vec::new();
        search_caps(&items, 1_000_000, |c| {
            caps.push(c);
            Some(if caps.len() == 1 { 520_000 } else { 980_000 })
        });
        assert_eq!(caps.len(), 2);
        assert!(caps[1] > caps[0] && caps[1] < 2000);
        caps.clear();
        search_caps(&items, 1_000_000, |c| { caps.push(c); Some(1_200_000) });
        assert_eq!(caps.len(), 3);
        assert_eq!(caps.last(), Some(&MIN_LONG_SIDE));
        assert!(caps.windows(2).all(|p| p[0] > p[1]));
    }

    #[test]
    fn scan_pdf_uses_the_measured_size_curve_before_the_last_probe() {
        let mut pages: Vec<_> = [1058673, 654054, 692528, 1008506, 972350, 482184,
            1056702, 985125, 994320, 847551].into_iter().enumerate()
            .map(|(i, out_bytes)| SizeItem {
                long_side: if i == 1 { 5888 } else { 4096 }, out_bytes, can_resize: true,
            }).collect();
        pages.push(SizeItem { long_side: 0, out_bytes: 6410, can_resize: false });
        for limit in [2_900_000, 3_000_000, 3_100_000] {
            let mut caps = Vec::new();
            let mut best = 0;
            search_caps(&pages, limit, |cap| {
                caps.push(cap);
                let bytes = match cap {
                    2412 => 3_859_652,
                    2061 => 3_022_100,
                    2016 => 2_907_707,
                    500 => 274_051,
                    _ => (2_907_707.0 * (cap as f64 / 2016.0).powf(1.7)) as u64,
                };
                if bytes <= limit { best = best.max(bytes); }
                Some(bytes)
            });
            assert!(caps.len() <= 3 && best >= limit * 90 / 100, "{caps:?} {best}");
        }
    }

    #[test]
    fn binary_search_cap_long_side_handles_mixed_sizes_fixed_weight_and_floor() {
        // Single 2000px image of 4 MB -> target 1 MB * 0.95 = 950 KB -> L = 974
        let single = [SizeItem {
            out_bytes: 4_000_000,
            long_side: 2000,
            can_resize: true,
        }];
        let cap = plan_cap_long_side(&single, 1_000_000, 0.95).unwrap();
        assert_eq!(cap, 974);
        assert!(estimate_total_bytes(&single, cap) <= 950_000.0);
        assert!(estimate_total_bytes(&single, cap + 1) > 950_000.0);

        // Mixed batch: small 600px (100 KB), big 4000px (4 MB), vector PDF fixed (200 KB)
        // Target = 1 MB * 0.95 = 950 KB -> small (100 KB) + fixed (200 KB) = 300 KB untouched,
        // big needs to drop to 650 KB -> L = 4000 * sqrt(650/4000) = 1612
        let mixed = [
            SizeItem { out_bytes: 100_000, long_side: 600, can_resize: true },
            SizeItem { out_bytes: 4_000_000, long_side: 4000, can_resize: true },
            SizeItem { out_bytes: 200_000, long_side: 4000, can_resize: false },
        ];
        let cap = plan_cap_long_side(&mixed, 1_000_000, 0.95).unwrap();
        assert_eq!(cap, 1612);

        // Unreachable limit clamps at MIN_LONG_SIDE (500)
        assert_eq!(plan_cap_long_side(&single, 1_000, 0.95), Some(MIN_LONG_SIDE));

        // All images already <= 500px -> None
        let already_small = [SizeItem {
            out_bytes: 200_000,
            long_side: 500,
            can_resize: true,
        }];
        assert_eq!(plan_cap_long_side(&already_small, 50_000, 0.95), None);
    }

    #[test]
    fn cap_dimensions_preserves_aspect_ratio_and_never_upscales() {
        assert_eq!(cap_dimensions(1600, 900, 800), (800, 450));
        assert_eq!(cap_dimensions(900, 1600, 800), (450, 800));
        assert_eq!(cap_dimensions(600, 400, 800), (600, 400));
        assert_eq!(cap_dimensions(1000, 1000, 500), (500, 500));
    }

    #[test]
    fn staging_dir_creates_near_anchor_and_cleans_up_on_drop() {
        let root = std::env::temp_dir().join(format!("sm_stage_test_{}", fastrand::u32(..)));
        fs::create_dir_all(&root).unwrap();
        let staged_path;
        {
            let staging = StagingDir::create_near(&root).unwrap();
            staged_path = staging.path().to_path_buf();
            assert!(staged_path.is_dir());
            assert_eq!(staged_path.parent(), Some(root.as_path()));
            fs::write(staged_path.join("p0_0.jpg"), b"hello").unwrap();
        }
        assert!(!staged_path.exists(), "Drop must remove staging directory");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn prune_unused_staged_files_removes_only_unreferenced_files() {
        let root = std::env::temp_dir().join(format!("sm_prune_test_{}", fastrand::u32(..)));
        fs::create_dir_all(&root).unwrap();
        let staging = StagingDir::create_near(&root).unwrap();
        let p0 = staging.path().join("p0_0.jpg");
        let p1 = staging.path().join("p1_0.jpg");
        let p2 = staging.path().join("p2_0.jpg");
        fs::write(&p0, b"pass0").unwrap();
        fs::write(&p1, b"pass1").unwrap();
        fs::write(&p2, b"pass2").unwrap();

        prune_unused_staged_files(staging.path(), std::slice::from_ref(&p2));
        assert!(!p0.exists(), "discarded pass 0 file must be deleted");
        assert!(!p1.exists(), "discarded pass 1 file must be deleted");
        assert!(p2.exists(), "referenced file must be kept");

        drop(staging);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn staging_dir_explicit_cleanup_removes_directory() {
        let root = std::env::temp_dir().join(format!("sm_cleanup_test_{}", fastrand::u32(..)));
        fs::create_dir_all(&root).unwrap();
        let staging = StagingDir::create_near(&root).unwrap();
        let staged_path = staging.path().to_path_buf();
        fs::write(staged_path.join("temp.bin"), b"data").unwrap();
        staging.cleanup();
        assert!(!staged_path.exists(), "explicit cleanup must remove staging directory");
        let _ = fs::remove_dir_all(&root);
    }
}
