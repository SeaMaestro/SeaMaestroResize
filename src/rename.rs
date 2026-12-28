use std::collections::HashSet;
use std::env;
use std::sync::{Mutex, OnceLock};

use anyhow::Result;
use regex::Regex;

use crate::{lang::Lang, Config, ImageFormat, Size};

static IGNORED_TOKENS: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub(crate) fn ignored_tokens() -> Vec<String> {
    IGNORED_TOKENS
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default()
}

pub(crate) fn try_apply_single(config: &mut Config, token: &str) -> bool {
    let t = token.to_lowercase();
    if t == "video" {
        config.motion.video.enabled = true;
        return true;
    }
    if let Some(value) = t.strip_prefix("speed") {
        if let Some(n) = value.strip_suffix('x').and_then(crate::animation::video::parse_speed) {
            config.motion.video.speed = Some(n);
            return true;
        }
        return false;
    }
    if let Some(value) = t.strip_prefix("fps") {
        if let Ok(n @ 1..=30) = value.parse::<u8>() {
            config.motion.video.fps = Some(n);
            return true;
        }
        return false;
    }
    if let Some(value) = t.strip_prefix("delay") {
        if let Ok(ms @ 1..=655350) = value.parse::<u32>() {
            config.motion.delay = Some(ms);
            return true;
        }
        return false;
    }
    if let Some(value) = t.strip_prefix("loop") {
        if let Ok(n) = value.parse::<u16>() {
            config.motion.plays = Some(n);
            return true;
        }
        return false;
    }
    if matches!(t.as_str(), "hard" | "soft" | "tile" | "norefine" | "plain" | "epauto" | "epcpu" | "epdml") {
        config.motion.cut_options = true;
    }

    if let Some(cap) = get_q_re().captures(&t) {
        let m = cap.get(0).unwrap();
        if m.len() != t.len() { return false; }
        let q: u8 = cap[1].parse().unwrap_or(0);
        if q > 0 && q <= 100 {
            config.quality = q;
            config.quality_explicit = true;
            return true;
        }
        return false;
    }

    if let Some(cap) = get_pct_re().captures(&t) {
        let m = cap.get(0).unwrap();
        if m.len() != t.len() { return false; }
        let p: f64 = cap[1].parse().unwrap_or(0.0);
        if p > 0.0 && p <= 200.0 {
            config.target_size = Some(Size::Percent(p / 100.0));
            return true;
        }
        return false;
    }

    if let Some(cap) = get_dims_re().captures(&t) {
        let m = cap.get(0).unwrap();
        if m.len() != t.len() { return false; }
        let w: u32 = cap[1].parse().unwrap_or(0);
        let h: u32 = cap[2].parse().unwrap_or(0);
        if w > 0 && h > 0 {
            config.target_size = Some(Size::Dimensions(w, h));
            return true;
        }
        return false;
    }

    if let Some(rest) = t.strip_prefix('w') {
        if let Some(num) = rest.strip_suffix("cm") {
            if let Some(cm) = parse_cm(num) {
                config.print_w_cm = Some(cm);
                return true;
            }
            return false;
        }
        if let Some(num) = rest.strip_suffix("mm") {
            if let Some(cm) = parse_mm_to_cm(num) {
                config.print_w_cm = Some(cm);
                return true;
            }
            return false;
        }
        if let Ok(w) = rest.parse::<u32>() {
            if w > 0 {
                config.target_size = Some(match config.target_size.take() {
                    Some(Size::Height(h)) => Size::Dimensions(w, h),
                    _ => Size::Width(w),
                });
                return true;
            }
        }
    }

    if let Some(rest) = t.strip_prefix('h') {
        if let Some(num) = rest.strip_suffix("cm") {
            if let Some(cm) = parse_cm(num) {
                config.print_h_cm = Some(cm);
                return true;
            }
            return false;
        }
        if let Some(num) = rest.strip_suffix("mm") {
            if let Some(cm) = parse_mm_to_cm(num) {
                config.print_h_cm = Some(cm);
                return true;
            }
            return false;
        }
        if let Ok(h) = rest.parse::<u32>() {
            if h > 0 {
                config.target_size = Some(match config.target_size.take() {
                    Some(Size::Width(w)) => Size::Dimensions(w, h),
                    _ => Size::Height(h),
                });
                return true;
            }
        }
    }

    if let Some(rest) = t.strip_prefix('l') {
        if let Ok(n) = rest.parse::<u32>() {
            if n > 0 {
                config.target_size = Some(Size::LongEdge(n));
                return true;
            }
        }
    }

    if let Some(rest) = t.strip_prefix("bg") {
        if !rest.is_empty() && crate::bgcolor::parse_color(rest).is_ok() {
            config.bg_color = Some(rest.to_string());
            return true;
        }
    }

    if let Some(rest) = t.strip_prefix("ep") {
        if matches!(rest, "cpu" | "dml" | "auto") {
            config.motion.provider_named = true;
        }
        match rest {
            "cpu" => {
                config.ep = 1;
                return true;
            }
            "dml" => {
                config.ep = 2;
                return true;
            }
            "auto" => {
                config.ep = 0;
                return true;
            }
            _ => {}
        }
    }

    if let Some(rest) = t.strip_prefix("threads") {
        if let Ok(n) = rest.parse::<usize>() {
            if n > 0 {
                config.threads = n;
                config.motion.cut_options = true;
                return true;
            }
        }
    }

    if let Some(rest) = t.strip_prefix("dpi") {
        if let Ok(d) = rest.parse::<u32>() {
            if (1..=10000).contains(&d) {
                config.dpi = d;
                config.motion.dpi = true;
                return true;
            }
        }
        return false;
    }

    if let Some(rest) = t.strip_prefix("max") {
        if !rest.is_empty() && !rest.chars().any(char::is_whitespace) {
            if let Ok(bytes) = crate::max_size::parse_max_size(rest) {
                config.max_bytes = Some(bytes);
                return true;
            }
        }
        return false;
    }

    if t == "trim" {
        config.trim = Some(crate::trim::TrimMargin::default());
        return true;
    }

    if let Some(rest) = t.strip_prefix("trim") {
        if !rest.is_empty() && !rest.chars().any(char::is_whitespace) {
            if let Ok(margin) = crate::trim::parse_trim_margin(rest) {
                config.trim = Some(margin);
                return true;
            }
        }
        return false;
    }

    if let Ok(n) = t.parse::<u32>() {
        if n > 0 {
            config.target_size = Some(Size::LongEdge(n));
            return true;
        }
    }

    if let Some(fmt) = ImageFormat::from_str(&t) {
        config.motion.named = true;
        config.motion.apng = t == "apng";
        config.format = fmt;
        return true;
    }

    match t.as_str() {
        "bw" | "gray" | "grey" | "mono" | "grayscale" => {
            config.grayscale = true;
            return true;
        }
        "lossless" => {
            config.lossless = true;
            return true;
        }
        "baseline" => {
            config.baseline = true;
            return true;
        }
        "progressive" | "prog" => {
            config.progressive = true;
            return true;
        }
        "shanty" => {
            config.shanty = true;
            return true;
        }
        "exif" => {
            config.keep_exif = true;
            return true;
        }
        "sharp" => {
            config.sharpen = true;
            return true;
        }
        "scan" => {
            config.scan = true;
            return true;
        }
        "crop" => {
            config.crop = true;
            return true;
        }
        "animate" => {
            config.motion.animate = true;
            return true;
        }
        "frames" => {
            config.motion.frames = true;
            return true;
        }
        "merge" => {
            config.merge = true;
            return true;
        }
        "cut" | "cutout" => {
            config.motion.explicit_cut = true;
            config.cut = true;
            return true;
        }
        "tile" => {
            config.tile = true;
            return true;
        }
        "soft" => {
            config.raw_alpha = true;
            return true;
        }
        "hard" => {
            config.raw_alpha = false;
            return true;
        }
        "plain" => {
            config.de_fringe = false;
            return true;
        }
        "nopause" => {
            config.no_pause = true;
            return true;
        }
        "norefine" => {
            config.no_refine = true;
            return true;
        }
        "name" => {
            config.keep_names = true;
            return true;
        }
        "profile" => {
            config.profile = true;
            return true;
        }
        "nocut" => {
            config.motion.explicit_cut = false;
            config.cut = false;
            return true;
        }
        _ => {}
    }

    false
}

