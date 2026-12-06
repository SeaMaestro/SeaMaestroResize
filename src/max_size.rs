use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) const MIN_LONG_SIDE: u32 = 500;
pub(crate) const FAST_JUMP_RATIO: f64 = 2.5;
pub(crate) const QUALITY_UNDERFILL_RATIO: f64 = 0.80;
pub(crate) const CAP_SAFETY_MARGIN: f64 = 0.95;
pub(crate) const CAP_CORRECTIVE_MARGIN: f64 = 0.92;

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

pub(crate) fn estimate_quality_factor(format: crate::ImageFormat, from_q: u8, to_q: u8) -> f64 {
    if to_q >= from_q {
        return 1.0;
    }
    let delta = (from_q - to_q) as f64;
    let per_point = match format {
        crate::ImageFormat::Jpeg | crate::ImageFormat::Pdf | crate::ImageFormat::Jxl => 0.014,
        crate::ImageFormat::WebP => 0.012,
        crate::ImageFormat::Avif => 0.010,
        _ => 0.0,
    };
    (1.0 - per_point * delta).clamp(0.45, 1.0)
}

pub(crate) fn compute_overage_ratio(adjustable_bytes: u64, fixed_bytes: u64, max_bytes: u64) -> f64 {
    if adjustable_bytes == 0 {
        return if fixed_bytes <= max_bytes { 1.0 } else { f64::INFINITY };
    }
    let avail = max_bytes.saturating_sub(fixed_bytes);
    if avail == 0 {
        f64::INFINITY
    } else {
        adjustable_bytes as f64 / avail as f64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QualityPlan {
    Skip,
    FastJumpToResize { floor: u8 },
    TryQuality(u8),
}

pub(crate) fn plan_initial_quality_step(
    current_q: u8,
    floor: u8,
    adjustable_bytes: u64,
    fixed_bytes: u64,
    max_bytes: u64,
) -> QualityPlan {
    if adjustable_bytes == 0 || current_q <= floor {
        return QualityPlan::Skip;
    }
    if adjustable_bytes.saturating_add(fixed_bytes) <= max_bytes {
        return QualityPlan::Skip;
    }
    let ratio = compute_overage_ratio(adjustable_bytes, fixed_bytes, max_bytes);
    if ratio > FAST_JUMP_RATIO {
        return QualityPlan::FastJumpToResize { floor };
    }
    let next_q = if ratio <= 1.15 {
        current_q.saturating_sub(5).max(floor)
    } else if ratio <= 1.30 {
        current_q.saturating_sub(10).max(floor)
    } else if ratio <= 1.45 {
        current_q.saturating_sub(15).max(floor)
    } else {
        floor
    };
    if next_q >= current_q {
        QualityPlan::Skip
    } else {
        QualityPlan::TryQuality(next_q)
    }
}

pub(crate) fn plan_second_quality_step(
    q0: u8,
    adj0: u64,
    q1: u8,
    adj1: u64,
    fixed_bytes: u64,
    floor: u8,
    max_bytes: u64,
) -> QualityPlan {
    if adj1 == 0 || q1 <= floor {
        return QualityPlan::Skip;
    }
    if adj1.saturating_add(fixed_bytes) <= max_bytes {
        return QualityPlan::Skip;
    }
    let avail = max_bytes.saturating_sub(fixed_bytes);
    if avail == 0 {
        return QualityPlan::FastJumpToResize { floor };
    }
    let ratio1 = adj1 as f64 / avail as f64;
    if ratio1 > FAST_JUMP_RATIO {
        return QualityPlan::FastJumpToResize { floor };
    }
    if q0 > q1 && adj1 < adj0 {
        let slope = (adj0 - adj1) as f64 / (q0 - q1) as f64;
        let est_at_floor = (adj1 as f64 - slope * (q1 - floor) as f64).max(0.0);
        if est_at_floor > avail as f64 * 1.15 {
            return QualityPlan::FastJumpToResize { floor };
        }
        let target_adj = avail as f64 * 0.97;
        let needed_drop = ((adj1 as f64 - target_adj).max(0.0) / slope).ceil() as u8;
        let q_est = q1.saturating_sub(needed_drop.max(5)).max(floor);
        let q2 = if q_est <= floor.saturating_add(3) { floor } else { q_est };
        if q2 < q1 {
            return QualityPlan::TryQuality(q2);
        }
    }
    plan_initial_quality_step(q1, floor, adj1, fixed_bytes, max_bytes)
}

pub(crate) fn plan_midpoint_quality(
    q0: u8,
    floor: u8,
    total_after_floor: u64,
    max_bytes: u64,
) -> Option<u8> {
    if total_after_floor > max_bytes || q0 <= floor.saturating_add(1) {
        return None;
    }
    if (total_after_floor as f64) < (max_bytes as f64 * QUALITY_UNDERFILL_RATIO) {
        let mid = floor + (q0 - floor) / 2;
        if mid > floor && mid < q0 {
            return Some(mid);
        }
    }
    None
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SizeItem {
    pub(crate) out_bytes: u64,
    pub(crate) long_side: u32,
    pub(crate) can_resize: bool,
    pub(crate) quality_factor: f64,
}

pub(crate) fn estimate_total_bytes(items: &[SizeItem], cap_long_side: u32) -> f64 {
    items
        .iter()
        .map(|item| {
            let base = item.out_bytes as f64 * item.quality_factor;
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

pub(crate) fn resolve_corrective_cap(prev_cap: u32, estimated_cap: u32) -> u32 {
    if estimated_cap < prev_cap {
        estimated_cap.max(MIN_LONG_SIDE)
    } else {
        ((prev_cap as f64 * 0.85).round() as u32)
            .min(prev_cap.saturating_sub(1))
            .max(MIN_LONG_SIDE)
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
    fn initial_quality_step_follows_overage_tiers_fixed_weight_and_fast_jump() {
        // Already fits -> Skip
        assert_eq!(
            plan_initial_quality_step(85, 60, 400_000, 100_000, 500_000),
            QualityPlan::Skip
        );
        // Already at or below floor -> Skip
        assert_eq!(
            plan_initial_quality_step(60, 60, 700_000, 0, 500_000),
            QualityPlan::Skip
        );
        assert_eq!(
            plan_initial_quality_step(50, 60, 700_000, 0, 500_000),
            QualityPlan::Skip
        );
        // <= 15% over -> -5
        assert_eq!(
            plan_initial_quality_step(85, 60, 1_150_000, 0, 1_000_000),
            QualityPlan::TryQuality(80)
        );
        // 15%..=30% over -> -10
        assert_eq!(
            plan_initial_quality_step(85, 60, 1_250_000, 0, 1_000_000),
            QualityPlan::TryQuality(75)
        );
        // 30%..=45% over -> -15
        assert_eq!(
            plan_initial_quality_step(85, 60, 1_400_000, 0, 1_000_000),
            QualityPlan::TryQuality(70)
        );
        // > 45% and <= 2.5x -> floor
        assert_eq!(
            plan_initial_quality_step(85, 60, 2_000_000, 0, 1_000_000),
            QualityPlan::TryQuality(60)
        );
        // > 2.5x -> fast jump directly to resize at floor
        assert_eq!(
            plan_initial_quality_step(85, 60, 2_600_000, 0, 1_000_000),
            QualityPlan::FastJumpToResize { floor: 60 }
        );
        // Fixed weight F shifts effective ratio: avail = 1_000_000 - 600_000 = 400_000;
        // adj = 1_100_000 -> ratio = 2.75 > 2.5 -> fast jump!
        assert_eq!(
            plan_initial_quality_step(85, 60, 1_100_000, 600_000, 1_000_000),
            QualityPlan::FastJumpToResize { floor: 60 }
        );
        // Fixed weight alone exceeds max_bytes -> fast jump
        assert_eq!(
            plan_initial_quality_step(85, 60, 200_000, 1_200_000, 1_000_000),
            QualityPlan::FastJumpToResize { floor: 60 }
        );
    }

    #[test]
    fn midpoint_quality_bounces_back_only_on_significant_underfill() {
        // 70% of max (< 80%) -> midpoint between 60 and 85 is 72
        assert_eq!(plan_midpoint_quality(85, 60, 700_000, 1_000_000), Some(72));
        // 85% of max (>= 80%) -> keep floor
        assert_eq!(plan_midpoint_quality(85, 60, 850_000, 1_000_000), None);
        // Exceeded -> None
        assert_eq!(plan_midpoint_quality(85, 60, 1_100_000, 1_000_000), None);
        // WebP 55..85 -> 70
        assert_eq!(plan_midpoint_quality(85, 55, 500_000, 1_000_000), Some(70));
        // AVIF 40..85 -> 62
        assert_eq!(plan_midpoint_quality(85, 40, 500_000, 1_000_000), Some(62));
    }

    #[test]
    fn second_quality_step_extrapolates_or_fast_jumps_when_floor_wont_suffice() {
        // q0=85 -> 1_200_000, q1=75 -> 1_080_000 (12_000/pt). At floor=60 est=900_000 <= 1_000_000 -> TryQuality
        let plan = plan_second_quality_step(85, 1_200_000, 75, 1_080_000, 0, 60, 1_000_000);
        assert!(matches!(plan, QualityPlan::TryQuality(q) if (60..75).contains(&q)));

        // q0=85 -> 2_000_000, q1=75 -> 1_900_000 (10_000/pt). At floor=60 est=1_750_000 >> 1_150_000 -> FastJump
        let plan = plan_second_quality_step(85, 2_000_000, 75, 1_900_000, 0, 60, 1_000_000);
        assert_eq!(plan, QualityPlan::FastJumpToResize { floor: 60 });
    }

    #[test]
    fn binary_search_cap_long_side_handles_mixed_sizes_fixed_weight_and_floor() {
        // Single 2000px image of 4 MB -> target 1 MB * 0.95 = 950 KB -> L = 974
        let single = [SizeItem {
            out_bytes: 4_000_000,
            long_side: 2000,
            can_resize: true,
            quality_factor: 1.0,
        }];
        let cap = plan_cap_long_side(&single, 1_000_000, CAP_SAFETY_MARGIN).unwrap();
        assert_eq!(cap, 974);
        assert!(estimate_total_bytes(&single, cap) <= 950_000.0);
        assert!(estimate_total_bytes(&single, cap + 1) > 950_000.0);

        // Mixed batch: small 600px (100 KB), big 4000px (4 MB), vector PDF fixed (200 KB)
        // Target = 1 MB * 0.95 = 950 KB -> small (100 KB) + fixed (200 KB) = 300 KB untouched,
        // big needs to drop to 650 KB -> L = 4000 * sqrt(650/4000) = 1612
        let mixed = [
            SizeItem { out_bytes: 100_000, long_side: 600, can_resize: true, quality_factor: 1.0 },
            SizeItem { out_bytes: 4_000_000, long_side: 4000, can_resize: true, quality_factor: 1.0 },
            SizeItem { out_bytes: 200_000, long_side: 4000, can_resize: false, quality_factor: 1.0 },
        ];
        let cap = plan_cap_long_side(&mixed, 1_000_000, CAP_SAFETY_MARGIN).unwrap();
        assert_eq!(cap, 1612);

        // Fast-jump quality_factor < 1.0 raises the planned cap_long_side
        let fast_jump = [SizeItem {
            out_bytes: 4_000_000,
            long_side: 2000,
            can_resize: true,
            quality_factor: estimate_quality_factor(crate::ImageFormat::Jpeg, 85, 60),
        }];
        let cap_fj = plan_cap_long_side(&fast_jump, 1_000_000, CAP_SAFETY_MARGIN).unwrap();
        assert!(cap_fj > 974 && cap_fj < 2000, "quality savings should permit larger cap, got {cap_fj}");

        // Unreachable limit clamps at MIN_LONG_SIDE (500)
        assert_eq!(plan_cap_long_side(&single, 1_000, CAP_SAFETY_MARGIN), Some(MIN_LONG_SIDE));

        // All images already <= 500px -> None
        let already_small = [SizeItem {
            out_bytes: 200_000,
            long_side: 500,
            can_resize: true,
            quality_factor: 1.0,
        }];
        assert_eq!(plan_cap_long_side(&already_small, 50_000, CAP_SAFETY_MARGIN), None);
    }

    #[test]
    fn resolve_corrective_cap_uses_estimate_or_gentle_step_down() {
        // Estimate below prev_cap -> use estimate (clamped to MIN_LONG_SIDE).
        assert_eq!(resolve_corrective_cap(2000, 1500), 1500);
        assert_eq!(resolve_corrective_cap(2000, 300), MIN_LONG_SIDE);

        // Estimate >= prev_cap -> step down ~15%, never jumping straight to MIN_LONG_SIDE.
        assert_eq!(resolve_corrective_cap(2000, 2000), 1700);
        assert_eq!(resolve_corrective_cap(2000, 2400), 1700);
        assert_eq!(resolve_corrective_cap(1000, 1000), 850);

        // Near MIN_LONG_SIDE -> clamped at MIN_LONG_SIDE.
        assert_eq!(resolve_corrective_cap(550, 550), MIN_LONG_SIDE);
        assert_eq!(resolve_corrective_cap(501, 501), MIN_LONG_SIDE);
        assert_eq!(resolve_corrective_cap(MIN_LONG_SIDE, MIN_LONG_SIDE), MIN_LONG_SIDE);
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