impl Config {
    pub(crate) fn from_stem(stem: &str) -> Result<Self> {
        Self::from_stem_with_language(stem, Lang::En)
    }

    // Parse the name normally, including explicit English and glued codes.
    pub(crate) fn from_stem_with_language(stem: &str, fallback: Lang) -> Result<Self> {
        let mut config = crate::config_default();
        config.lang = fallback;

        let tokens = stem_tokens(stem);

        let mut ignored: Vec<String> = Vec::new();
        for (i, token) in tokens.iter().enumerate() {
            if apply_token(&mut config, token)? {
                // The Cut edition name alone must never trigger inference on an animation.
                if i == 0 && stem.to_ascii_lowercase().starts_with("seamaestrocut") && !token.starts_with("cutout") && !token[3..].contains("cut") {
                    config.motion.explicit_cut = false;
                }
                continue;
            }
            ignored.push(token.clone());
        }
        if let Ok(mut guard) = IGNORED_TOKENS.lock() {
            *guard = ignored;
        }

        if (config.print_w_cm.is_some() || config.print_h_cm.is_some())
            && config.target_size.is_some()
        {
            anyhow::bail!("{}", crate::msg().err_print_with_size);
        }
        crate::resolve_print(&mut config)?;
        Ok(config)
    }

    pub(crate) fn from_exe_name() -> Result<Self> {
        let exe_path = env::current_exe()?;
        let stem = exe_path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy();
        Self::from_stem(&stem)
    }
}

fn stem_tokens(stem: &str) -> Vec<String> {
    // Comma still separates photo presets (e.g. 1280,720). Accept a decimal
    // comma only within the self-delimiting speed<number>x video token.
    let speed_comma = |i: usize| {
        let left = stem[..i].trim_end_matches(|c: char| c.is_ascii_digit());
        let right = stem[i + 1..].trim_start_matches(|c: char| c.is_ascii_digit());
        left.get(left.len().saturating_sub(5)..).is_some_and(|s| s.eq_ignore_ascii_case("speed"))
            && right.starts_with(['x', 'X'])
    };
    let bytes = stem.as_bytes();
    let cleaned: String = stem.char_indices()
        .map(|(i, c)| {
            if (c == '.' || (c == ',' && speed_comma(i)))
                && i > 0
                && i + 1 < bytes.len()
                && bytes[i - 1].is_ascii_digit()
                && bytes[i + 1].is_ascii_digit()
            {
                '.'
            } else if "_-.,; ".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();

    cleaned
        .split_whitespace()
        .map(|s| s.to_lowercase())
        .filter_map(|s| {
            let s = s
                .strip_prefix("seamaestroresize")
                .or_else(|| s.strip_prefix("seamaestro"))
                .or_else(|| s.strip_prefix("resize"))
                .unwrap_or(&s);
            if s.is_empty() { None } else { Some(s.to_string()) }
        })
        .collect()
}

pub(crate) fn apply_cut_format_default(config: &mut Config) {
    // Use the accepted parse, including the CLI override. Never re-interpret
    // a prefix of a rejected token as a format.
    cut_format_default(config, config.motion.named);
}

pub(crate) fn lang_from_glued_stem(stem: &str) -> Option<Lang> {
    for token in stem_tokens(stem) {
        let mut rest = token.as_str();
        while !rest.is_empty() {
            let Some((matched, next)) = try_match_at_start(rest) else {
                break;
            };
            if let Some(lang) = Lang::from_code(matched) {
                let glued_ok = next.is_empty()
                    || next.starts_with(|c: char| c.is_ascii_digit() || "wWhHlLqQ".contains(c));
                if glued_ok {
                    return Some(lang);
                }
            }
            rest = next;
        }
    }
    None
}

// The interactive menu must not silently apply part of a misspelled preset,
// or repeat the EXE's warnings for independent jobs chosen in the menu.
pub(crate) fn take_menu_codes(stem: &str, packaged: bool) -> Option<String> {
    let unknown = std::mem::take(&mut *IGNORED_TOKENS.lock().ok()?);
    if !unknown.is_empty() {
        return None;
    }
    menu_codes(stem, packaged)
}

pub(crate) fn menu_codes(stem: &str, packaged: bool) -> Option<String> {
    if packaged {
        return None;
    }
    let mut tokens = stem_tokens(stem);
    if stem.to_ascii_lowercase().starts_with("seamaestrocut") {
        if let Some(first) = tokens.first_mut().filter(|s| !s.starts_with("cutout")) {
            *first = first.strip_prefix("cut")?.to_owned();
        }
    }
    tokens.retain(|s| !s.is_empty() && Lang::from_code(s).is_none());
    (!tokens.is_empty()).then(|| tokens.join(" "))
}

fn cut_format_default(config: &mut Config, format_named: bool) {
    if config.cut && !format_named {
        config.format = ImageFormat::Png;
    }
}

pub(crate) const MIN_PRINT_CM: f64 = 0.1;
pub(crate) const MAX_PRINT_CM: f64 = 1000.0;
pub(crate) const MIN_PRINT_MM: f64 = MIN_PRINT_CM * 10.0;
pub(crate) const MAX_PRINT_MM: f64 = MAX_PRINT_CM * 10.0;

fn parse_print_decimal(num: &str) -> Option<f64> {
    let mut parts = num.split('.');
    let int = parts.next()?;
    let frac = parts.next();
    if parts.next().is_some() {
        return None;
    }
    if int.is_empty() || int.len() > 5 || !int.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if let Some(f) = frac {
        if f.is_empty() || f.len() > 3 || !f.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
    }
    num.parse().ok()
}

pub(crate) fn parse_cm(num: &str) -> Option<f64> {
    let v = parse_print_decimal(num)?;
    (MIN_PRINT_CM..=MAX_PRINT_CM).contains(&v).then_some(v)
}

pub(crate) fn parse_mm_to_cm(num: &str) -> Option<f64> {
    let mm = parse_print_decimal(num)?;
    (MIN_PRINT_MM..=MAX_PRINT_MM).contains(&mm).then_some(mm / 10.0)
}

pub(crate) fn apply_token(config: &mut Config, token: &str) -> Result<bool> {
    if try_apply_single(config, token) {
        return Ok(true);
    }
    let mut invalid_timing = false;
    let mut failed = HashSet::new();
    if !token.is_empty() && apply_parts_rec(config, token, &mut failed, &mut invalid_timing) {
        return Ok(true);
    }
    if invalid_timing {
        return Err(crate::animation::conflict(
            config,
            &format!("{token} · delay 1–655350 ms (GIF 10, 20, …) / loop 0–65535 / fps 1–30 / speed0.01x–speed100x"),
        ));
    }
    Ok(false)
}

// Prefer the longest match but only accept a complete parse. A shorter
// spelling can leave a valid suffix (100 + png, en + gif, ru + sharp).
fn match_candidates(s: &str) -> Vec<(&str, &str)> {
    if let Some(matches) = max_match_candidates(s).or_else(|| trim_match_candidates(s)) {
        return matches;
    }
    let Some((first, rest)) = try_match_at_start(s) else {
        return Vec::new();
    };
    // Never cut a numeric argument in two to make an invalid value fit.
    if first.ends_with(|c: char| c.is_ascii_digit()) && rest.starts_with(|c: char| c.is_ascii_digit()) {
        return Vec::new();
    }
    let mut matches = vec![(first, rest)];
    if rest.is_empty() {
        return matches;
    }
    if first.as_bytes()[0].is_ascii_digit() && first.ends_with(['p', 'P']) {
        matches.push(s.split_at(first.len() - 1));
    } else if first.len() == 9 && first.as_bytes()[..3].eq_ignore_ascii_case(b"bg#") {
        matches.push(s.split_at(6));
    } else {
        for kw in KEYWORDS_ORDERED.iter().chain(LANG_KEYWORDS_ORDERED) {
            if kw.len() < first.len() && first.get(..kw.len()).is_some_and(|p| p.eq_ignore_ascii_case(kw)) {
                matches.push(s.split_at(kw.len()));
            }
        }
    }
    matches
}

fn apply_parts_rec(
    config: &mut Config,
    remaining: &str,
    failed: &mut HashSet<usize>,
    invalid_timing: &mut bool,
) -> bool {
    if remaining.is_empty() {
        return true;
    }
    if failed.contains(&remaining.len()) {
        return false;
    }
    let timing = remaining.starts_with("delay") || remaining.starts_with("loop") || remaining.starts_with("fps") || remaining.starts_with("speed");
    for (matched, rest) in match_candidates(remaining) {
        let mut branch = config.clone();
        if let Some(l) = Lang::from_code(matched) {
            branch.lang = l;
        } else if !try_apply_single(&mut branch, matched) {
            continue;
        }
        if apply_parts_rec(&mut branch, rest, failed, invalid_timing) {
            *config = branch;
            return true;
        }
    }
    *invalid_timing |= timing;
    failed.insert(remaining.len());
    false
}

static Q_RE: OnceLock<Regex> = OnceLock::new();
static MAX_NUM_RE: OnceLock<Regex> = OnceLock::new();
static TRIM_NUM_RE: OnceLock<Regex> = OnceLock::new();
static CM_RE: OnceLock<Regex> = OnceLock::new();
static W_BARE_RE: OnceLock<Regex> = OnceLock::new();
static L_RE: OnceLock<Regex> = OnceLock::new();
static DPI_RE: OnceLock<Regex> = OnceLock::new();
static THREADS_RE: OnceLock<Regex> = OnceLock::new();
static BG_RE: OnceLock<Regex> = OnceLock::new();
static PCT_RE: OnceLock<Regex> = OnceLock::new();
static DIMS_RE: OnceLock<Regex> = OnceLock::new();
static BARE_RE: OnceLock<Regex> = OnceLock::new();

fn get_cm_re() -> &'static Regex {
    CM_RE.get_or_init(|| Regex::new(r"(?i)^[wh]\d{1,5}(?:\.\d{1,3})?(?:cm|mm)").unwrap())
}
fn get_q_re() -> &'static Regex {
    Q_RE.get_or_init(|| Regex::new(r"(?i)^q(\d{1,3})").unwrap())
}
fn get_max_num_re() -> &'static Regex {
    MAX_NUM_RE.get_or_init(|| Regex::new(r"(?i)^max\d+(?:\.\d+)?").unwrap())
}
fn get_trim_num_re() -> &'static Regex {
    TRIM_NUM_RE.get_or_init(|| Regex::new(r"(?i)^trim\d+(?:\.\d+)?").unwrap())
}

fn trim_match_candidates(s: &str) -> Option<Vec<(&str, &str)>> {
    let m = get_trim_num_re().find(s)?;
    let num_end = m.end();
    let after = &s[num_end..];
    let after_lower = after.to_ascii_lowercase();
    let mut out = Vec::with_capacity(3);

    let mut push_valid = |end: usize| {
        let matched = &s[..end];
        if crate::trim::parse_trim_margin(&matched[4..]).is_ok() {
            out.push((matched, &s[end..]));
        }
    };

    if after_lower.starts_with("pct") {
        push_valid(num_end + 3);
        push_valid(num_end);
    } else if after_lower.starts_with("px")
        || after_lower.starts_with("mm")
        || after_lower.starts_with("cm")
    {
        push_valid(num_end + 2);
        push_valid(num_end);
    } else if after.starts_with('%') {
        push_valid(num_end + 1);
        push_valid(num_end);
    } else if after_lower.starts_with('p') {
        // Avoid greedily swallowing the 'p' of glued tokens like png/pdf/prog/plain/profile.
        let collides = after_lower.starts_with("png")
            || after_lower.starts_with("pdf")
            || after_lower.starts_with("prog")
            || after_lower.starts_with("plain")
            || after_lower.starts_with("profile");
        if collides {
            push_valid(num_end);
            push_valid(num_end + 1);
        } else {
            push_valid(num_end + 1);
            push_valid(num_end);
        }
    } else {
        push_valid(num_end);
    }

    // Fallback to bare `trim` (default 2%) when the digits after `trim` start a WxH
    // dimension token (e.g. `cuttrim1000x1000bgwhite` -> `cut` + `trim` + `1000x1000` + `bgwhite`),
    // while still rejecting out-of-range trim margins like `trim9999` or `trim200p`.
    if get_dims_re().is_match(&s[4..]) {
        out.push((&s[..4], &s[4..]));
    }

    Some(out)
}

fn max_match_candidates(s: &str) -> Option<Vec<(&str, &str)>> {
    let m = get_max_num_re().find(s)?;
    let num_end = m.end();
    let after = &s[num_end..];
    let after_lower = after.to_ascii_lowercase();
    let mut out = Vec::with_capacity(2);

    if after_lower.starts_with("kb") || after_lower.starts_with("mb") {
        // Try 2-letter unit first (max500kb, max17mbwebp), then fall back to 1-letter unit
        // so glued tokens starting with 'b' decompose cleanly (max500kbw -> max500k + bw).
        out.push((&s[..num_end + 2], &s[num_end + 2..]));
        out.push((&s[..num_end + 1], &s[num_end + 1..]));
    } else if after
        .as_bytes()
        .first()
        .is_some_and(|b| matches!(b, b'k' | b'K' | b'm' | b'M'))
    {
        let collides = after_lower.starts_with("merge")
            || after_lower.starts_with("mono")
            || after_lower.starts_with("max");
        if collides {
            out.push((&s[..num_end], &s[num_end..]));
            out.push((&s[..num_end + 1], &s[num_end + 1..]));
        } else {
            out.push((&s[..num_end + 1], &s[num_end + 1..]));
            out.push((&s[..num_end], &s[num_end..]));
        }
    } else {
        out.push((&s[..num_end], &s[num_end..]));
    }
    Some(out)
}
fn get_pct_re() -> &'static Regex {
    PCT_RE.get_or_init(|| Regex::new(r"(?i)^(\d{1,3})(?:pct|p|%)").unwrap())
}
fn get_dims_re() -> &'static Regex {
    DIMS_RE.get_or_init(|| Regex::new(r"(?i)^(\d{1,5})x(\d{1,5})").unwrap())
}
fn get_w_bare_re() -> &'static Regex {
    W_BARE_RE.get_or_init(|| Regex::new(r"^(\d{1,5})").unwrap())
}
fn get_l_re() -> &'static Regex {
    L_RE.get_or_init(|| Regex::new(r"(?i)^l\d{1,5}").unwrap())
}
fn get_dpi_re() -> &'static Regex {
    DPI_RE.get_or_init(|| Regex::new(r"(?i)^dpi\d{1,5}").unwrap())
}
fn get_threads_re() -> &'static Regex {
    THREADS_RE.get_or_init(|| Regex::new(r"(?i)^threads\d{1,3}").unwrap())
}
fn get_bg_re() -> &'static Regex {
    BG_RE.get_or_init(|| {
        Regex::new(
            r"(?i)^bg(?:white|black|red|green|blue|yellow|cyan|magenta|gray|grey|none|transparent|#[0-9a-f]{6}|#[0-9a-f]{3})",
        )
        .unwrap()
    })
}
fn get_bare_re() -> &'static Regex {
    BARE_RE.get_or_init(|| Regex::new(r"^(\d{1,5})").unwrap())
}

pub(crate) const SOFT_ALPHA_DEFAULT: bool = true;

const KEYWORDS_ORDERED: &[&str] = &[
    "animate", "frames", "apng", "video",
    "jpeg", "jxl", "webp", "avif", "png", "ico", "tiff", "qoi", "bmp", "gif", "jpg", "tif", "pdf", "grayscale", "gray", "grey", "mono", "bw", "lossless", "baseline", "progressive", "profile", "prog", "shanty", "sharp", "scan", "crop", "trim", "exif", "merge", "cutout", "cut", "tile", "soft", "hard", "plain", "nopause", "norefine", "name", "nocut", "epcpu", "epdml", "epauto",
];

const LANG_KEYWORDS_ORDERED: &[&str] = &[
    "ukrainian", "english", "russian", "spanish", "tagalog", "german", "french", "greek",
    "eng", "rus", "ger", "spa", "fre", "fil",
    "de", "ru", "uk", "ua", "es", "fr", "el", "gr", "en", "tl",
];

pub(crate) fn try_match_at_start(s: &str) -> Option<(&str, &str)> {
    if s.is_empty() {
        return None;
    }

    if let Some(value) = s.strip_prefix("speed") {
        let n = value.find('x')?;
        return Some(s.split_at(5 + n + 1));
    }
    for prefix in ["delay", "loop", "fps"] {
        if let Some(value) = s.strip_prefix(prefix) {
            let n = value.bytes().take_while(u8::is_ascii_digit).count();
            return (n > 0).then(|| s.split_at(prefix.len() + n));
        }
    }
    if let Some(cap) = get_cm_re().captures(s) {
        let m = cap.get(0).unwrap();
        return Some((&s[..m.end()], &s[m.end()..]));
    }

    if let Some(cap) = get_pct_re().captures(s) {
        let m = cap.get(0).unwrap();
        return Some((&s[..m.end()], &s[m.end()..]));
    }

    if let Some(cap) = get_dims_re().captures(s) {
        let m = cap.get(0).unwrap();
        return Some((&s[..m.end()], &s[m.end()..]));
    }

    if let Some(cap) = get_q_re().captures(s) {
        let m = cap.get(0).unwrap();
        return Some((&s[..m.end()], &s[m.end()..]));
    }

    if let Some(candidates) = max_match_candidates(s) {
        return candidates.into_iter().next();
    }

    if let Some(candidates) = trim_match_candidates(s) {
        return candidates
            .into_iter()
            .find(|(_, rest)| rest.is_empty() || !rest.starts_with(['x', 'X']));
    }

    if let Some(cap) = get_l_re().captures(s) {
        let m = cap.get(0).unwrap();
        return Some((&s[..m.end()], &s[m.end()..]));
    }

    if let Some(cap) = get_dpi_re().captures(s) {
        let m = cap.get(0).unwrap();
        return Some((&s[..m.end()], &s[m.end()..]));
    }

    if let Some(cap) = get_threads_re().captures(s) {
        let m = cap.get(0).unwrap();
        return Some((&s[..m.end()], &s[m.end()..]));
    }

    if let Some(cap) = get_bg_re().captures(s) {
        let m = cap.get(0).unwrap();
        return Some((&s[..m.end()], &s[m.end()..]));
    }

    let lower = s.to_lowercase();

    if let Some(rest) = s.strip_prefix('w').or_else(|| s.strip_prefix('W')) {
        if let Some(cap) = get_w_bare_re().captures(rest) {
            let m = cap.get(0).unwrap();
            return Some((&s[..1 + m.end()], &s[1 + m.end()..]));
        }
    }

    if let Some(rest) = s.strip_prefix('h').or_else(|| s.strip_prefix('H')) {
        if let Some(cap) = get_w_bare_re().captures(rest) {
            let m = cap.get(0).unwrap();
            return Some((&s[..1 + m.end()], &s[1 + m.end()..]));
        }
    }

    if let Some(cap) = get_bare_re().captures(s) {
        let m = cap.get(0).unwrap();
        return Some((&s[..m.end()], &s[m.end()..]));
    }

    for kw in KEYWORDS_ORDERED {
        if lower.starts_with(kw) {
            return Some((&s[..kw.len()], &s[kw.len()..]));
        }
    }

    for kw in LANG_KEYWORDS_ORDERED {
        if lower.starts_with(kw) {
            return Some((&s[..kw.len()], &s[kw.len()..]));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names_format(tokens: &[String]) -> bool {
        let mut c = config();
        for token in tokens {
            apply_token(&mut c, token).unwrap();
        }
        c.motion.named
    }

    fn decompose_and_apply(c: &mut Config, token: &str) -> bool {
        apply_token(c, token).unwrap()
    }

    fn config() -> Config {
        Config {
            motion: crate::animation::Options::default(),
            lang: Lang::En,
            target_size: None,
            quality: 85,
            quality_explicit: false,
            max_bytes: None,
            format: ImageFormat::Jpeg,
            grayscale: false,
            lossless: false,
            baseline: false,
            progressive: false,
            sharpen: false,
            scan: false,
            crop: false,
            trim: None,
            trim_pad_scale: None,
            no_pause: false,
            output: None,
            shanty: false,
            keep_exif: false,
            merge: false,
            missing_pages: Default::default(),
            output_is_dir: false,
            menu_job: false,
            cut: false,
            #[cfg(feature = "bg")]
            cut_progress: None,
            ep: 0,
            threads: 0,
            de_fringe: true,
            raw_alpha: SOFT_ALPHA_DEFAULT,
            tile: false,
            no_refine: false,
            keep_names: false,
            profile: false,

            bg_color: None,
            preview_dir: None,
            dpi: 300,
            print_w_cm: None,
            print_h_cm: None,
        }
    }

    #[test]
    fn jpeg_suffixes_select_one_mode_and_reject_conflicts() {
        for suffix in ["jpgbaseline1500", "1500baselinejpg", "BASELINEjpgq85", "jpgprog", "jpgprogressive"] {
            let mut c = config();
            assert!(decompose_and_apply(&mut c, suffix));
            assert_ne!(c.baseline, c.progressive);
            assert_eq!(c.baseline, suffix.to_ascii_lowercase().contains("baseline"));
            crate::validate_jpeg_mode(&c).unwrap();
        }
        for suffix in ["jpgbaselineprog", "progressivebaselinejpg", "losslessbaselinepdf", "webpbaseline"] {
            let mut c = config();
            assert!(decompose_and_apply(&mut c, suffix));
            assert!(crate::validate_jpeg_mode(&c).is_err());
        }
    }

    #[test]
    fn suffix_lang_attached_to_base() {
        let mut c = config();
        assert!(decompose_and_apply(&mut c, "de1920jpgq85"));
        assert!(matches!(c.lang, Lang::De));
    }

    #[test]
    fn video_five_name_separators_and_conflicts() {
        assert_eq!(stem_tokens("SeaMaestro_1280,720"), ["1280", "720"]);
        for base in ["SeaMaestro", "SeaMaestroCut"] {
            for sep in ["", "_", " ", "-", ".", ",", ";"] {
                for fmt in ["webp", "png", "apng", "gif"] {
                    for speed in ["speed2.6x", "SPEED2,6X"] {
                        let name = [base, "ru", "video", "1280", speed, "fps15", fmt].join(sep);
                        let c = Config::from_stem(&name).unwrap();
                        assert!(c.motion.video.enabled && c.motion.named, "{name}");
                        assert!(matches!(c.target_size, Some(Size::LongEdge(1280))), "{name}");
                        assert_eq!(c.motion.video.fps, Some(15), "{name}");
                        assert_eq!(c.motion.video.speed, Some(2600), "{name}");
                        assert_eq!(c.lang, Lang::Ru, "{name}");
                        assert_eq!(c.format, match fmt {
                            "webp" => ImageFormat::WebP, "gif" => ImageFormat::Gif, _ => ImageFormat::Png
                        }, "{name}");
                        c.motion.video.validate(&c, &["movie.mp4".into()]).unwrap();
                    }
                }
            }
        }
        for stem in ["SeaMaestroCut", "SeaMaestro_scan_crop_png", "SeaMaestro_animate_webp",
                     "SeaMaestro_frames_png", "SeaMaestro_1280jpgq80", "SeaMaestro_w29.7cm"] {
            let c = Config::from_stem(stem).unwrap();
            assert!(!c.motion.video.enabled && c.motion.video.speed.is_none() && c.motion.video.fps.is_none(), "{stem}");
        }
        for entry in ["crop", "scan", "cut", "frames", "animate", "jpg", "delay20", "trim", "w20cm"] {
            let c = Config::from_stem(&format!("SeaMaestro_video_{entry}")).unwrap();
            assert!(c.motion.video.validate(&c, &["movie.mp4".into()]).is_err(), "{entry}");
        }
        for suffix in ["fps151280", "speed1,2500x", "speed0,0x"] {
            assert!(Config::from_stem(&format!("SeaMaestro_video_{suffix}")).is_err());
        }
    }

    #[test]
    fn suffix_lang_glued() {
        let mut c = config();
        assert!(decompose_and_apply(&mut c, "de1920jpgq85"));
        assert!(matches!(c.lang, Lang::De));
    }

    #[test]
    fn suffix_lang_uppercase() {
        let mut c = config();
        assert!(decompose_and_apply(&mut c, "DE1920jpgq85"));
        assert!(matches!(c.lang, Lang::De));
    }

    #[test]
    fn animation_presets_match_with_all_separators_and_mixed_case() {
        for sep in ["", " ", "-", "_"] {
            for lang in ["ru", "en", "de", "fr", "uk", "fil", "es", "el"] {
                let stem = ["SeaMaestro", lang, "GiF", "delay500", "loop3", "w128", "bw"].join(sep);
                let c = Config::from_stem(&stem).unwrap();
                assert_eq!(Some(c.lang), Lang::from_code(lang), "{stem}");
                assert!(c.motion.named && c.format == ImageFormat::Gif && c.grayscale, "{stem}");
                assert_eq!((c.motion.delay, c.motion.plays), (Some(500), Some(3)));
                assert!(matches!(c.target_size, Some(Size::Width(128))));
            }
            for (fmt, expected) in [("png", ImageFormat::Png), ("jpeg", ImageFormat::Jpeg), ("webp", ImageFormat::WebP)] {
                let stem = ["SeaMaestroCut", "ru", "sharp", "100", fmt, "profile"].join(sep);
                let mut c = Config::from_stem(&stem).unwrap();
                apply_cut_format_default(&mut c);
                assert!(c.cut && !c.motion.explicit_cut && c.sharpen && c.profile, "{stem}");
                assert!(c.motion.named && c.format == expected, "{stem}");
                assert_eq!(c.lang, Lang::Ru);
                assert!(matches!(c.target_size, Some(Size::LongEdge(100))));
            }
        }
        let c = Config::from_stem("SeaMaestroCut-animateWebP_losslessDelay500 Loop3-cut").unwrap();
        assert!(c.motion.animate && c.lossless && c.motion.explicit_cut && c.format == ImageFormat::WebP);
        assert_eq!((c.motion.delay, c.motion.plays), (Some(500), Some(3)));
    }

    #[test]
    fn glued_presets_resolve_prefixes_without_partial_changes() {
        let c = Config::from_stem("SeaMaestro50ppng").unwrap();
        assert!(matches!(c.target_size, Some(Size::Percent(x)) if x == 0.5));
        assert!(c.motion.named && c.format == ImageFormat::Png);
        let c = Config::from_stem("SeaMaestro8profilepng").unwrap();
        assert!(matches!(c.target_size, Some(Size::LongEdge(8))) && c.profile);
        let c = Config::from_stem("SeaMaestroBg#abcDElay500GIF").unwrap();
        assert_eq!(c.bg_color.as_deref(), Some("#abc"));
        assert_eq!(c.motion.delay, Some(500));
        assert!(c.format == ImageFormat::Gif);
        let c = Config::from_stem("SeaMaestroBG#abcdefframesPNG").unwrap();
        assert_eq!(c.bg_color.as_deref(), Some("#abcdef"));
        assert!(c.motion.frames && c.format == ImageFormat::Png);
        for bad in ["gifdelay0", "GIF-loop65536", "animatewebpdelay655351", "gifLoop", "CutapngDelay0loop2"] {
            assert!(Config::from_stem(&format!("SeaMaestro{bad}")).is_err(), "{bad}");
        }
        let mut c = config();
        for bad in ["enGIFblah", "100pngjunk", "q1001gif"] {
            assert!(!apply_token(&mut c, bad).unwrap());
            assert!(!c.motion.named && c.target_size.is_none() && !c.quality_explicit);
        }
    }

    #[test]
    fn format_token_detection() {
        assert!(!names_format(&stem_tokens("SeaMaestroCut")));
        assert!(!names_format(&stem_tokens("SeaMaestro_w800_cut")));
        assert!(names_format(&stem_tokens("SeaMaestroCut_png")));
        assert!(names_format(&stem_tokens("SeaMaestroCut_jpg")));
        assert!(names_format(&stem_tokens("SeaMaestroQ80webp")));
    }

    #[test]
    fn exe_token_ep() {
        let mut c = config();
        assert!(try_apply_single(&mut c, "epcpu"));
        assert_eq!(c.ep, 1);
        let mut c = config();
        assert!(try_apply_single(&mut c, "epdml"));
        assert_eq!(c.ep, 2);
        let mut c = config();
        assert!(try_apply_single(&mut c, "epauto"));
        assert_eq!(c.ep, 0);
        let mut c = config();
        assert!(!try_apply_single(&mut c, "epgpu"));
        assert!(!try_apply_single(&mut c, "ep"));
    }

    #[test]
    fn exe_token_threads() {
        let mut c = config();
        assert!(try_apply_single(&mut c, "threads4"));
        assert_eq!(c.threads, 4);
        let mut c = config();
        assert!(try_apply_single(&mut c, "threads12"));
        assert_eq!(c.threads, 12);
        let mut c = config();
        assert!(!try_apply_single(&mut c, "threads0"));
        assert!(!try_apply_single(&mut c, "threads"));
    }

    #[test]
    fn exe_token_profile_survives_the_size_prefix() {
        let mut c = config();
        assert!(decompose_and_apply(&mut c, "w800profile"));
        assert!(c.profile, "`profile` must not be eaten by the shorter `prog` keyword");
        assert!(matches!(c.target_size, Some(Size::Width(800))));
    }

    #[test]
    fn exe_token_nopause() {
        let mut c = config();
        assert!(try_apply_single(&mut c, "nopause"));
        assert!(c.no_pause);
    }

    #[test]
    fn exe_token_name() {
        let mut c = config();
        assert!(try_apply_single(&mut c, "name"));
        assert!(c.keep_names);
        let mut c = config();
        assert!(!try_apply_single(&mut c, "names"));
        assert!(!c.keep_names);
        let mut c = config();
        assert!(decompose_and_apply(&mut c, "w800name"));
        assert!(c.keep_names);
        assert!(matches!(c.target_size, Some(Size::Width(800))));
    }

    #[test]
    fn cut_format_default_only_when_format_unnamed() {
        let mut c = config();
        c.cut = true;
        cut_format_default(&mut c, false);
        assert!(matches!(c.format, ImageFormat::Png));

        let mut e = config();
        e.cut = true;
        cut_format_default(&mut e, true);
        assert!(matches!(e.format, ImageFormat::Jpeg));

        let mut k = config();
        k.cut = false;
        cut_format_default(&mut k, false);
        assert!(matches!(k.format, ImageFormat::Jpeg));
    }

    #[test]
    fn exe_token_w20_is_still_pixels() {
        let mut c = config();
        assert!(try_apply_single(&mut c, "w20"));
        assert!(matches!(c.target_size, Some(Size::Width(20))));
        assert!(c.print_w_cm.is_none());
    }

    #[test]
    fn exe_token_with_cm_sets_print_size() {
        let mut c = config();
        assert!(try_apply_single(&mut c, "w20cm"));
        assert_eq!(c.print_w_cm, Some(20.0));
        assert!(c.target_size.is_none());

        let mut c = config();
        assert!(try_apply_single(&mut c, "H15CM"));
        assert_eq!(c.print_h_cm, Some(15.0));
        assert!(c.target_size.is_none());
    }

    #[test]
    fn exe_tokens_both_sides_resolve_to_dimensions() {
        let mut c = config();
        assert!(try_apply_single(&mut c, "w20cm"));
        assert!(try_apply_single(&mut c, "h10cm"));
        crate::resolve_print(&mut c).unwrap();
        assert!(matches!(c.target_size, Some(Size::Dimensions(2362, 1181))));
    }

    #[test]
    fn fractional_centimetres_survive_the_stem_split() {
        assert_eq!(
            stem_tokens("SeaMaestro_w29.7cm_h21cm"),
            vec!["w29.7cm".to_string(), "h21cm".to_string()]
        );
    }

    #[test]
    fn glued_cm_tokens_decompose() {
        assert_eq!(try_match_at_start("w20cmh10cm"), Some(("w20cm", "h10cm")));
        let mut c = config();
        assert!(decompose_and_apply(&mut c, "w20cmh10cm"));
        assert_eq!(c.print_w_cm, Some(20.0));
        assert_eq!(c.print_h_cm, Some(10.0));
    }

    #[test]
    fn width_and_height_tokens_combine_into_cover_crop() {
        let mut c = config();
        assert!(try_apply_single(&mut c, "w300"));
        assert!(try_apply_single(&mut c, "h300"));
        assert!(matches!(c.target_size, Some(Size::Dimensions(300, 300))));
    }

    #[test]
    fn from_stem_builds_the_config_and_rejects_mixed_sizes() {
        let c = Config::from_stem("SeaMaestro_q80_w800_png_bw").expect("valid stem");
        assert_eq!(c.quality, 80);
        assert!(matches!(c.target_size, Some(Size::Width(800))));
        assert!(matches!(c.format, ImageFormat::Png));
        assert!(c.grayscale);
        assert!(Config::from_stem("SeaMaestro_w800_h10cm").is_err());

        let c = Config::from_stem("SeaMaestro_w20cm_dpi150").expect("print stem");
        assert_eq!(c.dpi, 150);
        assert_eq!(c.print_w_cm, Some(20.0));
    }

    #[test]
    fn cut_build_names_keep_print_settings_and_cut_format_default() {
        for (stem, dpi, width) in [
            ("SeaMaestroCut_w20cm", 300u32, 2362u32),
            ("SeaMaestroCut_w20cm_dpi150", 150, 1181),
        ] {
            let mut c = Config::from_stem(stem).expect("valid cut stem");
            assert!(c.cut, "{stem}: cut must be on");
            assert_eq!(c.print_w_cm, Some(20.0), "{stem}");
            assert_eq!(c.dpi, dpi, "{stem}");
            assert!(
                matches!(c.target_size, Some(Size::Width(w)) if w == width),
                "{stem}: unexpected target size"
            );
            assert!(!names_format(&stem_tokens(stem)), "{stem}: no format is named");
            cut_format_default(&mut c, false);
            assert!(
                matches!(c.format, ImageFormat::Png),
                "{stem}: the cut build defaults to PNG"
            );
        }

        let stem = "SeaMaestroCutw20cmjpg";
        let mut c = Config::from_stem(stem).expect("valid glued cut stem");
        assert!(c.cut, "{stem}: cut must be on");
        assert_eq!(c.print_w_cm, Some(20.0), "{stem}");
        assert!(matches!(c.target_size, Some(Size::Width(2362))), "{stem}");
        assert!(names_format(&stem_tokens(stem)), "{stem}: JPEG is named");
        cut_format_default(&mut c, true);
        assert!(
            matches!(c.format, ImageFormat::Jpeg),
            "{stem}: the explicit JPEG must survive"
        );

        let stem = "SeaMaestroCut_w20cm_h10cm_webp";
        let mut c = Config::from_stem(stem).expect("valid cut stem");
        assert!(c.cut, "{stem}: cut must be on");
        assert_eq!(c.print_w_cm, Some(20.0), "{stem}");
        assert_eq!(c.print_h_cm, Some(10.0), "{stem}");
        assert!(
            matches!(c.target_size, Some(Size::Dimensions(2362, 1181))),
            "{stem}: unexpected target size"
        );
        assert!(names_format(&stem_tokens(stem)), "{stem}: WebP is named");
        cut_format_default(&mut c, true);
        assert!(
            matches!(c.format, ImageFormat::WebP),
            "{stem}: the explicit WebP must survive"
        );
    }

    #[test]
    fn centimetres_have_sane_bounds() {
        assert_eq!(parse_cm("20"), Some(20.0));
        assert_eq!(parse_cm("29.7"), Some(29.7));
        assert_eq!(parse_cm("0.09"), None);
        assert_eq!(parse_cm("0.1"), Some(0.1));
        assert_eq!(parse_cm("1e-5"), None);
        assert_eq!(parse_cm("1000.1"), None);
        assert_eq!(parse_cm(".5"), None);
        assert_eq!(parse_cm("20."), None);
        assert_eq!(parse_cm("2.543"), Some(2.543));
        assert_eq!(parse_cm("2.5432"), None);
    }

    #[test]
    fn dpi_token_is_parsed_and_bounded() {
        let mut c = config();
        assert!(try_apply_single(&mut c, "dpi150"));
        assert_eq!(c.dpi, 150);
        assert!(!try_apply_single(&mut c, "dpi0"));
        assert!(!try_apply_single(&mut c, "dpi10001"));
    }

    #[test]
    fn glued_units_are_matched_at_the_start() {
        assert_eq!(try_match_at_start("l800jpg"), Some(("l800", "jpg")));
        assert_eq!(try_match_at_start("dpi150png"), Some(("dpi150", "png")));
        assert_eq!(try_match_at_start("w8jpg"), Some(("w8", "jpg")));
        assert_eq!(try_match_at_start("w10000jpg"), Some(("w10000", "jpg")));
        assert_eq!(try_match_at_start("threads4png"), Some(("threads4", "png")));
        assert_eq!(try_match_at_start("bgwhitepng"), Some(("bgwhite", "png")));
    }

    #[test]
    fn glued_language_prefix_is_detected_even_when_the_name_is_invalid() {
        assert_eq!(lang_from_glued_stem("SeaMaestro_ruw800h10cm"), Some(Lang::Ru));
        assert_eq!(lang_from_glued_stem("SeaMaestro_de1920jpgq85"), Some(Lang::De));
        assert_eq!(lang_from_glued_stem("SeaMaestro_w800"), None);
    }

    #[test]
    fn gray_is_not_mistaken_for_greek_in_a_glued_name() {
        assert_eq!(lang_from_glued_stem("SeaMaestro_gray_w800_h10cm"), None);
        assert_eq!(lang_from_glued_stem("SeaMaestro_green_w800_h10cm"), None);
        assert_eq!(lang_from_glued_stem("SeaMaestro_w800h10cmru"), Some(Lang::Ru));
    }

    #[test]
    fn glued_size_tokens_accept_uppercase_letters() {
        assert_eq!(try_match_at_start("W800H600"), Some(("W800", "H600")));
        assert_eq!(try_match_at_start("W20CMH10CM"), Some(("W20CM", "H10CM")));
    }

    #[test]
    fn exe_token_max_separated_and_glued() {
        let c = Config::from_stem("SeaMaestro_max17").unwrap();
        assert_eq!(c.max_bytes, Some(17_000_000));
        assert!(!c.quality_explicit);

        let c = Config::from_stem("SeaMaestro_max500kb").unwrap();
        assert_eq!(c.max_bytes, Some(500_000));

        let c = Config::from_stem("SeaMaestro_MAX1.5MB").unwrap();
        assert_eq!(c.max_bytes, Some(1_500_000));

        let c = Config::from_stem("SeaMaestro_max500k_webp").unwrap();
        assert_eq!(c.max_bytes, Some(500_000));
        assert!(matches!(c.format, ImageFormat::WebP));

        let c = Config::from_stem("SeaMaestro1920max17").unwrap();
        assert!(matches!(c.target_size, Some(Size::LongEdge(1920))));
        assert_eq!(c.max_bytes, Some(17_000_000));

        let c = Config::from_stem("SeaMaestro_max17mb_webp").unwrap();
        assert_eq!(c.max_bytes, Some(17_000_000));
        assert!(matches!(c.format, ImageFormat::WebP));

        let c = Config::from_stem("SeaMaestro_max17mbwebp").unwrap();
        assert_eq!(c.max_bytes, Some(17_000_000));
        assert!(matches!(c.format, ImageFormat::WebP));

        let c = Config::from_stem("SeaMaestro_max17merge").unwrap();
        assert_eq!(c.max_bytes, Some(17_000_000));
        assert!(c.merge);

        let c = Config::from_stem("SeaMaestro_max17mono").unwrap();
        assert_eq!(c.max_bytes, Some(17_000_000));
        assert!(c.grayscale);

        let c = Config::from_stem("SeaMaestro1920max17m").unwrap();
        assert!(matches!(c.target_size, Some(Size::LongEdge(1920))));
        assert_eq!(c.max_bytes, Some(17_000_000));

        let c = Config::from_stem("SeaMaestro_max0").unwrap();
        assert_eq!(c.max_bytes, None);

        let c = Config::from_stem("SeaMaestro_maxabc").unwrap();
        assert_eq!(c.max_bytes, None);
    }

    #[test]
    fn exe_quality_token_sets_quality_explicit_even_for_default_85() {
        let c = Config::from_stem("SeaMaestro_w800").unwrap();
        assert_eq!(c.quality, 85);
        assert!(!c.quality_explicit);

        let c = Config::from_stem("SeaMaestro_q85").unwrap();
        assert_eq!(c.quality, 85);
        assert!(c.quality_explicit);

        let c = Config::from_stem("SeaMaestro1920jpgq85").unwrap();
        assert_eq!(c.quality, 85);
        assert!(c.quality_explicit);

        let c = Config::from_stem("SeaMaestro_q75_max10mb").unwrap();
        assert_eq!(c.quality, 75);
        assert!(c.quality_explicit);
        assert_eq!(c.max_bytes, Some(10_000_000));
    }

    #[test]
    fn exe_token_max_glued_suffix_backtracks_single_letter_unit() {
        let c = Config::from_stem("SeaMaestro_max500kbw").unwrap();
        assert_eq!(c.max_bytes, Some(500_000));
        assert!(c.grayscale, "max500kbw must backtrack to max500k + bw");

        let c = Config::from_stem("SeaMaestro_max10mmerge").unwrap();
        assert_eq!(c.max_bytes, Some(10_000_000));
        assert!(c.merge, "max10mmerge must parse as max10m + merge");

        let c = Config::from_stem("SeaMaestro_max500kb").unwrap();
        assert_eq!(c.max_bytes, Some(500_000));
        assert!(!c.grayscale, "max500kb must stay 500 KB without grayscale");

        let c = Config::from_stem("SeaMaestro_max17mb").unwrap();
        assert_eq!(c.max_bytes, Some(17_000_000));

        let c = Config::from_stem("SeaMaestro_max500kb_bw").unwrap();
        assert_eq!(c.max_bytes, Some(500_000));
        assert!(c.grayscale);

        let c = Config::from_stem("SeaMaestroCut_max500kbmp").unwrap();
        assert_eq!(c.max_bytes, Some(500_000));
        assert!(matches!(c.format, ImageFormat::Bmp));
        assert!(names_format(&stem_tokens("SeaMaestroCut_max500kbmp")));
    }

    #[test]
    fn exe_token_trim_separated_glued_and_backtracking() {
        use crate::trim::TrimMargin;

        let c = Config::from_stem("SeaMaestro_trim").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Percent(2.0)));

        let c = Config::from_stem("SeaMaestro_trim0").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Px(0)));

        let c = Config::from_stem("SeaMaestro_trim20").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Px(20)));

        let c = Config::from_stem("SeaMaestro_trim20px").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Px(20)));

        let c = Config::from_stem("SeaMaestro_trim5p").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Percent(5.0)));

        let c = Config::from_stem("SeaMaestro_trim5pct").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Percent(5.0)));

        let c = Config::from_stem("SeaMaestro_trim5%").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Percent(5.0)));

        let c = Config::from_stem("SeaMaestro_trim2.5%").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Percent(2.5)));

        let c = Config::from_stem("SeaMaestro_trim5mm").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Mm(5.0)));

        let c = Config::from_stem("SeaMaestroCut_trim").unwrap();
        assert!(c.cut);
        assert_eq!(c.trim, Some(TrimMargin::Percent(2.0)));

        let c = Config::from_stem("SeaMaestroCut_trim20_bgwhite").unwrap();
        assert!(c.cut);
        assert_eq!(c.trim, Some(TrimMargin::Px(20)));
        assert_eq!(c.bg_color.as_deref(), Some("white"));

        let c = Config::from_stem("SeaMaestro_trim5mm_w800").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Mm(5.0)));
        assert!(matches!(c.target_size, Some(Size::Width(800))));

        let c = Config::from_stem("SeaMaestro_trimw800").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Percent(2.0)));
        assert!(matches!(c.target_size, Some(Size::Width(800))));

        // Backtracking on glued tokens starting with 'p'
        let c = Config::from_stem("SeaMaestro_trim20png").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Px(20)));
        assert!(matches!(c.format, ImageFormat::Png));
        assert!(names_format(&stem_tokens("SeaMaestro_trim20png")));

        let c = Config::from_stem("SeaMaestro_trim5ppng").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Percent(5.0)));
        assert!(matches!(c.format, ImageFormat::Png));

        let c = Config::from_stem("SeaMaestro_trim20pdf").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Px(20)));
        assert!(matches!(c.format, ImageFormat::Pdf));

        let c = Config::from_stem("SeaMaestro_trim500_bw").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Px(500)));
        assert!(c.grayscale);

        let c = Config::from_stem("SeaMaestro_trim500bw").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Px(500)));
        assert!(c.grayscale);

        let c = Config::from_stem("SeaMaestro_trim5mm_png").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Mm(5.0)));
        assert!(matches!(c.format, ImageFormat::Png));

        let c = Config::from_stem("SeaMaestro_trim5mmpng").unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Mm(5.0)));
        assert!(matches!(c.format, ImageFormat::Png));

        // Invalid values are rejected
        assert_eq!(Config::from_stem("SeaMaestro_trim9999").unwrap().trim, None);
        assert_eq!(Config::from_stem("SeaMaestro_trim200p").unwrap().trim, None);
        assert_eq!(Config::from_stem("SeaMaestro_trimabc").unwrap().trim, None);
    }

    #[test]
    fn repeated_glued_max_tokens_with_trailing_junk_finish_linearly() {
        let evil = format!("{}z", "max1mbw10".repeat(25));
        let start = std::time::Instant::now();
        let mut c = config();
        assert!(!decompose_and_apply(&mut c, &evil));
        assert!(!names_format(&[evil]));
        assert!(
            start.elapsed() < std::time::Duration::from_millis(200),
            "memoized backtracking must reject repeated glued tokens instantaneously"
        );
    }

    #[test]
    fn rejected_glued_token_does_not_override_cut_png_default() {
        for stem in ["SeaMaestroCut_trim20pngZ", "SeaMaestroCut_q0png"] {
            let mut c = Config::from_stem(stem).expect("stem parses with ignored token");
            assert!(c.cut, "stem {stem} must keep cut=true");
            assert!(
                !names_format(&stem_tokens(stem)),
                "rejected token in {stem} must not count as naming a format"
            );
            cut_format_default(&mut c, names_format(&stem_tokens(stem)));
            assert!(
                matches!(c.format, ImageFormat::Png),
                "Cut build must keep default PNG when glued format token in {stem} was rejected"
            );
        }
    }

    #[test]
    fn glued_cut_trim_and_cm_mm_exe_names_parse_cleanly() {
        use crate::trim::TrimMargin;

        // SeaMaestroCuttrim1000x1000bgwhite -> cut + trim 2% + 1000x1000 + bgwhite + Cut PNG default
        let stem = "SeaMaestroCuttrim1000x1000bgwhite";
        let mut c = Config::from_stem(stem).unwrap();
        assert!(ignored_tokens().is_empty(), "{stem} must not have unknown tokens");
        assert!(c.cut);
        assert_eq!(c.trim, Some(TrimMargin::Percent(2.0)));
        assert!(matches!(c.target_size, Some(Size::Dimensions(1000, 1000))));
        assert_eq!(c.bg_color.as_deref(), Some("white"));
        assert!(!names_format(&stem_tokens(stem)));
        cut_format_default(&mut c, false);
        assert!(matches!(c.format, ImageFormat::Png));

        // SeaMaestroCuttrim1000x1000bgwhitejpg -> explicit JPEG survives
        let stem = "SeaMaestroCuttrim1000x1000bgwhitejpg";
        let mut c = Config::from_stem(stem).unwrap();
        assert!(ignored_tokens().is_empty());
        assert!(c.cut);
        assert_eq!(c.trim, Some(TrimMargin::Percent(2.0)));
        assert!(matches!(c.target_size, Some(Size::Dimensions(1000, 1000))));
        assert_eq!(c.bg_color.as_deref(), Some("white"));
        assert!(names_format(&stem_tokens(stem)));
        cut_format_default(&mut c, true);
        assert!(matches!(c.format, ImageFormat::Jpeg));

        // Explicit unit margins before 1000x1000 or print sizes
        let stem = "SeaMaestroCuttrim20px1000x1000bgwhite";
        let mut c = Config::from_stem(stem).unwrap();
        assert!(ignored_tokens().is_empty());
        assert!(c.cut);
        assert_eq!(c.trim, Some(TrimMargin::Px(20)));
        assert!(matches!(c.target_size, Some(Size::Dimensions(1000, 1000))));
        assert_eq!(c.bg_color.as_deref(), Some("white"));
        assert!(!names_format(&stem_tokens(stem)));
        cut_format_default(&mut c, false);
        assert!(matches!(c.format, ImageFormat::Png));

        let stem = "SeaMaestroCuttrim5p1000x1000bgwhite";
        let c = Config::from_stem(stem).unwrap();
        assert!(ignored_tokens().is_empty());
        assert!(c.cut);
        assert_eq!(c.trim, Some(TrimMargin::Percent(5.0)));
        assert!(matches!(c.target_size, Some(Size::Dimensions(1000, 1000))));
        assert_eq!(c.bg_color.as_deref(), Some("white"));

        let stem = "SeaMaestroCuttrim5mmw20cmbgwhite";
        let c = Config::from_stem(stem).unwrap();
        assert!(ignored_tokens().is_empty());
        assert!(c.cut);
        assert_eq!(c.trim, Some(TrimMargin::Mm(5.0)));
        assert_eq!(c.print_w_cm, Some(20.0));
        assert_eq!(c.bg_color.as_deref(), Some("white"));

        let stem = "SeaMaestroCuttrim1cmw200mmh100mmbgwhite";
        let c = Config::from_stem(stem).unwrap();
        assert!(ignored_tokens().is_empty());
        assert!(c.cut);
        assert_eq!(c.trim, Some(TrimMargin::Cm(1.0)));
        assert_eq!(c.print_w_cm, Some(20.0));
        assert_eq!(c.print_h_cm, Some(10.0));
        assert!(matches!(c.target_size, Some(Size::Dimensions(2362, 1181))));
        assert_eq!(c.bg_color.as_deref(), Some("white"));

        let stem = "SeaMaestroCuttrimw200mmh100mmbgwhite";
        let c = Config::from_stem(stem).unwrap();
        assert!(ignored_tokens().is_empty());
        assert!(c.cut);
        assert_eq!(c.trim, Some(TrimMargin::Percent(2.0)));
        assert_eq!(c.print_w_cm, Some(20.0));
        assert_eq!(c.print_h_cm, Some(10.0));
        assert_eq!(c.bg_color.as_deref(), Some("white"));

        let stem = "SeaMaestroCuttrim0w800bgwhite";
        let c = Config::from_stem(stem).unwrap();
        assert!(ignored_tokens().is_empty());
        assert!(c.cut);
        assert_eq!(c.trim, Some(TrimMargin::Px(0)));
        assert!(matches!(c.target_size, Some(Size::Width(800))));
        assert_eq!(c.bg_color.as_deref(), Some("white"));

        // No collisions with merge/mono/max
        let c = Config::from_stem("SeaMaestro_w200mmmerge").unwrap();
        assert!(ignored_tokens().is_empty());
        assert_eq!(c.print_w_cm, Some(20.0));
        assert!(c.merge);

        let c = Config::from_stem("SeaMaestro_trim5mmmerge").unwrap();
        assert!(ignored_tokens().is_empty());
        assert_eq!(c.trim, Some(TrimMargin::Mm(5.0)));
        assert!(c.merge);

        let c = Config::from_stem("SeaMaestro_trim5merge").unwrap();
        assert!(ignored_tokens().is_empty());
        assert_eq!(c.trim, Some(TrimMargin::Px(5)));
        assert!(c.merge);

        let c = Config::from_stem("SeaMaestro_w200mmmono").unwrap();
        assert!(ignored_tokens().is_empty());
        assert_eq!(c.print_w_cm, Some(20.0));
        assert!(c.grayscale);

        // Regression: SeaMaestroCut_trim20png -> Px(20) + Png (not 2% + size 20)
        let stem = "SeaMaestroCut_trim20png";
        let c = Config::from_stem(stem).unwrap();
        assert!(ignored_tokens().is_empty());
        assert!(c.cut);
        assert_eq!(c.trim, Some(TrimMargin::Px(20)));
        assert!(c.target_size.is_none());
        assert!(matches!(c.format, ImageFormat::Png));
        assert!(names_format(&stem_tokens(stem)));

        // cm in trim EXE tokens and mm in print EXE tokens
        assert_eq!(Config::from_stem("SeaMaestro_trim1cm").unwrap().trim, Some(TrimMargin::Cm(1.0)));
        assert_eq!(Config::from_stem("SeaMaestro_trim0.5cm").unwrap().trim, Some(TrimMargin::Cm(0.5)));
        assert_eq!(Config::from_stem("SeaMaestro_trim0cm").unwrap().trim, Some(TrimMargin::Px(0)));
        assert_eq!(Config::from_stem("SeaMaestro_trim51cm").unwrap().trim, None);

        let c = Config::from_stem("SeaMaestro_w35.5mm").unwrap();
        assert_eq!(c.print_w_cm, Some(3.55));
        assert!(Config::from_stem("SeaMaestro_w200m").unwrap().print_w_cm.is_none());

        // Memoization stays linear on repeated glued trim tokens with trailing junk
        let evil = format!("{}z", "trim1000x1000".repeat(25));
        let start = std::time::Instant::now();
        let mut c = config();
        assert!(!decompose_and_apply(&mut c, &evil));
        assert!(start.elapsed() < std::time::Duration::from_millis(200));
    }
}
