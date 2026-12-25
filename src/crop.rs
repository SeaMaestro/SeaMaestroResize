use rayon::prelude::*;

/// Detection proxy long edge in pixels: the input is downscaled to this before analysis.
const DETECT_LONG_EDGE: u32 = 512;
/// Accepted quad area band, as a fraction of the proxy frame area.
const AREA_MIN: f32 = 0.12;
const AREA_MAX: f32 = 0.95;
const ASPECT_MIN: f32 = 0.4;
const ASPECT_MAX: f32 = 2.5;
const MIN_COMPONENT: usize = 64;

/// Component pixel floor for the threshold sweep: components smaller than `n / this` are skipped.
const COMP_AREA_DIVISOR: usize = 600;
const MAX_HYPOTHESES: usize = 96;
const EDGE_TOP_COMPONENTS: usize = 8;
const EDGE_DILATE_RX: usize = 2;
const EDGE_DILATE_RY: usize = 2;
/// Contour approximation epsilons, as fractions of the contour perimeter.
const APPROX_EPS: [f32; 3] = [0.012, 0.02, 0.032];
const EDGE_SUP_SAMPLES: usize = 32;
const EDGE_SUP_OFFSETS: [f32; 3] = [-1.0, 0.0, 1.0];
const EDGE_SUP_STRONG_FRAC: f32 = 0.35;
const EDGE_SUP_RUN_MIN: usize = 16;
/// Minimum hits out of `EDGE_SUP_SAMPLES` for a side to count as edge-supported.
const EDGE_SUP_MIN_HITS: usize = 22;
/// Frame-hugging tolerance in proxy pixels.
const FRAME_EPS: f32 = 3.0;
const CANNY_HI_FRAC: f32 = 0.90;
const CANNY_HI_FLOOR: u8 = 24;
const CANNY_LO_RATIO: f32 = 0.40;
const STEP_K: [i32; 3] = [3, 6, 10];
const STEP_SHIFT: i32 = 4;
const RING_OFF: i32 = 8;
const RING_SAMPLES_PER_SIDE: usize = 24;
const REGION_CONTRAST_FLOOR: f32 = 0.25;
const REGION_CONTRAST_W_DEFAULT: f32 = 0.75;
const AREA_PRIOR_PEAK: f32 = 0.30;
const AREA_PRIOR_BELOW: f32 = 1.0;
const AREA_PRIOR_ABOVE: f32 = 0.10;
const TIEBREAK_REL_DEFAULT: f32 = 0.90;
const REGION_PICK_MIN_RATIO: f32 = 1.9;
const AREA_FRAGMENT_MAX: f32 = 0.25;
const SHEET_BAND_ASPECT_MIN: f32 = 0.64;
const SHEET_BAND_ASPECT_MAX: f32 = 0.80;
const SHEET_WIDEN_RATIO: f32 = 1.20;
const SHEET_MAX_AREA_FRAC: f32 = 0.90;
/// Fragment guard: a small winner (below this area fraction) whose surrounding ring is the same
/// paper (`ring_bg >= FRAGMENT_BG_MIN`, `ring_fg <= FRAGMENT_FG_MAX`) keeps the full frame.
const FRAGMENT_AREA_MAX: f32 = 0.45;
const FRAGMENT_BG_MIN: f32 = 0.70;
const FRAGMENT_FG_MAX: f32 = 0.90;
const SCORE_MODE_ENV: &str = "SEAMAESTRO_CROP_SCORE";
const STEP_THR_ENV: &str = "SEAMAESTRO_CROP_STEP_THR";
const CONTRAST_W_ENV: &str = "SEAMAESTRO_CROP_CONTRAST_W";
const TIEBREAK_REL_ENV: &str = "SEAMAESTRO_CROP_TIEBREAK";
const HYP_DBG_ENV: &str = "SEAMAESTRO_CROP_DBG_HYPS";
const HYP_DBG_DEFAULT: u8 = 20;
const PICK_MODE_ENV: &str = "SEAMAESTRO_CROP_PICK";
const SHEET_CONTRAST_W: f32 = 0.5;
const WARP_RES_TOL_PX: f32 = 1.0;
const EDGE_REFINE_ENV: &str = "SEAMAESTRO_CROP_EDGE";
const EDGE_REFINE_RES_ENV: &str = "SEAMAESTRO_CROP_EDGE_RES";
const EDGE_REFINE_JUMP_ENV: &str = "SEAMAESTRO_CROP_EDGE_JUMP";
const EDGE_REFINE_SEED_ACCEPT_ENV: &str = "SEAMAESTRO_CROP_EDGE_SEED";
const EDGE_REFINE_PTS_ENV: &str = "SEAMAESTRO_CROP_EDGE_PTS";
const EDGE_REFINE_TOL_ENV: &str = "SEAMAESTRO_CROP_EDGE_TOL";
const EDGE_REFINE_TAIL_ENV: &str = "SEAMAESTRO_CROP_EDGE_TAIL";
const EDGE_REFINE_RATIO_LO_ENV: &str = "SEAMAESTRO_CROP_EDGE_RATIO_LO";
const EDGE_REFINE_RATIO_HI_ENV: &str = "SEAMAESTRO_CROP_EDGE_RATIO_HI";
const REGION_EDGE_SEED_ACCEPT: f32 = 1.05;
const REGION_EDGE_SEED_SRC_ENV: &str = "SEAMAESTRO_CROP_EDGE_SEED_SRC";
const EDGE_REFINE_RAYS: usize = 72;
const EDGE_REFINE_STEP: f32 = 2.0;
const EDGE_REFINE_WIN: usize = 6;
const EDGE_REFINE_JUMP_MIN: f32 = 8.0;
const EDGE_REFINE_JUMP_MAD_K: f32 = 2.0;
const EDGE_REFINE_GRID: usize = 41;
const EDGE_REFINE_TAIL_MAX: f32 = 0.5;
const EDGE_REFINE_RAY_RATIO_LO: f32 = 0.45;
const EDGE_REFINE_RAY_RATIO_HI: f32 = 1.60;
const EDGE_REFINE_PTS_MIN: usize = 8;
const EDGE_REFINE_SIDE_RATIO_LO: f32 = 0.45;
const EDGE_REFINE_SIDE_RATIO_HI: f32 = 1.02;
const EDGE_REFINE_AREA_LO: f32 = 0.45;
const EDGE_REFINE_AREA_HI: f32 = 1.02;
const EDGE_REFINE_DMIN_FRAC: f32 = 0.05;
const EDGE_REFINE_MATCH_FRAC: f32 = 0.35;
const EDGE_REFINE_EDGE_TOL_FRAC: f32 = 0.10;
const EDGE_REFINE_MAX_REACH: f32 = 1.05;


mod paper;

pub(crate) fn deskew(
    img: image::DynamicImage, focal: Option<u32>, reserve: impl FnOnce(u64, u64) -> bool,
) -> image::DynamicImage {
    let (w, h) = (img.width(), img.height());
    if w < 16 || h < 16 {
        return img;
    }
    let corners = match detect_corners(&img, w, h, focal) {
        Some(c) => c,
        None => return img,
    };
    warp(&img, &corners, focal, reserve).unwrap_or(img)
}

struct Hypothesis {
    quad: [(f32, f32); 4],
    area_ratio: f32,
    ok_edges: u32,
    frame_touch: bool,
    score: f32,
    score_region: f32,
    source: &'static str,
    step_ok: u32,
    ring_fg: f32,
    ring_bg: f32,
}

struct VerifyCtx<'a> {
    luma: &'a [u8],
    strong: u8,
    otsu: u8,
    step_thr: u8,
    contrast_w: f32,
    enabled: bool,
}

struct Scratch {
    mask: Vec<u8>,
    edge: Vec<u8>,
    tmp: Vec<u8>,
    closed: Vec<u8>,
    parent: Vec<u32>,
    rank: Vec<u8>,
    area: Vec<u32>,
    seed: Vec<u32>,
    visited: Vec<u8>,
    contour: Vec<(i32, i32)>,
    contour_i: Vec<(i32, i32)>,
    poly: Vec<(f32, f32)>,
    poly2: Vec<(f32, f32)>,
    keep: Vec<bool>,
    pstack: Vec<(usize, usize)>,
    stack: Vec<(usize, usize)>,
}

impl Scratch {
    fn new(n: usize) -> Self {
        Self {
            mask: vec![0u8; n],
            edge: vec![0u8; n],
            tmp: vec![0u8; n],
            closed: vec![0u8; n],
            parent: vec![0u32; n],
            rank: vec![0u8; n],
            area: vec![0u32; n],
            seed: vec![0u32; n],
            visited: vec![0u8; n],
            contour: Vec::with_capacity(4096),
            contour_i: Vec::with_capacity(4096),
            poly: Vec::with_capacity(4096),
            poly2: Vec::with_capacity(4096),
            keep: Vec::with_capacity(4096),
            pstack: Vec::with_capacity(1024),
            stack: Vec::with_capacity(4096),
        }
    }
}

fn crop_setting(key: &str) -> Result<String, std::env::VarError> {
    if cfg!(feature = "crop-tuning") || key == HYP_DBG_ENV {
        std::env::var(key)
    } else if key == SCORE_MODE_ENV && crop_debug() && std::env::var(key).as_deref() == Ok("region") {
        Ok("region".to_owned())
    } else {
        Err(std::env::VarError::NotPresent)
    }
}

fn tuning_enabled() -> bool {
    crop_setting(SCORE_MODE_ENV).is_ok_and(|v| matches!(
        v.trim().to_ascii_lowercase().as_str(), "legacy" | "0" | "region" | "new" | "1"
    ))
}

fn crop_debug() -> bool {
    match std::env::var("SEAMAESTRO_CROP_DEBUG") {
        Ok(v) => !v.is_empty() && v != "0",
        Err(_) => false,
    }
}

fn region_score_enabled() -> bool {
    match crop_setting(SCORE_MODE_ENV) {
        Ok(v) => matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "region" | "new" | "1"
        ),
        Err(_) => false,
    }
}

fn env_u8(key: &str, default: u8) -> u8 {
    match crop_setting(key) {
        Ok(v) => v.trim().parse::<u8>().unwrap_or(default),
        Err(_) => default,
    }
}

fn env_f32(key: &str, default: f32) -> f32 {
    match crop_setting(key) {
        Ok(v) => v.trim().parse::<f32>().ok().filter(|n| n.is_finite()).unwrap_or(default),
        Err(_) => default,
    }
}

fn env_u32(key: &str, default: u32) -> u32 {
    match crop_setting(key) {
        Ok(v) => v.trim().parse::<u32>().unwrap_or(default),
        Err(_) => default,
    }
}

// Inspect coverage before resampling. An isolated page on a clear canvas
// needs contrast at its outer edge. On an opaque desk, render holes white.
// Neither matte is used in the actual warp.
struct PaperLuma<'a>(&'a image::DynamicImage, u16);

fn detector_matte(img: &image::DynamicImage) -> u16 {
    use image::GenericImageView;
    let (w, h) = (img.width() - 1, img.height() - 1);
    let mut clear = 0;
    for i in 0..16 {
        let x = w * (2 * i + 1) / 32;
        let y = h * (2 * i + 1) / 32;
        for (u, v) in [(x, 0), (x, h), (0, y), (w, y)] {
            if img.get_pixel(u, v)[3] < 128 {
                clear += 1;
            }
        }
    }
    if clear >= 48 { 0 } else { 255 }
}

impl image::GenericImageView for PaperLuma<'_> {
    type Pixel = image::Luma<u8>;

    fn dimensions(&self) -> (u32, u32) {
        self.0.dimensions()
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        use image::Pixel;
        let px = self.0.get_pixel(x, y);
        let y = u16::from(px.to_luma().0[0]);
        let a = u16::from(px.0[3]);
        image::Luma([((y * a + self.1 * (255 - a) + 127) / 255) as u8])
    }
}

fn detector_luma(img: &image::DynamicImage, w: u32, h: u32) -> image::GrayImage {
    let filter = image::imageops::FilterType::Triangle;
    if img.color().has_alpha() {
        image::imageops::resize(&PaperLuma(img, detector_matte(img)), w, h, filter)
    } else {
        img.resize_exact(w, h, filter).to_luma8()
    }
}

fn clockwise_page(q: &[(f32, f32); 4]) -> bool {
    (0..4).all(|i| {
        let turn = cross_f(q[i], q[(i + 1) % 4], q[(i + 2) % 4]);
        turn.is_finite() && turn > 0.
    })
}

fn from_proxy(q: [(f32, f32); 4], w: u32, h: u32, dw: u32, dh: u32) -> [(f32, f32); 4] {
    // Each dimension of the detector image is rounded independently.
    q.map(|(x, y)| (x * w as f32 / dw as f32, y * h as f32 / dh as f32))
}

fn detect_corners(img: &image::DynamicImage, w: u32, h: u32, focal: Option<u32>) -> Option<[(f32, f32); 4]> {
    let long = w.max(h);
    let scale = (DETECT_LONG_EDGE as f32 / long as f32).min(1.0);
    let dw = ((w as f32 * scale).round() as u32).max(2);
    let dh = ((h as f32 * scale).round() as u32).max(2);

    let full_size = |q| from_proxy(q, w, h, dw, dh);
    let (small, colour) = if !img.color().has_alpha() && !tuning_enabled() {
        let proxy = img.resize_exact(dw, dh, image::imageops::FilterType::Triangle);
        let gray = proxy.to_luma8();
        let rgb = proxy.into_rgb8();
        let (pixels, _) = rgb.as_raw().as_chunks::<3>();
        if let Some((method, quad)) = paper::detect(pixels, gray.as_raw(), dw as usize, dh as usize, focal) {
            if method == "hold" {
                if crop_debug() {
                    eprintln!("  [crop] proxy {dw}x{dh} img={w}x{h} hypotheses=0 -> keep frame");
                }
                return None;
            }
            if clockwise_page(&quad) {
                let full = full_size(quad);
                if crop_debug() {
                    eprintln!("  [crop] proxy {dw}x{dh} img={w}x{h} hypotheses=1");
                    eprintln!("  [crop] pick reason={method} idx=0 quad=[{}]", fmt_pts(&full).trim_end_matches(';'));
                }
                if paper::ambiguous(&full, w as f32, h as f32)
                    && !(method == "surface"
                        && paper::support::side_sheet(pixels, gray.as_raw(), dw as usize, dh as usize, &quad))
                {
                    if crop_debug() {
                        eprintln!("  [crop] unreliable clipped outline -> keep frame");
                    }
                    return None;
                }
                return Some(full);
            }
            // Invalid geometry is not a request to keep the original frame.
        }
        (gray, Some(rgb))
    } else {
        (detector_luma(img, dw, dh), None)
    };
    let (dwi, dhi) = (dw as usize, dh as usize);
    let n = dwi * dhi;
    let luma = small.as_raw();

    let soft = box_blur_gray(luma, dwi, dhi, 1);

    let mag_sharp = sobel_l1(luma, dwi, dhi);
    let mag_soft = sobel_l1(&soft, dwi, dhi);
    let strong = strong_threshold(&mag_sharp);

    let vctx = VerifyCtx {
        luma: &soft,
        strong,
        otsu: otsu(&hist256(&soft)),
        step_thr: env_u8(STEP_THR_ENV, strong.max(6)),
        contrast_w: env_f32(CONTRAST_W_ENV, REGION_CONTRAST_W_DEFAULT),
        enabled: region_score_enabled(),
    };

    let mut sc = Scratch::new(n);
    let mut hyp: Vec<Hypothesis> = Vec::with_capacity(MAX_HYPOTHESES);

    detect_by_edges(&mag_soft, &mag_sharp, dwi, dhi, &mut sc, &mut hyp, &vctx);
    detect_by_threshold(&soft, &mag_sharp, dwi, dhi, &mut sc, &mut hyp, &vctx);

    if hyp.is_empty() {
        if crop_debug() {
            eprintln!(
                "  [crop] proxy {}x{} img={}x{} strong={} hypotheses=0",
                dwi, dhi, w, h, strong
            );
        }
        return None;
    }

    hyp.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let dbg_paper = if crop_debug() {
        Some(paper_mask(vctx.luma, dwi, dhi, vctx.otsu))
    } else {
        None
    };
    let dbg_paper_px = dbg_paper
        .as_ref()
        .map(|p| p.iter().filter(|&&v| v != 0).count())
        .unwrap_or(0);
    let dbg_full = if crop_debug() {
        Some(detector_luma(img, w, h))
    } else {
        None
    };
    if crop_debug() {
        eprintln!(
            "  [crop] proxy {}x{} img={}x{} strong={} hypotheses={}",
            dwi,
            dhi,
            w,
            h,
            strong,
            hyp.len()
        );
        eprintln!(
            "  [crop] mode={} otsu={} step_thr={} contrast_w={:.2}",
            if vctx.enabled { "region" } else { "legacy" },
            vctx.otsu,
            vctx.step_thr,
            vctx.contrast_w
        );
        let dbg_hyp_max = env_u8(HYP_DBG_ENV, HYP_DBG_DEFAULT) as usize;
        for (i, c) in hyp.iter().take(dbg_hyp_max).enumerate() {
            let q = c.quad;
            let full = full_size(q);
            let paper_cover = match dbg_paper.as_ref() {
                Some(p) => quad_mask_stats(&q, p, dwi, dhi, dbg_paper_px).0,
                None => 0.0,
            };
            let quad = format!(
                "quad=[{:.1},{:.1};{:.1},{:.1};{:.1},{:.1};{:.1},{:.1}]",
                full[0].0,
                full[0].1,
                full[1].0,
                full[1].1,
                full[2].0,
                full[2].1,
                full[3].0,
                full[3].1
            );
            eprintln!(
                "  [crop]   #{} {:<6} area={:.3} edges={} frame={} score={:.4} step={}/4 fg={:.2} bg={:.2} cover={:.2} {}",
                i,
                c.source,
                c.area_ratio,
                c.ok_edges,
                u8::from(c.frame_touch),
                c.score,
                c.step_ok,
                c.ring_fg,
                c.ring_bg,
                paper_cover,
                quad
            );
        }
    }

    let region_idx = region_pick_index(&hyp);
    let (pick_idx, pick_reason) = pick_index(&hyp, vctx.enabled, dwi as f32, dhi as f32);
    if crop_debug() {
        let pq = full_size(hyp[pick_idx].quad);
        eprintln!(
            "  [crop] pick reason={} idx={} area={:.3} winner_area={:.3} region_area={:.3} ratio={:.2} quad=[{:.1},{:.1};{:.1},{:.1};{:.1},{:.1};{:.1},{:.1}]",
            pick_reason,
            pick_idx,
            hyp[pick_idx].area_ratio,
            hyp[0].area_ratio,
            hyp[region_idx].area_ratio,
            hyp[region_idx].area_ratio / hyp[0].area_ratio.max(1e-6),
            pq[0].0,
            pq[0].1,
            pq[1].0,
            pq[1].1,
            pq[2].0,
            pq[2].1,
            pq[3].0,
            pq[3].1
        );
    }
    if crop_debug() {
        let (ink_on, ink_out) = edge_ink_stats(&hyp[pick_idx].quad, vctx.luma, dwi, dhi, vctx.otsu);
        eprintln!(
            "  [crop] pick edge ink_on={:.2} ink_out={:.2} thr={}",
            ink_on, ink_out, vctx.otsu
        );
        let (po_all, po_side, po_med, po_tail) =
            edge_paper_out_stats(&hyp[pick_idx].quad, vctx.luma, dwi, dhi);
        eprintln!(
            "  [crop] pick paper_out={:.2} sides=[{:.2} {:.2} {:.2} {:.2}] med={:.0} tail={:.0}",
            po_all, po_side[0], po_side[1], po_side[2], po_side[3], po_med, po_tail
        );
        if region_idx != pick_idx {
            let (ro_all, ro_side, ro_med, ro_tail) =
                edge_paper_out_stats(&hyp[region_idx].quad, vctx.luma, dwi, dhi);
            eprintln!(
                "  [crop] region paper_out={:.2} sides=[{:.2} {:.2} {:.2} {:.2}] med={:.0} tail={:.0}",
                ro_all, ro_side[0], ro_side[1], ro_side[2], ro_side[3], ro_med, ro_tail
            );
        }
    }
    if crop_debug() {
        let ink = ink_mask(vctx.luma, dwi, dhi, vctx.otsu);
        let ink_px = ink.iter().filter(|&&v| v != 0).count();
        let (legacy_idx, legacy_reason) = pick_index_mode(
            &hyp,
            false,
            pick_mode_area_contrast(),
            dwi as f32,
            dhi as f32,
        );
        let region_idx = region_pick_index(&hyp);
        let (share_region, _) = quad_mask_stats(&hyp[region_idx].quad, &ink, dwi, dhi, ink_px);
        let (share_legacy, _) = quad_mask_stats(&hyp[legacy_idx].quad, &ink, dwi, dhi, ink_px);
        eprintln!(
            "  [crop] pick ink region={:.3} legacy={:.3} legacy_reason={} lost={:.3} ink_px={}",
            share_region,
            share_legacy,
            legacy_reason,
            1.0 - share_region / share_legacy.max(1e-6),
            ink_px
        );
        if let Some(paper) = dbg_paper.as_ref() {
            let (cov_r, dens_r) = quad_mask_stats(&hyp[region_idx].quad, paper, dwi, dhi, dbg_paper_px);
            let (cov_l, dens_l) = quad_mask_stats(&hyp[legacy_idx].quad, paper, dwi, dhi, dbg_paper_px);
            eprintln!(
                "  [crop] pick paper px={} frac={:.3} reg_cover={:.2} reg_dens={:.2} reg_out={:.2} leg_cover={:.2} leg_dens={:.2} leg_out={:.2}",
                dbg_paper_px,
                dbg_paper_px as f32 / (dwi * dhi) as f32,
                cov_r,
                dens_r,
                edge_mask_out(&hyp[region_idx].quad, paper, dwi, dhi),
                cov_l,
                dens_l,
                edge_mask_out(&hyp[legacy_idx].quad, paper, dwi, dhi)
            );
        }
        if let Some(full) = dbg_full.as_ref() {
            let raw = full.as_raw();
            let fw = full.width() as usize;
            let fh = full.height() as usize;
            let (ink_base, ink_ring, step_med) = ring_ink_probe(
                raw,
                fw,
                fh,
                &full_size(hyp[region_idx].quad),
                &full_size(hyp[legacy_idx].quad),
                vctx.otsu,
            );
            eprintln!(
                "  [crop] pick ring ink_base={} ink_ring={} share={:.3} step={:.1}",
                ink_base,
                ink_ring,
                if ink_base == 0 {
                    0.0
                } else {
                    ink_ring as f32 / ink_base as f32
                },
                step_med
            );
        }
    }
    // A degenerate winner (duplicate vertex / zero-cross) can slip through `validate_reason`, so the
    // guard only fires on a proper convex quad; otherwise `warp` must report `reason=hull` itself.
    if hull_is_quad(&hyp[pick_idx].quad) && winner_is_fragment(&hyp[pick_idx]) {
        if crop_debug() {
            eprintln!(
                "  [crop] fragment guard idx={} area={:.3} fg={:.2} bg={:.2} -> keep frame",
                pick_idx, hyp[pick_idx].area_ratio, hyp[pick_idx].ring_fg, hyp[pick_idx].ring_bg
            );
        }
        return None;
    }

    let pick = hyp[pick_idx].quad;
    let (legacy_idx, legacy_reason) =
        pick_index_mode(&hyp, false, pick_mode_area_contrast(), dwi as f32, dhi as f32);
    let refine_on = edge_refine_enabled();
    let region_legacy_seed = vctx.enabled && region_edge_seed_legacy();
    let (seed, seed_src) = if region_legacy_seed {
        (hyp[legacy_idx].quad, "legacy")
    } else {
        (pick, "pick")
    };
    let pick = if refine_on {
        let eres = env_u32(EDGE_REFINE_RES_ENV, 0);
        let (edge_img, ew, eh, ekx, eky) = if eres > DETECT_LONG_EDGE {
            let s = (eres as f32 / long as f32).min(1.0);
            let ew = ((w as f32 * s).round() as u32).max(2);
            let eh = ((h as f32 * s).round() as u32).max(2);
            let g = detector_luma(img, ew, eh);
            (Some(g), ew as usize, eh as usize, ew as f32 / dwi as f32, eh as f32 / dhi as f32)
        } else {
            (None, dwi, dhi, 1.0, 1.0)
        };
        let edge_luma: &[u8] = match edge_img.as_ref() {
            Some(g) => g.as_raw(),
            None => &soft,
        };
        let ek = (ekx + eky) * 0.5;
        let ercfg = EdgeRefineCfg::from_env();
        let seed_hi: [(f32, f32); 4] = std::array::from_fn(|i| (seed[i].0 * ekx, seed[i].1 * eky));
        let (refined, st) = refine_pick_by_ray_edge_scaled(edge_luma, ew, eh, &seed_hi, ek, &ercfg);
        if crop_debug() {
            eprintln!(
                "  [crop] edge refine seed={} reason={} res={} k={:.2} step={:.2} win={} jump={:.1} pts={} tol={:.2} tail={:.2} ratio={:.2}..{:.2} sides=[{} {} {} {}] gate={} rays=[{} {} {} {} {} {} {}]",
                seed_src,
                legacy_reason,
                eres,
                ek,
                st.step,
                st.win,
                st.jump_thr,
                st.pts_min,
                st.tol_frac,
                st.tail_max,
                st.ratio_lo,
                st.ratio_hi,
                st.sides[0],
                st.sides[1],
                st.sides[2],
                st.sides[3],
                st.gate,
                st.rays[0],
                st.rays[1],
                st.rays[2],
                st.rays[3],
                st.rays[4],
                st.rays[5],
                st.rays[6]
            );
        }
        match refined {
            Some(rq) => {
                let rq: [(f32, f32); 4] =
                    std::array::from_fn(|i| (rq[i].0 / ekx, rq[i].1 / eky));
                let accept = env_f32(EDGE_REFINE_SEED_ACCEPT_ENV, REGION_EDGE_SEED_ACCEPT);
                // Region mode: the refine step is a shrinker, not an extender. A refined quad wider than
                // the region pick means the rays latched onto the desk/background instead of the sheet
                // edge (see `REGION_EDGE_SEED_ACCEPT`), so the region pick stays.
                let keep_region = region_legacy_seed && polygon_area(&rq) > accept * polygon_area(&pick);
                let chosen = if keep_region { pick } else { rq };
                if crop_debug() {
                    eprintln!(
                        "  [crop] edge refine area={:.3}->{:.3} region={:.3} {} quad=[{:.1},{:.1};{:.1},{:.1};{:.1},{:.1};{:.1},{:.1}]",
                        polygon_area(&seed) / (dwi * dhi) as f32,
                        polygon_area(&chosen) / (dwi * dhi) as f32,
                        hyp[region_idx].area_ratio,
                        if keep_region { "rejected(region tighter)" } else { "accepted" },
                        chosen[0].0,
                        chosen[0].1,
                        chosen[1].0,
                        chosen[1].1,
                        chosen[2].0,
                        chosen[2].1,
                        chosen[3].0,
                        chosen[3].1
                    );
                }
                chosen
            }
            None => {
                if crop_debug() {
                    eprintln!("  [crop] edge refine no-op -> pick kept");
                }
                pick
            }
        }
    } else {
        pick
    };

    // A contour assembled with the image border may cut straight across
    // a bright document. Keep the photograph if the apparent edge is
    // actually a continuous surface with a transverse boundary.
    if !img.color().has_alpha() && !tuning_enabled() && hull_is_quad(&pick)
        && cuts_across_sheet(&pick, &soft, dwi, dhi)
    {
        if crop_debug() {
            eprintln!("  [crop] contour crosses paper -> keep frame");
        }
        return None;
    }
    if let Some(rgb) = colour {
        let (pixels, _) = rgb.as_raw().as_chunks::<3>();
        if paper::ambiguous(&full_size(pick), w as f32, h as f32)
            || !paper::support::credible_fallback(pixels, luma, dwi, dhi, &pick) {
            if crop_debug() {
                eprintln!("  [crop] uncertain contour -> keep frame");
            }
            return None;
        }
    }
    Some(full_size(pick))
}

fn cuts_across_sheet(q: &[(f32, f32); 4], luma: &[u8], w: usize, h: usize) -> bool {
    let touches_frame = q.iter().any(|&(x, y)| {
        x.min(y).min(w as f32 - x).min(h as f32 - y) <= FRAME_EPS
    });
    if !touches_frame {
        return false;
    }
    for side in 0..4 {
        let (x, y) = q[side];
        let (u, v) = q[(side + 1) % 4];
        let (dx, dy) = (u - x, v - y);
        let step = RING_OFF as f32 / dx.hypot(dy).max(1.);
        // Sample both sides and the edge. Missing samples provide no vote.
        // Only a sustained light patch ending abruptly on a dark surface
        // qualifies. A blank border or a single glint is insufficient.
        let strip: [i8; EDGE_SUP_SAMPLES] = std::array::from_fn(|i| {
            let t = (i as f32 + 0.5) / EDGE_SUP_SAMPLES as f32;
            let mut lo = u8::MAX;
            let mut hi = 0;
            for r in [-step, 0., step] {
                let Some(p) = sample_luma(luma, w, h, x + t * dx - r * dy, y + t * dy + r * dx)
                else {
                    return 0;
                };
                lo = lo.min(p);
                hi = hi.max(p);
            }
            if lo >= 176 && hi - lo < 24 {
                1
            } else if hi < 128 {
                -1
            } else {
                0
            }
        });
        // A diagonal boundary can occupy one mixed sample.
        if strip.windows(4).any(|s| matches!(s, [1, 1, 1, -1] | [-1, 1, 1, 1]))
            || strip.windows(5).any(|s| matches!(s, [1, 1, 1, 0, -1] | [-1, 0, 1, 1, 1]))
        {
            return true;
        }
    }
    false
}

fn region_score(
    area_ratio: f32,
    s_stats: &[(usize, usize); 4],
    contrast: f32,
    contrast_w: f32,
) -> f32 {
    let support: f32 = s_stats
        .iter()
        .map(|&(cnt, _)| (cnt as f32 / EDGE_SUP_SAMPLES as f32).min(1.0))
        .sum::<f32>()
        / 4.0;
    let mut score = 0.05 + 0.30 * support;
    score *= (REGION_CONTRAST_FLOOR + contrast_w * contrast.clamp(0.0, 1.0)).clamp(0.05, 1.0);
    let area_prior = if area_ratio < AREA_PRIOR_PEAK {
        1.0 - (AREA_PRIOR_PEAK - area_ratio) * AREA_PRIOR_BELOW
    } else {
        1.0 - (area_ratio - AREA_PRIOR_PEAK) * AREA_PRIOR_ABOVE
    };
    score * area_prior.clamp(0.15, 1.0)
}

fn region_pick_index(hyp: &[Hypothesis]) -> usize {
    let mut top = 0.0f32;
    for c in hyp {
        if c.score_region > top {
            top = c.score_region;
        }
    }
    let tol = top * env_f32(TIEBREAK_REL_ENV, TIEBREAK_REL_DEFAULT);
    let mut idx = 0usize;
    let mut area = f32::MIN;
    for (i, c) in hyp.iter().enumerate() {
        if c.score_region >= tol && c.area_ratio >= area {
            idx = i;
            area = c.area_ratio;
        }
    }
    if area == f32::MIN {
        0
    } else {
        idx
    }
}

fn quad_aspect(q: &[(f32, f32); 4]) -> f32 {
    let w = dist(q[0], q[1]) + dist(q[2], q[3]);
    let h = dist(q[1], q[2]) + dist(q[3], q[0]);
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    let a = w / h;
    if a > 1.0 {
        1.0 / a
    } else {
        a
    }
}

fn sheet_widen_ok(q: &[(f32, f32); 4], area_ratio: f32, w: f32, h: f32) -> bool {
    area_ratio < SHEET_MAX_AREA_FRAC && !frame_hugging(q, w, h)
}

fn winner_is_fragment(c: &Hypothesis) -> bool {
    let ring_measured = c.ring_fg > 0.0 || c.ring_bg > 0.0;
    ring_measured
        && c.area_ratio < FRAGMENT_AREA_MAX
        && (c.ring_fg <= c.ring_bg
            || (c.ring_bg >= FRAGMENT_BG_MIN && c.ring_fg <= FRAGMENT_FG_MAX))
}

fn sheet_largest_ok_index(hyp: &[Hypothesis], w: f32, h: f32) -> Option<usize> {
    let mut idx = None;
    let mut area = f32::MIN;
    for (i, c) in hyp.iter().enumerate() {
        if c.area_ratio > area && sheet_widen_ok(&c.quad, c.area_ratio, w, h) {
            area = c.area_ratio;
            idx = Some(i);
        }
    }
    idx
}

fn sheet_band_max_index(hyp: &[Hypothesis], w: f32, h: f32) -> Option<usize> {
    let mut idx = None;
    let mut area = 0.0f32;
    for (i, c) in hyp.iter().enumerate() {
        let a = quad_aspect(&c.quad);
        if (SHEET_BAND_ASPECT_MIN..=SHEET_BAND_ASPECT_MAX).contains(&a)
            && c.area_ratio > area
            && sheet_widen_ok(&c.quad, c.area_ratio, w, h)
        {
            area = c.area_ratio;
            idx = Some(i);
        }
    }
    idx
}

fn sheet_contrast_area_index(hyp: &[Hypothesis]) -> Option<usize> {
    let mut idx = None;
    let mut best = f32::MIN;
    for (i, c) in hyp.iter().enumerate() {
        let s = c.area_ratio + SHEET_CONTRAST_W * (c.ring_fg - c.ring_bg);
        if s > best {
            best = s;
            idx = Some(i);
        }
    }
    idx
}

fn pick_mode_area_contrast() -> bool {
    match crop_setting(PICK_MODE_ENV) {
        Ok(v) => matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "areactr" | "area_contrast" | "ctr"
        ),
        Err(_) => false,
    }
}

fn pick_index(hyp: &[Hypothesis], region_mode: bool, w: f32, h: f32) -> (usize, &'static str) {
    pick_index_mode(hyp, region_mode, pick_mode_area_contrast(), w, h)
}

fn pick_index_mode(
    hyp: &[Hypothesis],
    region_mode: bool,
    area_contrast_mode: bool,
    w: f32,
    h: f32,
) -> (usize, &'static str) {
    if region_mode {
        return (region_pick_index(hyp), "region_tiebreak");
    }
    if area_contrast_mode {
        if let Some(idx) = sheet_contrast_area_index(hyp) {
            return (idx, "legacy_area_contrast");
        }
    }
    if hyp[0].area_ratio < AREA_FRAGMENT_MAX {
        if let Some(idx) = sheet_largest_ok_index(hyp, w, h) {
            return (idx, "legacy_fragment");
        }
    }
    if let Some(band) = sheet_band_max_index(hyp, w, h) {
        if hyp[band].area_ratio >= SHEET_WIDEN_RATIO * hyp[0].area_ratio.max(1e-6) {
            return (band, "legacy_sheet_band");
        }
    }
    let region_idx = region_pick_index(hyp);
    if hyp[region_idx].area_ratio >= REGION_PICK_MIN_RATIO * hyp[0].area_ratio {
        return (region_idx, "legacy_page_detector");
    }
    (0, "legacy_score")
}

fn edge_refine_enabled() -> bool {
    match crop_setting(EDGE_REFINE_ENV) {
        Ok(v) => !v.is_empty() && v != "0",
        Err(_) => false,
    }
}

fn region_edge_seed_legacy() -> bool {
    match crop_setting(REGION_EDGE_SEED_SRC_ENV) {
        Ok(v) => {
            let v = v.trim().to_ascii_lowercase();
            v == "legacy" || v == "1"
        }
        Err(_) => false,
    }
}

fn quad_center(q: &[(f32, f32); 4]) -> (f32, f32) {
    let mut x = 0.0;
    let mut y = 0.0;
    for p in q.iter() {
        x += p.0;
        y += p.1;
    }
    (x / 4.0, y / 4.0)
}

fn quad_orientation(q: &[(f32, f32); 4]) -> f32 {
    let mut s = 0.0;
    for i in 0..4 {
        let j = (i + 1) & 3;
        s += q[i].0 * q[j].1 - q[j].0 * q[i].1;
    }
    if s >= 0.0 {
        1.0
    } else {
        -1.0
    }
}

fn quad_contains(q: &[(f32, f32); 4], sgn: f32, x: f32, y: f32) -> bool {
    for i in 0..4 {
        let a = q[i];
        let b = q[(i + 1) & 3];
        let cr = (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0);
        if cr * sgn < 0.0 {
            return false;
        }
    }
    true
}

fn ray_quad_exit(q: &[(f32, f32); 4], cx: f32, cy: f32, dx: f32, dy: f32) -> f32 {
    let mut best = -1.0f32;
    for i in 0..4 {
        let a = q[i];
        let b = q[(i + 1) & 3];
        let ex = b.0 - a.0;
        let ey = b.1 - a.1;
        let den = dx * ey - dy * ex;
        if den.abs() < 1e-12 {
            continue;
        }
        let px = a.0 - cx;
        let py = a.1 - cy;
        let t = (px * ey - py * ex) / den;
        let u = (px * dy - py * dx) / den;
        if t > best && (-0.0005..=1.0005).contains(&u) {
            best = t;
        }
    }
    best
}

fn ray_frame_exit(cx: f32, cy: f32, dx: f32, dy: f32, w: usize, h: usize) -> f32 {
    let mut t = f32::MAX;
    if dx > 1e-9 {
        t = t.min((w as f32 - 1.0 - cx) / dx);
    } else if dx < -1e-9 {
        t = t.min((0.0 - cx) / dx);
    }
    if dy > 1e-9 {
        t = t.min((h as f32 - 1.0 - cy) / dy);
    } else if dy < -1e-9 {
        t = t.min((0.0 - cy) / dy);
    }
    t
}

fn median_in_place(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return f32::NAN;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

fn fit_principal_line(pts: &[(f32, f32)]) -> Option<(f32, f32, f32, f32)> {
    if pts.len() < 2 {
        return None;
    }
    let n = pts.len() as f32;
    let mx = pts.iter().map(|p| p.0).sum::<f32>() / n;
    let my = pts.iter().map(|p| p.1).sum::<f32>() / n;
    let mut sxx = 0.0f32;
    let mut syy = 0.0f32;
    let mut sxy = 0.0f32;
    for p in pts.iter() {
        let dx = p.0 - mx;
        let dy = p.1 - my;
        sxx += dx * dx;
        syy += dy * dy;
        sxy += dx * dy;
    }
    if sxx + syy <= 1e-6 {
        return None;
    }
    let th = 0.5 * (2.0 * sxy).atan2(sxx - syy);
    Some((mx, my, th.cos(), th.sin()))
}

fn line_cross(l1: (f32, f32, f32, f32), l2: (f32, f32, f32, f32)) -> Option<(f32, f32)> {
    let den = l1.2 * l2.3 - l1.3 * l2.2;
    if den.abs() < 1e-6 {
        return None;
    }
    let t = ((l2.0 - l1.0) * l2.3 - (l2.1 - l1.1) * l2.2) / den;
    Some((l1.0 + t * l1.2, l1.1 + t * l1.3))
}

fn nearest_edge_index(q: &[(f32, f32); 4], p: (f32, f32)) -> Option<(usize, f32)> {
    let mut best: Option<(usize, f32)> = None;
    for i in 0..4 {
        let a = q[i];
        let b = q[(i + 1) & 3];
        let ex = b.0 - a.0;
        let ey = b.1 - a.1;
        let l2 = ex * ex + ey * ey;
        if l2 <= 1e-6 {
            continue;
        }
        let t = ((p.0 - a.0) * ex + (p.1 - a.1) * ey) / l2;
        if !(-0.05..=1.05).contains(&t) {
            continue;
        }
        let tc = t.clamp(0.0, 1.0);
        let qx = a.0 + ex * tc;
        let qy = a.1 + ey * tc;
        let d = ((p.0 - qx) * (p.0 - qx) + (p.1 - qy) * (p.1 - qy)).sqrt();
        if best.map(|(_, bd)| d < bd).unwrap_or(true) {
            best = Some((i, d));
        }
    }
    best
}


struct EdgeRefineCfg {
    jump_min: f32,
    pts_min: usize,
    tol_frac: f32,
    tail_max: f32,
    ratio_lo: f32,
    ratio_hi: f32,
}

impl EdgeRefineCfg {
    fn from_env() -> Self {
        Self {
            jump_min: env_f32(EDGE_REFINE_JUMP_ENV, EDGE_REFINE_JUMP_MIN),
            pts_min: env_u32(EDGE_REFINE_PTS_ENV, EDGE_REFINE_PTS_MIN as u32).max(2) as usize,
            tol_frac: env_f32(EDGE_REFINE_TOL_ENV, EDGE_REFINE_EDGE_TOL_FRAC),
            tail_max: env_f32(EDGE_REFINE_TAIL_ENV, EDGE_REFINE_TAIL_MAX),
            ratio_lo: env_f32(EDGE_REFINE_RATIO_LO_ENV, EDGE_REFINE_RAY_RATIO_LO),
            ratio_hi: env_f32(EDGE_REFINE_RATIO_HI_ENV, EDGE_REFINE_RAY_RATIO_HI),
        }
    }
}

impl Default for EdgeRefineCfg {
    fn default() -> Self {
        Self {
            jump_min: EDGE_REFINE_JUMP_MIN,
            pts_min: EDGE_REFINE_PTS_MIN,
            tol_frac: EDGE_REFINE_EDGE_TOL_FRAC,
            tail_max: EDGE_REFINE_TAIL_MAX,
            ratio_lo: EDGE_REFINE_RAY_RATIO_LO,
            ratio_hi: EDGE_REFINE_RAY_RATIO_HI,
        }
    }
}

struct EdgeRefineStats {
    rays: [usize; 7],
    sides: [usize; 4],
    gate: &'static str,
    step: f32,
    win: usize,
    jump_thr: f32,
    pts_min: usize,
    tol_frac: f32,
    tail_max: f32,
    ratio_lo: f32,
    ratio_hi: f32,
}

#[allow(clippy::neg_cmp_op_on_partial_ord)]
fn refine_pick_by_ray_edge_scaled(
    luma: &[u8],
    w: usize,
    h: usize,
    pick: &[(f32, f32); 4],
    k: f32,
    cfg: &EdgeRefineCfg,
) -> (Option<[(f32, f32); 4]>, EdgeRefineStats) {
    let k = k.max(0.25);
    let step = (EDGE_REFINE_STEP * k).max(0.5);
    let win = ((EDGE_REFINE_WIN as f32) * k).round().max(2.0) as usize;
    let jump_min = cfg.jump_min;
    let pts_min = cfg.pts_min;
    let tol_frac = cfg.tol_frac;
    let tail_max = cfg.tail_max;
    let ratio_lo = cfg.ratio_lo;
    let ratio_hi = cfg.ratio_hi;
    let mut st = EdgeRefineStats {
        rays: [0usize; 7],
        sides: [0usize; 4],
        gate: "",
        step,
        win,
        jump_thr: jump_min,
        pts_min,
        tol_frac,
        tail_max,
        ratio_lo,
        ratio_hi,
    };
    if w < 16 || h < 16 || luma.len() < w * h {
        return (None, st);
    }
    let pick_area = polygon_area(pick);
    if !(pick_area > 1.0) {
        return (None, st);
    }
    let (cx, cy) = quad_center(pick);
    let sgn = quad_orientation(pick);
    let mut bx0 = f32::MAX;
    let mut bx1 = f32::MIN;
    let mut by0 = f32::MAX;
    let mut by1 = f32::MIN;
    for p in pick.iter() {
        bx0 = bx0.min(p.0);
        bx1 = bx1.max(p.0);
        by0 = by0.min(p.1);
        by1 = by1.max(p.1);
    }
    bx0 = bx0.max(0.0);
    by0 = by0.max(0.0);
    bx1 = bx1.min((w - 1) as f32);
    by1 = by1.min((h - 1) as f32);
    if bx1 <= bx0 || by1 <= by0 {
        return (None, st);
    }
    let grid = EDGE_REFINE_GRID as f32;
    let mut paper: Vec<f32> = Vec::with_capacity(EDGE_REFINE_GRID * EDGE_REFINE_GRID);
    for iy in 0..EDGE_REFINE_GRID {
        let yy = by0 + (by1 - by0) * (iy as f32 + 0.5) / grid;
        for ix in 0..EDGE_REFINE_GRID {
            let xx = bx0 + (bx1 - bx0) * (ix as f32 + 0.5) / grid;
            if !quad_contains(pick, sgn, xx, yy) {
                continue;
            }
            let xi = (xx.round() as i32).clamp(0, w as i32 - 1) as usize;
            let yi = (yy.round() as i32).clamp(0, h as i32 - 1) as usize;
            paper.push(luma[yi * w + xi] as f32);
        }
    }
    if paper.len() < 16 {
        return (None, st);
    }
    let internal = median_in_place(&mut paper);
    let mut dev: Vec<f32> = paper.iter().map(|v| (v - internal).abs()).collect();
    let mad = median_in_place(&mut dev);
    let jump_thr = jump_min.max(EDGE_REFINE_JUMP_MAD_K * mad);
    st.jump_thr = jump_thr;
    let tail_lim = (2.0 * mad).max(4.0);

    let diag_pick = dist(pick[0], pick[2])
        .max(dist(pick[1], pick[3]))
        .max(1e-6);
    let edge_tol = tol_frac * diag_pick;

    let mut side_pts: [Vec<(f32, f32)>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let mut side_ratio: [Vec<f32>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let winf = win as f32;
    for k in 0..EDGE_REFINE_RAYS {
        let th = std::f32::consts::TAU * (k as f32 + 0.5) / EDGE_REFINE_RAYS as f32;
        let (dx, dy) = (th.cos(), th.sin());
        let rp = ray_quad_exit(pick, cx, cy, dx, dy);
        if !(rp > 0.0) {
            st.rays[0] += 1;
            continue;
        }
        let re = ray_frame_exit(cx, cy, dx, dy, w, h);
        if !re.is_finite() {
            st.rays[1] += 1;
            continue;
        }
        let steps = (re / step).floor() as i32;
        if steps < (4 * win) as i32 {
            st.rays[2] += 1;
            continue;
        }
        let n = steps as usize;
        let mut prof = vec![0f32; n + 1];
        for (i, v) in prof.iter_mut().enumerate() {
            let px = cx + i as f32 * step * dx;
            let py = cy + i as f32 * step * dy;
            let xi = (px.round() as i32).clamp(0, w as i32 - 1) as usize;
            let yi = (py.round() as i32).clamp(0, h as i32 - 1) as usize;
            *v = luma[yi * w + xi] as f32;
        }
        let mut in_sum: f32 = prof[..win].iter().sum();
        let mut out_sum: f32 = prof[win..2 * win].iter().sum();
        let mut best_t: i32 = -1;
        let mut best_c = 0.0f32;
        let mut best_d = f32::MAX;
        let mut best_in = 0.0f32;
        let reach = ((rp * EDGE_REFINE_MAX_REACH) / step).floor() as i32;
        let hi = (n as i32 - win as i32).min(reach);
        for t in win as i32..=hi {
            let in_avg = in_sum / winf;
            let out_avg = out_sum / winf;
            let c = (in_avg - out_avg).abs();
            if c >= jump_thr {
                let dd = (t as f32 * step - rp).abs();
                if c > best_c + 1e-4 || (c >= best_c - 1e-4 && dd < best_d) {
                    best_c = c;
                    best_d = dd;
                    best_t = t;
                    best_in = in_avg;
                }
            }
            let ti = t as usize;
            in_sum += prof[ti] - prof[ti - win];
            if t + win as i32 <= n as i32 {
                out_sum += prof[ti + win] - prof[ti];
            }
        }
        if best_t < 0 {
            st.rays[3] += 1;
            continue;
        }
        let mut same = 0usize;
        let mut tot = 0usize;
        for p in &prof[best_t as usize..=n] {
            tot += 1;
            if (p - best_in).abs() <= tail_lim {
                same += 1;
            }
        }
        let tf = if tot > 0 {
            same as f32 / tot as f32
        } else {
            1.0
        };
        if tf > tail_max {
            st.rays[4] += 1;
            continue;
        }
        let rs = best_t as f32 * step;
        let rt = rs / rp;
        if !(ratio_lo..=ratio_hi).contains(&rt) {
            st.rays[5] += 1;
            continue;
        }
        let hit = (cx + rs * dx, cy + rs * dy);
        match nearest_edge_index(pick, hit) {
            Some((j, d)) if d <= edge_tol => {
                side_pts[j].push(hit);
                side_ratio[j].push(rt);
            }
            _ => st.rays[6] += 1,
        }
    }

    let mut lines = [(0.0f32, 0.0f32, 0.0f32, 0.0f32); 4];
    st.sides = [
        side_pts[0].len(),
        side_pts[1].len(),
        side_pts[2].len(),
        side_pts[3].len(),
    ];
    for j in 0..4 {
        if side_pts[j].len() < pts_min {
            st.gate = "side_pts";
            return (None, st);
        }
        let m = median_in_place(&mut side_ratio[j]);
        if !(EDGE_REFINE_SIDE_RATIO_LO..=EDGE_REFINE_SIDE_RATIO_HI).contains(&m) {
            st.gate = "side_ratio";
            return (None, st);
        }
        match fit_principal_line(&side_pts[j]) {
            Some(l) => lines[j] = l,
            None => {
                st.gate = "fit";
                return (None, st);
            }
        }
    }

    let mut quad = [(0.0f32, 0.0f32); 4];
    for j in 0..4 {
        let (x, y) = match line_cross(lines[(j + 3) & 3], lines[j]) {
            Some(p) => p,
            None => {
                st.gate = "cross";
                return (None, st);
            }
        };
        if !x.is_finite() || !y.is_finite() {
            st.gate = "cross_finite";
            return (None, st);
        }
        quad[j] = (x, y);
    }
    if !hull_is_quad(&quad) {
        st.gate = "hull";
        return (None, st);
    }
    if validate_reason(&quad, w as f32, h as f32).is_some() {
        st.gate = "validate";
        return (None, st);
    }
    let ratio = polygon_area(&quad) / pick_area;
    if !(EDGE_REFINE_AREA_LO..=EDGE_REFINE_AREA_HI).contains(&ratio) {
        st.gate = "area";
        return (None, st);
    }
    let diag = dist(quad[0], quad[2]).max(dist(quad[1], quad[3]));
    if min_pair_dist(&quad) < EDGE_REFINE_DMIN_FRAC * diag {
        st.gate = "dmin";
        return (None, st);
    }
    let quad = order_corners(&quad);
    let mut worst = 0.0f32;
    for i in 0..4 {
        let d = dist(quad[i], pick[i]);
        if d > worst {
            worst = d;
        }
    }
    if worst > EDGE_REFINE_MATCH_FRAC * diag_pick {
        st.gate = "match";
        return (None, st);
    }
    st.gate = "ok";
    (Some(quad), st)
}



fn detect_by_edges(
    mag_soft: &[u8],
    mag_sharp: &[u8],
    w: usize,
    h: usize,
    sc: &mut Scratch,
    out: &mut Vec<Hypothesis>,
    vctx: &VerifyCtx,
) {
    let n = w * h;
    let hi = hist_pct(&hist256(mag_soft), CANNY_HI_FRAC).max(CANNY_HI_FLOOR);
    let lo = ((hi as f32) * CANNY_LO_RATIO) as u8;
    let dbg = crop_debug();
    canny_hysteresis(mag_soft, w, h, lo, hi, &mut sc.edge, &mut sc.stack);
    let mask_px = sc.edge.iter().filter(|&&v| v != 0).count();
    dilate_rect(
        &sc.edge,
        w,
        h,
        EDGE_DILATE_RX,
        EDGE_DILATE_RY,
        &mut sc.tmp,
        &mut sc.closed,
    );
    let comps = label_components(
        &sc.closed,
        w,
        h,
        &mut sc.parent,
        &mut sc.rank,
        &mut sc.area,
        &mut sc.seed,
    );
    if dbg {
        eprintln!(
            "  [crop] edge hi={} lo={} mask_px={} comps={}",
            hi,
            lo,
            mask_px,
            comps.len()
        );
    }
    sc.visited.clear();
    sc.visited.resize(n, 0);
    for &(size, root) in comps.iter().take(EDGE_TOP_COMPONENTS) {
        let seed = sc.seed[root as usize];
        if seed == u32::MAX {
            continue;
        }
        let s = seed as usize;
        let before = out.len();
        trace_contour(
            &sc.closed,
            w,
            h,
            ((s % w) as i32, (s / w) as i32),
            &mut sc.visited,
            &mut sc.contour,
        );
        if sc.contour.len() >= 8 {
            push_poly_hypotheses("edge", w, h, mag_sharp, sc, out, vctx, false);
        }
        if dbg {
            eprintln!(
                "  [crop] edge comp size={} contour={} pushed={}",
                size,
                sc.contour.len(),
                out.len() - before
            );
        }
    }
}

/// Threshold sweep: only the largest component of each threshold is traced, so an inner object
/// (a table inside a sheet) has to be found by `detect_by_edges` or by another threshold.
fn detect_by_threshold(
    soft: &[u8],
    mag_sharp: &[u8],
    w: usize,
    h: usize,
    sc: &mut Scratch,
    out: &mut Vec<Hypothesis>,
    vctx: &VerifyCtx,
) {
    let n = w * h;
    let base_t = otsu(&hist256(soft)) as i32;
    let thresholds = [
        base_t,
        base_t - 30,
        base_t + 30,
        base_t - 60,
        base_t + 60,
        128,
        96,
        160,
        64,
        192,
    ];
    let min_px = (n / COMP_AREA_DIVISOR).max(MIN_COMPONENT);
    let dbg = crop_debug();

    for &t_raw in &thresholds {
        let t = t_raw.clamp(0, 255) as u8;
        for (i, &v) in soft.iter().enumerate() {
            sc.mask[i] = u8::from(v > t);
        }
        morph_close_into(&sc.mask, w, h, &mut sc.tmp, &mut sc.closed);
        let comps = label_components(
            &sc.closed,
            w,
            h,
            &mut sc.parent,
            &mut sc.rank,
            &mut sc.area,
            &mut sc.seed,
        );
        let before = out.len();
        let top = comps.first().map(|c| c.0).unwrap_or(0);
        let mut contour_len = 0usize;
        if let Some(&(count, root)) = comps.first() {
            if (count as usize) >= min_px {
                let seed = sc.seed[root as usize];
                if seed != u32::MAX {
                    let s = seed as usize;
                    sc.visited.clear();
                    sc.visited.resize(n, 0);
                    trace_contour(
                        &sc.closed,
                        w,
                        h,
                        ((s % w) as i32, (s / w) as i32),
                        &mut sc.visited,
                        &mut sc.contour,
                    );
                    contour_len = sc.contour.len();
                    if contour_len >= 8 {
                        push_poly_hypotheses("sweep", w, h, mag_sharp, sc, out, vctx, false);
                    }
                }
            }
        }
        if dbg {
            eprintln!(
                "  [crop] sweep t={:<3} top={:<7} min={:<6} contour={:<6} pushed={}",
                t,
                top,
                min_px,
                contour_len,
                out.len() - before
            );
        }
    }
    if crop_debug() {
        detect_dark_diagnostics(soft, mag_sharp, w, h, sc, out, vctx);
    }
}

/// Debug-only probe (enabled by `SEAMAESTRO_CROP_DEBUG`): sweeps inverse thresholds and traces the
/// largest dark component to show what the wet sweep ignores. It never contributes to `out`.
fn detect_dark_diagnostics(
    soft: &[u8],
    mag_sharp: &[u8],
    w: usize,
    h: usize,
    sc: &mut Scratch,
    out: &mut Vec<Hypothesis>,
    vctx: &VerifyCtx,
) {
    let n = w * h;
    let base_t = otsu(&hist256(soft)) as i32;
    let mut thresholds: Vec<i32> = (96..=200).step_by(4).collect();
    thresholds.extend_from_slice(&[
        base_t,
        base_t - 30,
        base_t + 30,
        base_t - 60,
        base_t + 60,
        192,
    ]);
    let min_px = (n / COMP_AREA_DIVISOR).max(MIN_COMPONENT);
    for &t_raw in &thresholds {
        let t = t_raw.clamp(0, 255) as u8;
        for (i, &v) in soft.iter().enumerate() {
            sc.mask[i] = u8::from(v < t);
        }
        morph_close_into(&sc.mask, w, h, &mut sc.tmp, &mut sc.closed);
        let comps = label_components(
            &sc.closed,
            w,
            h,
            &mut sc.parent,
            &mut sc.rank,
            &mut sc.area,
            &mut sc.seed,
        );
        let top = comps.first().map(|c| c.0).unwrap_or(0);
        let mut contour_len = 0usize;
        if let Some(&(count, root)) = comps.first() {
            if (count as usize) >= min_px {
                let seed = sc.seed[root as usize];
                if seed != u32::MAX {
                    let s = seed as usize;
                    sc.visited.clear();
                    sc.visited.resize(n, 0);
                    trace_contour(
                        &sc.closed,
                        w,
                        h,
                        ((s % w) as i32, (s / w) as i32),
                        &mut sc.visited,
                        &mut sc.contour,
                    );
                    contour_len = sc.contour.len();
                    if contour_len >= 8 {
                        push_poly_hypotheses("dark", w, h, mag_sharp, sc, out, vctx, true);
                    }
                }
            }
        }
        eprintln!(
            "  [crop] dark t={:<3} top={:<7} min={:<6} contour={:<6}",
            t, top, min_px, contour_len
        );
    }
}

/// Formats a point list for the `SEAMAESTRO_CROP_DEBUG` trace.
fn fmt_pts(pts: &[(f32, f32)]) -> String {
    pts.iter()
        .map(|p| format!("{:.2},{:.2};", p.0, p.1))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn push_poly_hypotheses(
    source: &'static str,
    w: usize,
    h: usize,
    mag: &[u8],
    sc: &mut Scratch,
    out: &mut Vec<Hypothesis>,
    vctx: &VerifyCtx,
    dry: bool,
) {
    let per = contour_perimeter(&sc.contour);
    if per < 8.0 {
        return;
    }
    let dbg = crop_debug();
    let mut eps4 = 0usize;

    for &eps_r in APPROX_EPS.iter() {
        let eps = per * eps_r;
        approx_polygon(&sc.contour, eps, &mut sc.keep, &mut sc.pstack, &mut sc.poly);
        let raw_n = sc.poly.len();
        sc.poly2.clear();
        sc.poly2.extend_from_slice(&sc.poly);
        dedup_closed(&mut sc.poly2, eps.max(1.0));
        let dedup_n = sc.poly2.len();
        if sc.poly2.len() > 4 && sc.poly2.len() <= 7 {
            sc.poly2 = simplify_to_4(&sc.poly2);
        }
        if dbg {
            let dmin = if sc.poly2.len() == 4 {
                min_pair_dist(&[sc.poly2[0], sc.poly2[1], sc.poly2[2], sc.poly2[3]])
            } else {
                0.0
            };
            let pts = fmt_pts(&sc.poly2);
            eprintln!(
                "  [crop] poly {} {} stage=eps eps_r={} per={:.1} raw={} dedup={} n={} dmin={:.4} pts=[{}]",
                source,
                if dry { "dry" } else { "wet" },
                eps_r,
                per,
                raw_n,
                dedup_n,
                sc.poly2.len(),
                dmin,
                pts
            );
        }
        if sc.poly2.len() == 4 {
            eps4 += 1;
            let q = order_corners(&[sc.poly2[0], sc.poly2[1], sc.poly2[2], sc.poly2[3]]);
            push_quad(q, source, w, h, mag, out, vctx, dry);
        }
    }

    sc.contour_i.clear();
    sc.contour_i.extend_from_slice(&sc.contour);
    let hull = convex_hull(&mut sc.contour_i);
    if dbg {
        eprintln!(
            "  [crop] poly {} {} stage=hull eps4={} hull_n={}",
            source,
            if dry { "dry" } else { "wet" },
            eps4,
            hull.len()
        );
    }
    if hull.len() < 4 {
        return;
    }
    let hull_f: Vec<(f32, f32)> = hull.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
    let corners = simplify_to_4(&hull_f);
    if dbg {
        let pts = fmt_pts(&corners);
        let dmin = if corners.len() == 4 {
            min_pair_dist(&[corners[0], corners[1], corners[2], corners[3]])
        } else {
            0.0
        };
        eprintln!(
            "  [crop] poly {} {} stage=hull4 n={} dmin={:.4} pts=[{}]",
            source,
            if dry { "dry" } else { "wet" },
            corners.len(),
            dmin,
            pts
        );
    }
    if corners.len() == 4 {
        let q = order_corners(&[corners[0], corners[1], corners[2], corners[3]]);
        push_quad(q, source, w, h, mag, out, vctx, dry);
    }
    if let Some(q) = min_area_rect(&hull_f) {
        if dbg {
            let pts = fmt_pts(&q);
            eprintln!(
                "  [crop] poly {} {} stage=rect dmin={:.4} pts=[{}]",
                source,
                if dry { "dry" } else { "wet" },
                min_pair_dist(&q),
                pts
            );
        }
        push_quad(q, source, w, h, mag, out, vctx, dry);
    }
}

#[allow(clippy::too_many_arguments)]
fn push_quad(
    quad: [(f32, f32); 4],
    source: &'static str,
    w: usize,
    h: usize,
    mag: &[u8],
    out: &mut Vec<Hypothesis>,
    vctx: &VerifyCtx,
    dry: bool,
) {
    if !dry && out.len() >= MAX_HYPOTHESES {
        return;
    }
    if !validate(&quad, w as f32, h as f32) {
        if crop_debug() {
            if let Some(reason) = validate_reason(&quad, w as f32, h as f32) {
                let pts = fmt_pts(&quad);
                let dmin = min_pair_dist(&quad);
                let a = polygon_area(&quad) / (w * h) as f32;
                if dry {
                    eprintln!(
                        "  [crop]   reject dry {:<7} area={:.3} dmin={:.4} src={} pts=[{}]",
                        reason, a, dmin, source, pts
                    );
                } else {
                    eprintln!(
                        "  [crop]   reject {:<7} area={:.3} dmin={:.4} src={} pts=[{}]",
                        reason, a, dmin, source, pts
                    );
                }
            }
        }
        return;
    }
    let area_ratio = polygon_area(&quad) / (w * h) as f32;
    let (ok_edges, _) = edge_stats(&quad, mag, w, h, vctx.strong);
    let frame_touch = frame_hugging(&quad, w as f32, h as f32);
    let (step_ok, s_stats) = step_stats(&quad, vctx.luma, w, h, vctx.step_thr);
    let (ring_fg, ring_bg, contrast) = ring_exterior_contrast(&quad, vctx.luma, w, h, vctx.otsu);
    let mut score_region = region_score(area_ratio, &s_stats, contrast, vctx.contrast_w);
    let mut score = if vctx.enabled {
        score_region
    } else {
        (0.05 + 0.30 * (ok_edges as f32 / 4.0)) * (1.0 - (area_ratio - 0.55).abs() * 0.6).max(0.15)
    };
    if frame_touch {
        score *= 0.25;
        score_region *= 0.25;
    }
    if dry {
        if crop_debug() {
            eprintln!(
                "  [crop]   {:<7} area={:.3} edges={} frame={} score={:.4} step={}/4 fg={:.2} bg={:.2} quad=[{:.1},{:.1};{:.1},{:.1};{:.1},{:.1};{:.1},{:.1}]",
                source,
                area_ratio,
                ok_edges,
                u8::from(frame_touch),
                score,
                step_ok,
                ring_fg,
                ring_bg,
                quad[0].0,
                quad[0].1,
                quad[1].0,
                quad[1].1,
                quad[2].0,
                quad[2].1,
                quad[3].0,
                quad[3].1
            );
        }
        return;
    }
    out.push(Hypothesis {
        quad,
        area_ratio,
        ok_edges,
        frame_touch,
        score,
        score_region,
        source,
        step_ok,
        ring_fg,
        ring_bg,
    });
}

/// Debug probe for the region content guard: fraction of edge samples that sit on ink (dark pixels
/// within +-1 px of the edge) and the fraction that still has ink 2..4 px outside the edge.
fn edge_ink_stats(q: &[(f32, f32); 4], luma: &[u8], w: usize, h: usize, thr: u8) -> (f32, f32) {
    let samples = 24usize;
    let (mut on, mut out, mut total) = (0usize, 0usize, 0usize);
    for e in 0..4 {
        let a = q[e];
        let b = q[(e + 1) & 3];
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 8.0 {
            continue;
        }
        let (nx, ny) = (dy / len, -dx / len);
        for s in 0..samples {
            let t = (s as f32 + 0.5) / samples as f32;
            let (px, py) = (a.0 + dx * t, a.1 + dy * t);
            total += 1;
            let mut on_ink = false;
            for k in [-1.0f32, 0.0, 1.0] {
                if let Some(v) = sample_luma(luma, w, h, px + nx * k, py + ny * k) {
                    on_ink |= v < thr;
                }
            }
            if on_ink {
                on += 1;
            }
            let mut out_ink = false;
            for k in [2.0f32, 3.0, 4.0] {
                if let Some(v) = sample_luma(luma, w, h, px + nx * k, py + ny * k) {
                    out_ink |= v < thr;
                }
            }
            if out_ink {
                out += 1;
            }
        }
    }
    if total == 0 {
        return (0.0, 0.0);
    }
    (on as f32 / total as f32, out as f32 / total as f32)
}

fn edge_paper_out_stats(
    q: &[(f32, f32); 4],
    luma: &[u8],
    w: usize,
    h: usize,
) -> (f32, [f32; 4], f32, f32) {
    const GRID: usize = 12;
    const SAMPLES: usize = 24;
    if w < 2 || h < 2 || luma.len() < w * h {
        return (0.0, [0.0; 4], 0.0, 0.0);
    }
    let mut bx0 = f32::MAX;
    let mut bx1 = f32::MIN;
    let mut by0 = f32::MAX;
    let mut by1 = f32::MIN;
    for p in q.iter() {
        bx0 = bx0.min(p.0);
        bx1 = bx1.max(p.0);
        by0 = by0.min(p.1);
        by1 = by1.max(p.1);
    }
    bx0 = bx0.max(0.0);
    by0 = by0.max(0.0);
    bx1 = bx1.min((w - 1) as f32);
    by1 = by1.min((h - 1) as f32);
    if bx1 <= bx0 || by1 <= by0 {
        return (0.0, [0.0; 4], 0.0, 0.0);
    }
    let sgn = quad_orientation(q);
    let mut inside: Vec<f32> = Vec::with_capacity(GRID * GRID);
    for iy in 0..GRID {
        let yy = by0 + (by1 - by0) * (iy as f32 + 0.5) / GRID as f32;
        for ix in 0..GRID {
            let xx = bx0 + (bx1 - bx0) * (ix as f32 + 0.5) / GRID as f32;
            if !quad_contains(q, sgn, xx, yy) {
                continue;
            }
            if let Some(v) = sample_luma(luma, w, h, xx, yy) {
                inside.push(v as f32);
            }
        }
    }
    if inside.len() < 16 {
        return (0.0, [0.0; 4], 0.0, 0.0);
    }
    let internal = median_in_place(&mut inside);
    let mut dev: Vec<f32> = inside.iter().map(|v| (v - internal).abs()).collect();
    let mad = median_in_place(&mut dev);
    let tail = (2.0 * mad).max(4.0);
    let mut hit = [0usize; 4];
    let mut tot = [0usize; 4];
    for e in 0..4 {
        let a = q[e];
        let b = q[(e + 1) & 3];
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 8.0 {
            continue;
        }
        let (nx, ny) = (dy / len, -dx / len);
        for s in 0..SAMPLES {
            let t = (s as f32 + 0.5) / SAMPLES as f32;
            let (px, py) = (a.0 + dx * t, a.1 + dy * t);
            let mut sum = 0.0f32;
            let mut n = 0usize;
            let mut d = 2.0f32;
            while d <= 6.0 {
                if let Some(v) = sample_luma(luma, w, h, px + nx * d, py + ny * d) {
                    sum += v as f32;
                    n += 1;
                }
                d += 2.0;
            }
            if n == 0 {
                continue;
            }
            tot[e] += 1;
            if (sum / n as f32 - internal).abs() <= tail {
                hit[e] += 1;
            }
        }
    }
    let mut frac = [0.0f32; 4];
    let mut all_hit = 0usize;
    let mut all_tot = 0usize;
    for e in 0..4 {
        if tot[e] > 0 {
            frac[e] = hit[e] as f32 / tot[e] as f32;
            all_hit += hit[e];
            all_tot += tot[e];
        }
    }
    let all = if all_tot > 0 {
        all_hit as f32 / all_tot as f32
    } else {
        0.0
    };
    (all, frac, internal, tail)
}

/// Debug probe for the region content guard: ink = a pixel darker than `thr` that also has a much
/// brighter pixel within +-`INK_RING` px, so large dark areas (desk, shadows) are not page content.
fn ink_mask(luma: &[u8], w: usize, h: usize, thr: u8) -> Vec<u8> {
    const INK_RING: usize = 5;
    const INK_MARGIN: u8 = 24;
    if w < 2 || h < 2 || luma.len() < w * h {
        return Vec::new();
    }
    let bright = thr.saturating_add(INK_MARGIN);
    let mut m = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            if luma[y * w + x] >= thr {
                continue;
            }
            let x0 = x.saturating_sub(INK_RING);
            let x1 = (x + INK_RING).min(w - 1);
            let y0 = y.saturating_sub(INK_RING);
            let y1 = (y + INK_RING).min(h - 1);
            let ring_bright = luma[y * w + x0] >= bright
                || luma[y * w + x1] >= bright
                || luma[y0 * w + x] >= bright
                || luma[y1 * w + x] >= bright;
            m[y * w + x] = u8::from(ring_bright);
        }
    }
    m
}

/// Debug probe for content/paper criteria: share of the frame mask inside `q` and mask density in `q`.
fn quad_mask_stats(q: &[(f32, f32); 4], mask: &[u8], w: usize, h: usize, total: usize) -> (f32, f32) {
    if w == 0 || h == 0 || mask.len() < w * h {
        return (0.0, 0.0);
    }
    let min_x = q.iter().map(|p| p.0).fold(f32::MAX, f32::min).clamp(0.0, (w - 1) as f32);
    let max_x = q.iter().map(|p| p.0).fold(f32::MIN, f32::max).clamp(0.0, (w - 1) as f32);
    let min_y = q.iter().map(|p| p.1).fold(f32::MAX, f32::min).clamp(0.0, (h - 1) as f32);
    let max_y = q.iter().map(|p| p.1).fold(f32::MIN, f32::max).clamp(0.0, (h - 1) as f32);
    let sgn = quad_orientation(q);
    let (mut hits, mut inside) = (0usize, 0usize);
    for y in min_y as usize..=max_y as usize {
        for x in min_x as usize..=max_x as usize {
            if quad_contains(q, sgn, x as f32 + 0.5, y as f32 + 0.5) {
                inside += 1;
                if mask[y * w + x] != 0 {
                    hits += 1;
                }
            }
        }
    }
    let share = if total == 0 {
        0.0
    } else {
        hits as f32 / total as f32
    };
    let dens = if inside == 0 {
        0.0
    } else {
        hits as f32 / inside as f32
    };
    (share, dens)
}

/// Debug probe for the region paper criterion: paper = brighter than `thr`, morphed closed so text
/// and table lines do not punch holes in the sheet.
fn paper_mask(soft: &[u8], w: usize, h: usize, thr: u8) -> Vec<u8> {
    let n = w * h;
    if w < 2 || h < 2 || soft.len() < n {
        return Vec::new();
    }
    let mut m = vec![0u8; n];
    for (i, &v) in soft.iter().enumerate() {
        m[i] = u8::from(v > thr);
    }
    let mut tmp = vec![0u8; n];
    let mut closed = vec![0u8; n];
    morph_close_into(&m, w, h, &mut tmp, &mut closed);
    closed
}

/// Debug probe: fraction of quad edge samples whose 2..6 px outside band is still paper.
fn edge_mask_out(q: &[(f32, f32); 4], mask: &[u8], w: usize, h: usize) -> f32 {
    let samples = 24usize;
    let (mut out, mut total) = (0usize, 0usize);
    for e in 0..4 {
        let a = q[e];
        let b = q[(e + 1) & 3];
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 8.0 {
            continue;
        }
        let (nx, ny) = (dy / len, -dx / len);
        for s in 0..samples {
            let t = (s as f32 + 0.5) / samples as f32;
            let (px, py) = (a.0 + dx * t, a.1 + dy * t);
            total += 1;
            let (mut hits, mut seen) = (0usize, 0usize);
            for k in [2.0f32, 3.0, 4.0, 5.0, 6.0] {
                if let Some(v) = sample_luma(mask, w, h, px + nx * k, py + ny * k) {
                    seen += 1;
                    if v != 0 {
                        hits += 1;
                    }
                }
            }
            if seen > 0 && hits * 2 >= seen {
                out += 1;
            }
        }
    }
    if total == 0 {
        return 0.0;
    }
    out as f32 / total as f32
}

/// Debug probe on the FULL-resolution frame: how much thin dark ink of the base quad falls in the
/// ring between `base` (legacy winner) and `pick` (region winner), plus the median brightness step
/// across the picked border (a paper edge steps hard, an inner cut has paper on both sides).
#[allow(clippy::neg_cmp_op_on_partial_ord)]
fn ring_ink_probe(
    full: &[u8],
    fw: usize,
    fh: usize,
    pick: &[(f32, f32); 4],
    base: &[(f32, f32); 4],
    thr: u8,
) -> (usize, usize, f32) {
    if fw < 8 || fh < 8 || full.len() < fw * fh {
        return (0, 0, 0.0);
    }
    let bright = thr.saturating_add(40);
    let (pickf, basef) = (*pick, *base);
    let grid = (fw.max(fh) / 500).max(2);
    let ring = (fw.max(fh) / 200).max(4);
    let bmin_x = basef.iter().map(|p| p.0).fold(f32::MAX, f32::min).clamp(0.0, (fw - 1) as f32) as usize;
    let bmax_x = basef.iter().map(|p| p.0).fold(f32::MIN, f32::max).clamp(0.0, (fw - 1) as f32) as usize;
    let bmin_y = basef.iter().map(|p| p.1).fold(f32::MAX, f32::min).clamp(0.0, (fh - 1) as f32) as usize;
    let bmax_y = basef.iter().map(|p| p.1).fold(f32::MIN, f32::max).clamp(0.0, (fh - 1) as f32) as usize;
    let bsgn = quad_orientation(&basef);
    let psgn = quad_orientation(&pickf);
    let (mut ink_base, mut ink_ring) = (0usize, 0usize);
    let mut y = bmin_y;
    while y <= bmax_y {
        let mut x = bmin_x;
        while x <= bmax_x {
            if full[y * fw + x] < thr && quad_contains(&basef, bsgn, x as f32 + 0.5, y as f32 + 0.5) {
                let xl = x.saturating_sub(ring);
                let xr = (x + ring).min(fw - 1);
                let yu = y.saturating_sub(ring);
                let yd = (y + ring).min(fh - 1);
                let thin = full[y * fw + xl] >= bright
                    || full[y * fw + xr] >= bright
                    || full[yu * fw + x] >= bright
                    || full[yd * fw + x] >= bright;
                if thin {
                    ink_base += 1;
                    if !quad_contains(&pickf, psgn, x as f32 + 0.5, y as f32 + 0.5) {
                        ink_ring += 1;
                    }
                }
            }
            x += grid;
        }
        y += grid;
    }
    let mut steps: Vec<f32> = Vec::with_capacity(96);
    for e in 0..4 {
        let a = pickf[e];
        let b = pickf[(e + 1) & 3];
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 16.0 {
            continue;
        }
        let (nx, ny) = (dy / len, -dx / len);
        for s in 0..24 {
            let t = (s as f32 + 0.5) / 24.0;
            let (px, py) = (a.0 + dx * t, a.1 + dy * t);
            let mut ins: Vec<f32> = Vec::with_capacity(9);
            let mut outs: Vec<f32> = Vec::with_capacity(9);
            for k in 4..=12 {
                let kf = k as f32;
                if let Some(v) = sample_luma(full, fw, fh, px - nx * kf, py - ny * kf) {
                    ins.push(v as f32);
                }
                if let Some(v) = sample_luma(full, fw, fh, px + nx * kf, py + ny * kf) {
                    outs.push(v as f32);
                }
            }
            if ins.len() >= 4 && outs.len() >= 4 {
                let mi = median_in_place(&mut ins);
                let mo = median_in_place(&mut outs);
                steps.push((mi - mo).abs());
            }
        }
    }
    let step_med = if steps.is_empty() {
        0.0
    } else {
        median_in_place(&mut steps)
    };
    (ink_base, ink_ring, step_med)
}

fn frame_hugging(q: &[(f32, f32); 4], w: f32, h: f32) -> bool {
    let mut hits = 0;
    for i in 0..4 {
        let a = q[i];
        let b = q[(i + 1) & 3];
        let left = a.0 <= FRAME_EPS && b.0 <= FRAME_EPS;
        let right = a.0 >= w - FRAME_EPS && b.0 >= w - FRAME_EPS;
        let top = a.1 <= FRAME_EPS && b.1 <= FRAME_EPS;
        let bottom = a.1 >= h - FRAME_EPS && b.1 >= h - FRAME_EPS;
        if left || right || top || bottom {
            hits += 1;
        }
    }
    hits >= 3
}

fn edge_stats(
    q: &[(f32, f32); 4],
    mag: &[u8],
    w: usize,
    h: usize,
    strong: u8,
) -> (u32, [(usize, usize); 4]) {
    let mut ok = 0u32;
    let mut stats = [(0usize, 0usize); 4];
    for e in 0..4 {
        let a = q[e];
        let b = q[(e + 1) & 3];
        let dx = b.0 - a.0;
        let dy = b.1 - a.1;
        let len = (dx * dx + dy * dy).sqrt().max(1e-3);
        let nx = -dy / len;
        let ny = dx / len;
        let sx = dx / EDGE_SUP_SAMPLES as f32;
        let sy = dy / EDGE_SUP_SAMPLES as f32;
        let mut cnt = 0usize;
        let mut run = 0usize;
        let mut best_run = 0usize;
        for s in 0..EDGE_SUP_SAMPLES {
            let px = a.0 + sx * (s as f32 + 0.5);
            let py = a.1 + sy * (s as f32 + 0.5);
            let mut v = 0u8;
            for &o in EDGE_SUP_OFFSETS.iter() {
                let x = px + nx * o;
                let y = py + ny * o;
                if x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32 {
                    continue;
                }
                let m = mag[y as usize * w + x as usize];
                if m > v {
                    v = m;
                }
            }
            if v >= strong {
                cnt += 1;
                run += 1;
                if run > best_run {
                    best_run = run;
                }
            } else {
                run = 0;
            }
        }
        stats[e] = (cnt, best_run);
        if cnt >= EDGE_SUP_MIN_HITS && best_run >= EDGE_SUP_RUN_MIN {
            ok += 1;
        }
    }
    (ok, stats)
}

fn sample_luma(luma: &[u8], w: usize, h: usize, x: f32, y: f32) -> Option<u8> {
    if x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32 {
        return None;
    }
    Some(luma[y as usize * w + x as usize])
}

fn side_plateau_support(
    a: (f32, f32),
    b: (f32, f32),
    luma: &[u8],
    w: usize,
    h: usize,
    thr: u8,
) -> (usize, usize) {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
    let nx = -dy / len;
    let ny = dx / len;
    let sx = dx / EDGE_SUP_SAMPLES as f32;
    let sy = dy / EDGE_SUP_SAMPLES as f32;
    let mut cnt = 0usize;
    let mut run = 0usize;
    let mut best_run = 0usize;
    for s in 0..EDGE_SUP_SAMPLES {
        let px = a.0 + sx * (s as f32 + 0.5);
        let py = a.1 + sy * (s as f32 + 0.5);
        let mut best = 0u8;
        for t in -STEP_SHIFT..=STEP_SHIFT {
            let tf = t as f32;
            for k in STEP_K.iter() {
                let kf = *k as f32;
                let m = sample_luma(luma, w, h, px + nx * (tf - kf), py + ny * (tf - kf));
                let p = sample_luma(luma, w, h, px + nx * (tf + kf), py + ny * (tf + kf));
                if let (Some(m), Some(p)) = (m, p) {
                    let d = m.abs_diff(p);
                    if d > best {
                        best = d;
                    }
                }
            }
        }
        if best >= thr {
            cnt += 1;
            run += 1;
            if run > best_run {
                best_run = run;
            }
        } else {
            run = 0;
        }
    }
    (cnt, best_run)
}

fn step_stats(
    q: &[(f32, f32); 4],
    luma: &[u8],
    w: usize,
    h: usize,
    thr: u8,
) -> (u32, [(usize, usize); 4]) {
    let mut ok = 0u32;
    let mut stats = [(0usize, 0usize); 4];
    for e in 0..4 {
        let (cnt, best_run) = side_plateau_support(q[e], q[(e + 1) & 3], luma, w, h, thr);
        stats[e] = (cnt, best_run);
        if cnt >= EDGE_SUP_MIN_HITS && best_run >= EDGE_SUP_RUN_MIN {
            ok += 1;
        }
    }
    (ok, stats)
}

fn ring_exterior_contrast(
    q: &[(f32, f32); 4],
    luma: &[u8],
    w: usize,
    h: usize,
    otsu_t: u8,
) -> (f32, f32, f32) {
    let cx = (q[0].0 + q[1].0 + q[2].0 + q[3].0) * 0.25;
    let cy = (q[0].1 + q[1].1 + q[2].1 + q[3].1) * 0.25;
    let off = RING_OFF as f32;
    let mut in_hit = 0usize;
    let mut in_cnt = 0usize;
    let mut out_hit = 0usize;
    let mut out_cnt = 0usize;
    for e in 0..4 {
        let a = q[e];
        let b = q[(e + 1) & 3];
        let dx = b.0 - a.0;
        let dy = b.1 - a.1;
        let len = (dx * dx + dy * dy).sqrt().max(1e-3);
        let mut nx = -dy / len;
        let mut ny = dx / len;
        let mx = (a.0 + b.0) * 0.5;
        let my = (a.1 + b.1) * 0.5;
        if nx * (mx - cx) + ny * (my - cy) < 0.0 {
            nx = -nx;
            ny = -ny;
        }
        let sx = dx / RING_SAMPLES_PER_SIDE as f32;
        let sy = dy / RING_SAMPLES_PER_SIDE as f32;
        for s in 0..RING_SAMPLES_PER_SIDE {
            let px = a.0 + sx * (s as f32 + 0.5);
            let py = a.1 + sy * (s as f32 + 0.5);
            if let Some(v) = sample_luma(luma, w, h, px - nx * off, py - ny * off) {
                in_cnt += 1;
                if v > otsu_t {
                    in_hit += 1;
                }
            }
            if let Some(v) = sample_luma(luma, w, h, px + nx * off, py + ny * off) {
                out_cnt += 1;
                if v > otsu_t {
                    out_hit += 1;
                }
            }
        }
    }
    if in_cnt < 8 || out_cnt < 8 {
        return (0.0, 0.0, 0.0);
    }
    let fg = in_hit as f32 / in_cnt as f32;
    let bg = out_hit as f32 / out_cnt as f32;
    (fg, bg, fg - bg)
}

fn strong_threshold(mag: &[u8]) -> u8 {
    let hi = hist_pct(&hist256(mag), CANNY_HI_FRAC).max(CANNY_HI_FLOOR);
    (((hi as f32) * EDGE_SUP_STRONG_FRAC) as u8).max(6)
}

fn box_blur_gray(src: &[u8], w: usize, h: usize, r: usize) -> Vec<u8> {
    let mut tmp = vec![0u8; w * h];
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let x0 = x.saturating_sub(r);
            let x1 = (x + r).min(w - 1);
            let mut acc = 0u32;
            for xx in x0..=x1 {
                acc += src[y * w + xx] as u32;
            }
            tmp[y * w + x] = (acc / (x1 - x0 + 1) as u32) as u8;
        }
    }
    for y in 0..h {
        let y0 = y.saturating_sub(r);
        let y1 = (y + r).min(h - 1);
        for x in 0..w {
            let mut acc = 0u32;
            for yy in y0..=y1 {
                acc += tmp[yy * w + x] as u32;
            }
            out[y * w + x] = (acc / (y1 - y0 + 1) as u32) as u8;
        }
    }
    out
}

fn label_components(
    mask: &[u8],
    w: usize,
    h: usize,
    parent: &mut Vec<u32>,
    rank: &mut Vec<u8>,
    area: &mut Vec<u32>,
    seed: &mut Vec<u32>,
) -> Vec<(u32, u32)> {
    let n = w * h;
    parent.clear();
    parent.extend(0..n as u32);
    rank.clear();
    rank.resize(n, 0);
    area.clear();
    area.resize(n, 0);
    seed.clear();
    seed.resize(n, u32::MAX);

    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if mask[i] == 0 {
                continue;
            }
            if x + 1 < w && mask[i + 1] != 0 {
                union(parent, rank, i, i + 1);
            }
            if y + 1 < h {
                if mask[i + w] != 0 {
                    union(parent, rank, i, i + w);
                }
                if x > 0 && mask[i + w - 1] != 0 {
                    union(parent, rank, i, i + w - 1);
                }
                if x + 1 < w && mask[i + w + 1] != 0 {
                    union(parent, rank, i, i + w + 1);
                }
            }
        }
    }

    for (i, &m) in mask.iter().enumerate() {
        if m == 0 {
            continue;
        }
        let r = find(parent, i) as usize;
        area[r] += 1;
        if (i as u32) < seed[r] {
            seed[r] = i as u32;
        }
    }

    let mut out: Vec<(u32, u32)> = Vec::new();
    for (i, &a) in area.iter().enumerate() {
        if a > 0 {
            out.push((a, i as u32));
        }
    }
    out.sort_unstable_by_key(|b| std::cmp::Reverse(b.0));
    out
}

/// Union-find with path halving; called per neighbouring pixel pair, hence inline.
#[inline]
fn find(parent: &mut [u32], mut x: usize) -> u32 {
    while parent[x] != x as u32 {
        parent[x] = parent[parent[x] as usize];
        x = parent[x] as usize;
    }
    x as u32
}

/// Union by rank; called per neighbouring pixel pair, hence inline.
#[inline]
fn union(parent: &mut [u32], rank: &mut [u8], a: usize, b: usize) {
    let ra = find(parent, a) as usize;
    let rb = find(parent, b) as usize;
    if ra == rb {
        return;
    }
    if rank[ra] < rank[rb] {
        parent[ra] = rb as u32;
    } else if rank[ra] > rank[rb] {
        parent[rb] = ra as u32;
    } else {
        parent[rb] = ra as u32;
        rank[ra] += 1;
    }
}

fn contour_perimeter(pts: &[(i32, i32)]) -> f32 {
    let n = pts.len();
    if n < 2 {
        return 0.0;
    }
    let mut sum = 0f32;
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        let dx = (b.0 - a.0) as f32;
        let dy = (b.1 - a.1) as f32;
        sum += (dx * dx + dy * dy).sqrt();
    }
    sum
}

fn dedup_closed(poly: &mut Vec<(f32, f32)>, eps: f32) {
    let mut guard = 0usize;
    let mut i = 0usize;
    while i < poly.len() && poly.len() > 3 && guard < 64 {
        let j = (i + 1) % poly.len();
        if dist(poly[i], poly[j]) < eps {
            poly.remove(j);
            guard += 1;
        } else {
            i += 1;
        }
    }
}

#[inline]
fn point_seg_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let l2 = dx * dx + dy * dy;
    if l2 < 1e-9 {
        return dist(p, a);
    }
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0);
    dist(p, (a.0 + t * dx, a.1 + t * dy))
}

fn approx_polygon(
    pts: &[(i32, i32)],
    eps: f32,
    keep: &mut Vec<bool>,
    stack: &mut Vec<(usize, usize)>,
    out: &mut Vec<(f32, f32)>,
) {
    out.clear();
    let n = pts.len();
    if n < 4 {
        for &(x, y) in pts.iter() {
            out.push((x as f32, y as f32));
        }
        return;
    }
    keep.clear();
    keep.resize(n, false);
    keep[0] = true;
    keep[n - 1] = true;
    stack.clear();
    stack.push((0, n - 1));
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let pa = (pts[a].0 as f32, pts[a].1 as f32);
        let pb = (pts[b].0 as f32, pts[b].1 as f32);
        let mut best = 0f32;
        let mut bi = a;
        for (i, &pt) in pts.iter().enumerate().take(b).skip(a + 1) {
            let d = point_seg_dist((pt.0 as f32, pt.1 as f32), pa, pb);
            if d > best {
                best = d;
                bi = i;
            }
        }
        if best > eps {
            keep[bi] = true;
            stack.push((a, bi));
            stack.push((bi, b));
        }
    }
    for i in 0..n {
        if keep[i] {
            out.push((pts[i].0 as f32, pts[i].1 as f32));
        }
    }
}

fn convex_hull(points: &mut [(i32, i32)]) -> Vec<(i32, i32)> {
    if points.len() < 3 {
        return points.to_owned();
    }
    points.sort_unstable();
    let mut lower: Vec<(i32, i32)> = Vec::new();
    for &p in points.iter() {
        while lower.len() >= 2 && cross_i(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<(i32, i32)> = Vec::new();
    for &p in points.iter().rev() {
        while upper.len() >= 2 && cross_i(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

fn cross_i(o: (i32, i32), a: (i32, i32), b: (i32, i32)) -> i64 {
    (a.0 as i64 - o.0 as i64) * (b.1 as i64 - o.1 as i64)
        - (a.1 as i64 - o.1 as i64) * (b.0 as i64 - o.0 as i64)
}

fn simplify_to_4(hull: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut poly = hull.to_vec();
    while poly.len() > 4 {
        let n = poly.len();
        let mut best = usize::MAX;
        let mut best_area = f32::MAX;
        for i in 0..n {
            let prev = poly[(i + n - 1) % n];
            let cur = poly[i];
            let next = poly[(i + 1) % n];
            let area = triangle_area(prev, cur, next);
            if area < best_area {
                best_area = area;
                best = i;
            }
        }
        if best == usize::MAX {
            break;
        }
        poly.remove(best);
    }
    poly
}

#[inline]
fn triangle_area(a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> f32 {
    let ab = (b.0 - a.0, b.1 - a.1);
    let ac = (c.0 - a.0, c.1 - a.1);
    (ab.0 * ac.1 - ab.1 * ac.0).abs() * 0.5
}

fn trace_contour(
    mask: &[u8],
    w: usize,
    h: usize,
    start: (i32, i32),
    visited: &mut [u8],
    out: &mut Vec<(i32, i32)>,
) {
    const DX: [i32; 8] = [1, 1, 0, -1, -1, -1, 0, 1];
    const DY: [i32; 8] = [0, 1, 1, 1, 0, -1, -1, -1];
    out.clear();
    if start.0 < 0 || start.1 < 0 || start.0 >= w as i32 || start.1 >= h as i32 {
        return;
    }
    if mask[start.1 as usize * w + start.0 as usize] == 0 {
        return;
    }
    let limit = w * h;
    let mut p = start;
    let mut d_in = 0i32;
    let mut first_from: (i32, i32) = (-1, -1);
    let mut first_to: (i32, i32) = (-1, -1);
    let mut steps = 0usize;
    loop {
        let idx = p.1 as usize * w + p.0 as usize;
        if visited[idx] == 0 {
            visited[idx] = 1;
            out.push(p);
        }
        let d_back = (d_in + 4) & 7;
        let mut found = -1i32;
        for k in 1..=8 {
            let d = (d_back + k) & 7;
            let nx = p.0 + DX[d as usize];
            let ny = p.1 + DY[d as usize];
            if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                continue;
            }
            if mask[ny as usize * w + nx as usize] != 0 {
                found = d;
                break;
            }
        }
        if found < 0 {
            break;
        }
        let np = (p.0 + DX[found as usize], p.1 + DY[found as usize]);
        if first_from.0 < 0 {
            first_from = p;
            first_to = np;
        } else if p == first_from && np == first_to {
            break;
        }
        d_in = found;
        p = np;
        steps += 1;
        if steps > limit {
            break;
        }
    }
}

fn order_corners(c: &[(f32, f32); 4]) -> [(f32, f32); 4] {
    let mut tl = 0;
    let mut tr = 0;
    let mut br = 0;
    let mut bl = 0;
    for i in 1..4 {
        if c[i].0 + c[i].1 < c[tl].0 + c[tl].1 {
            tl = i;
        }
        if c[i].0 + c[i].1 > c[br].0 + c[br].1 {
            br = i;
        }
        if c[i].0 - c[i].1 > c[tr].0 - c[tr].1 {
            tr = i;
        }
        if c[i].0 - c[i].1 < c[bl].0 - c[bl].1 {
            bl = i;
        }
    }
    let degenerate = tl == tr || tl == br || tl == bl || tr == br || tr == bl || br == bl;
    if !degenerate {
        return [c[tl], c[tr], c[br], c[bl]];
    }
    order_corners_by_angle(c)
}

/// Fallback для вырожденных квадов (ромбы ~45°), где min/max(x+y) и min/max(x−y)
/// дают дубли индексов. Сортировка по углу вокруг центроида, старт — от min(x+y),
/// чтобы сохранить канонический порядок TL→TR→BR→BL: в экранных координатах (y
/// вниз) `atan2` растёт по часовой стрелке, поэтому обход от TL идёт TR→BR→BL.
fn order_corners_by_angle(c: &[(f32, f32); 4]) -> [(f32, f32); 4] {
    let cx = (c[0].0 + c[1].0 + c[2].0 + c[3].0) / 4.0;
    let cy = (c[0].1 + c[1].1 + c[2].1 + c[3].1) / 4.0;
    let mut idx = [0usize, 1, 2, 3];
    idx.sort_by(|&a, &b| {
        let angle_a = (c[a].1 - cy).atan2(c[a].0 - cx);
        let angle_b = (c[b].1 - cy).atan2(c[b].0 - cx);
        angle_a.partial_cmp(&angle_b).unwrap_or(std::cmp::Ordering::Equal)
    });
    let start = (0..4)
        .min_by(|&a, &b| {
            let sum_a = c[idx[a]].0 + c[idx[a]].1;
            let sum_b = c[idx[b]].0 + c[idx[b]].1;
            sum_a.partial_cmp(&sum_b).unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(0);
    let mut out = [(0.0f32, 0.0f32); 4];
    for k in 0..4 {
        out[k] = c[idx[(start + k) % 4]];
    }
    out
}

fn validate(c: &[(f32, f32); 4], dw: f32, dh: f32) -> bool {
    validate_reason(c, dw, dh).is_none()
}

fn validate_reason(c: &[(f32, f32); 4], dw: f32, dh: f32) -> Option<&'static str> {
    for &(x, y) in c {
        if x < 0.0 || y < 0.0 || x > dw || y > dh {
            return Some("frame");
        }
    }
    let area = polygon_area(c);
    let ratio = area / (dw * dh);
    if !(AREA_MIN..=AREA_MAX).contains(&ratio) {
        return Some("area");
    }
    let top = dist(c[0], c[1]);
    let bottom = dist(c[2], c[3]);
    let left = dist(c[0], c[3]);
    let right = dist(c[1], c[2]);
    let width = (top + bottom) / 2.0;
    let height = (left + right) / 2.0;
    let aspect = width / height.max(1.0);
    if !(ASPECT_MIN..=ASPECT_MAX).contains(&aspect) {
        return Some("aspect");
    }
    let s1 = cross_f(c[0], c[1], c[2]);
    let s2 = cross_f(c[1], c[2], c[3]);
    let s3 = cross_f(c[2], c[3], c[0]);
    let s4 = cross_f(c[3], c[0], c[1]);
    let sign = s1.signum();
    if sign == 0.0 || s2.signum() != sign || s3.signum() != sign || s4.signum() != sign {
        return Some("convex");
    }
    None
}

fn polygon_area(c: &[(f32, f32); 4]) -> f32 {
    let mut s = 0.0;
    for i in 0..4 {
        let j = (i + 1) % 4;
        s += c[i].0 * c[j].1 - c[j].0 * c[i].1;
    }
    s.abs() * 0.5
}

fn min_pair_dist(c: &[(f32, f32); 4]) -> f32 {
    let mut m = f32::MAX;
    for i in 0..4 {
        for j in (i + 1)..4 {
            let d = dist(c[i], c[j]);
            if d < m {
                m = d;
            }
        }
    }
    m
}

#[inline]
fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    let dx = a.0 - b.0;
    let dy = a.1 - b.1;
    (dx * dx + dy * dy).sqrt()
}

fn dilate_rect(
    src: &[u8],
    w: usize,
    h: usize,
    rx: usize,
    ry: usize,
    tmp: &mut [u8],
    dst: &mut [u8],
) {
    for y in 0..h {
        for x in 0..w {
            let x0 = x.saturating_sub(rx);
            let x1 = (x + rx).min(w - 1);
            let mut m = 0u8;
            for xx in x0..=x1 {
                let v = src[y * w + xx];
                if v > m {
                    m = v;
                }
            }
            tmp[y * w + x] = m;
        }
    }
    for y in 0..h {
        let y0 = y.saturating_sub(ry);
        let y1 = (y + ry).min(h - 1);
        for x in 0..w {
            let mut m = 0u8;
            for yy in y0..=y1 {
                let v = tmp[yy * w + x];
                if v > m {
                    m = v;
                }
            }
            dst[y * w + x] = m;
        }
    }
}

fn canny_hysteresis(
    mag: &[u8],
    w: usize,
    h: usize,
    lo: u8,
    hi: u8,
    out: &mut [u8],
    stack: &mut Vec<(usize, usize)>,
) {
    let n = w * h;
    for i in 0..n {
        out[i] = if mag[i] >= hi {
            1
        } else if mag[i] >= lo {
            2
        } else {
            0
        };
    }
    stack.clear();
    for y in 0..h {
        for x in 0..w {
            if out[y * w + x] == 1 {
                stack.push((x, y));
            }
        }
    }
    while let Some((x, y)) = stack.pop() {
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                    continue;
                }
                let i = ny as usize * w + nx as usize;
                if out[i] == 2 {
                    out[i] = 1;
                    stack.push((nx as usize, ny as usize));
                }
            }
        }
    }
    for v in out.iter_mut() {
        *v = u8::from(*v == 1);
    }
}

/// Cross product of (a-o) x (b-o); sign tells the turn direction.
#[inline]
fn cross_f(o: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
}

fn hull_is_quad(c: &[(f32, f32); 4]) -> bool {
    for i in 0..4 {
        let p = c[i];
        let a = c[(i + 1) % 4];
        let b = c[(i + 2) % 4];
        let d = c[(i + 3) % 4];
        let s1 = cross_f(a, b, p);
        let s2 = cross_f(b, d, p);
        let s3 = cross_f(d, a, p);
        let nonneg = s1 >= 0.0 && s2 >= 0.0 && s3 >= 0.0;
        let nonpos = s1 <= 0.0 && s2 <= 0.0 && s3 <= 0.0;
        if nonneg || nonpos {
            return false;
        }
    }
    true
}

fn sobel_l1(src: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h];
    if w < 3 || h < 3 {
        return out;
    }
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            let a = src[i - w - 1] as i32;
            let b = src[i - w] as i32;
            let c = src[i - w + 1] as i32;
            let d = src[i - 1] as i32;
            let f = src[i + 1] as i32;
            let g = src[i + w - 1] as i32;
            let hh = src[i + w] as i32;
            let k = src[i + w + 1] as i32;
            let gx = -a + c - 2 * d + 2 * f - g + k;
            let gy = -a - 2 * b - c + g + 2 * hh + k;
            out[i] = (((gx.abs() + gy.abs()) >> 3).min(255)) as u8;
        }
    }
    out
}

fn hist256(src: &[u8]) -> [u32; 256] {
    let mut hist = [0u32; 256];
    for &v in src.iter() {
        hist[v as usize] += 1;
    }
    hist
}

fn hist_pct(hist: &[u32; 256], frac: f32) -> u8 {
    let total: u64 = hist.iter().map(|&v| v as u64).sum();
    if total == 0 {
        return 0;
    }
    let goal = (total as f64 * frac as f64) as u64;
    let mut acc = 0u64;
    for (i, &v) in hist.iter().enumerate() {
        acc += v as u64;
        if acc >= goal {
            return i as u8;
        }
    }
    255
}

fn otsu(hist: &[u32; 256]) -> u8 {
    let total: u32 = hist.iter().sum();
    if total == 0 {
        return 128;
    }
    let mut sum = 0u64;
    for (i, &h) in hist.iter().enumerate() {
        sum += (i as u64) * (h as u64);
    }
    let mut sum_b = 0u64;
    let mut w_b = 0u64;
    let mut best = 0f64;
    let mut best_t = 0u8;
    for (t, &h) in hist.iter().enumerate() {
        w_b += h as u64;
        if w_b == 0 {
            continue;
        }
        let w_f = total as u64 - w_b;
        if w_f == 0 {
            break;
        }
        sum_b += (t as u64) * (h as u64);
        let m_b = sum_b as f64 / w_b as f64;
        let m_f = (sum - sum_b) as f64 / w_f as f64;
        let var = (w_b as f64) * (w_f as f64) * (m_b - m_f) * (m_b - m_f);
        if var > best {
            best = var;
            best_t = t as u8;
        }
    }
    best_t
}

fn morph_close_into(src: &[u8], w: usize, h: usize, tmp: &mut [u8], dst: &mut [u8]) {
    for y in 0..h {
        for x in 0..w {
            let mut hit = false;
            'outer: for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let xx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                    let yy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                    if src[yy * w + xx] != 0 {
                        hit = true;
                        break 'outer;
                    }
                }
            }
            tmp[y * w + x] = u8::from(hit);
        }
    }
    for y in 0..h {
        for x in 0..w {
            let mut hole = false;
            'outer: for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let xx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                    let yy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                    if tmp[yy * w + xx] == 0 {
                        hole = true;
                        break 'outer;
                    }
                }
            }
            dst[y * w + x] = u8::from(!hole);
        }
    }
}

fn min_area_rect(hull: &[(f32, f32)]) -> Option<[(f32, f32); 4]> {
    let n = hull.len();
    if n < 3 {
        return None;
    }
    let mut best: Option<(f32, [(f32, f32); 4])> = None;
    for i in 0..n {
        let a = hull[i];
        let b = hull[(i + 1) % n];
        let dx = b.0 - a.0;
        let dy = b.1 - a.1;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-6 {
            continue;
        }
        let ux = dx / len;
        let uy = dy / len;
        let vx = -uy;
        let vy = ux;
        let mut min_u = f32::MAX;
        let mut max_u = f32::MIN;
        let mut min_v = f32::MAX;
        let mut max_v = f32::MIN;
        for &(px, py) in hull {
            let pu = px * ux + py * uy;
            let pv = px * vx + py * vy;
            min_u = min_u.min(pu);
            max_u = max_u.max(pu);
            min_v = min_v.min(pv);
            max_v = max_v.max(pv);
        }
        let area = (max_u - min_u) * (max_v - min_v);
        let corner = |u: f32, v: f32| (u * ux + v * vx, u * uy + v * vy);
        let rect = [
            corner(min_u, min_v),
            corner(max_u, min_v),
            corner(max_u, max_v),
            corner(min_u, max_v),
        ];
        if best.is_none_or(|(ba, _)| area < ba) {
            best = Some((area, rect));
        }
    }
    let rect = best.map(|(_, r)| r)?;
    Some(order_corners(&rect))
}

fn homography(from: &[(f32, f32); 4], to: &[(f32, f32); 4]) -> ([f32; 9], bool) {
    let mut a = [[0f32; 9]; 8];
    for i in 0..4 {
        let (x, y) = from[i];
        let (xp, yp) = to[i];
        a[2 * i] = [x, y, 1.0, 0.0, 0.0, 0.0, -xp * x, -xp * y, xp];
        a[2 * i + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -yp * x, -yp * y, yp];
    }
    let (h, degenerate) = solve_gauss(a);
    (
        [h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], 1.0],
        degenerate,
    )
}

fn solve_gauss(mut a: [[f32; 9]; 8]) -> ([f32; 8], bool) {
    let mut degenerate = false;
    for col in 0..8 {
        let mut piv = col;
        for r in (col + 1)..8 {
            if a[r][col].abs() > a[piv][col].abs() {
                piv = r;
            }
        }
        if a[piv][col].abs() < 1e-9 {
            degenerate = true;
            continue;
        }
        a.swap(col, piv);
        let d = a[col][col];
        for v in &mut a[col][col..] {
            *v /= d;
        }
        let pivot = a[col];
        for (r, row) in a.iter_mut().enumerate() {
            if r == col {
                continue;
            }
            let f = row[col];
            for (c, &p) in pivot.iter().enumerate().skip(col) {
                row[c] -= f * p;
            }
        }
    }
    let mut x = [0f32; 8];
    for i in 0..8 {
        x[i] = a[i][8];
    }
    (x, degenerate)
}

// Residual = max |h(from[i]) - to[i]| in SOURCE px over the 4 corners.
// It is a solver self-check, not a geometric one: 4-point DLT satisfies its own
// system exactly for ANY correspondence set, so this catches numerical failure
// (ill-conditioned f32 solve without Hartley normalization) and it CANNOT catch a
// corner-ORDER error - that is validate_reason's job (convex + sign consistent,
// a bowtie is rejected there). Rationale and measured distribution: G0_GATE.md
fn warp_residual(
    h: &[f32; 9],
    from: &[(f32, f32); 4],
    to: &[(f32, f32); 4],
) -> (f32, f32, f32) {
    let mut worst = 0.0f32;
    let mut sum = 0.0f32;
    let mut diag = 0.0f32;
    for i in 0..4 {
        let dx = to[i].0 - to[(i + 1) % 4].0;
        let dy = to[i].1 - to[(i + 1) % 4].1;
        diag = diag.max((dx * dx + dy * dy).sqrt());
    }
    for i in 0..4 {
        let (u, v) = from[i];
        let w = h[6] * u + h[7] * v + h[8];
        if !w.is_finite() || w.abs() < 1e-30 {
            return (f32::INFINITY, f32::INFINITY, f32::INFINITY);
        }
        let x = (h[0] * u + h[1] * v + h[2]) / w;
        let y = (h[3] * u + h[4] * v + h[5]) / w;
        if !x.is_finite() || !y.is_finite() {
            return (f32::INFINITY, f32::INFINITY, f32::INFINITY);
        }
        let d = dist((x, y), to[i]);
        worst = worst.max(d);
        sum += d;
    }
    let rel = if diag > 0.0 { worst / diag } else { f32::INFINITY };
    (worst, sum / 4.0, rel)
}

fn warp_degeneracy(h: &[f32; 9], dw: f32, dh: f32) -> (f32, f32) {
    let mut denom_min = f32::INFINITY;
    let mut jac_min = f32::INFINITY;
    for (u, v) in [(0.0f32, 0.0f32), (dw, 0.0), (dw, dh), (0.0, dh)] {
        let w = h[6] * u + h[7] * v + h[8];
        denom_min = denom_min.min(w.abs());
        let nx = h[0] * u + h[1] * v + h[2];
        let ny = h[3] * u + h[4] * v + h[5];
        let a = h[0] * w - nx * h[6];
        let b = h[1] * w - nx * h[7];
        let c = h[3] * w - ny * h[6];
        let d = h[4] * w - ny * h[7];
        let w2 = (w * w).max(1e-30);
        jac_min = jac_min.min((a * d - b * c).abs() / (w2 * w2).max(1e-30));
    }
    (denom_min, jac_min)
}

#[allow(clippy::neg_cmp_op_on_partial_ord)]
fn warp(
    img: &image::DynamicImage, corners: &[(f32, f32); 4], focal: Option<u32>,
    reserve: impl FnOnce(u64, u64) -> bool,
) -> Option<image::DynamicImage> {
    let top = dist(corners[0], corners[1]);
    let bottom = dist(corners[2], corners[3]);
    let left = dist(corners[0], corners[3]);
    let right = dist(corners[1], corners[2]);
    let dwf = ((top + bottom) / 2.0).round();
    let dhf = ((left + right) / 2.0).round();
    if !(dwf >= 2.0) || !(dhf >= 2.0) {
        if crop_debug() {
            eprintln!(
                "  [crop] warp fallback size dw={:.3e} dh={:.3e} -> original",
                dwf, dhf
            );
        }
        return None;
    }
    // Preserve the pixel budget. Unstable geometry leaves apparent side
    // lengths untouched. The file's raw focal length alone is not a scale.
    let mut dims = (dwf, dhf);
    if !img.color().has_alpha() && !tuning_enabled() {
        let (w, h) = (img.width() as f32, img.height() as f32);
        if let Some(r) = paper::ratio(corners, w, h, focal, dwf / dhf) {
            let area = (dwf * dhf).min(w * h);
            dims = ((area * r).sqrt().round(), (area / r).sqrt().round());
        }
    }
    let (dwf, dhf) = dims;
    let dw = (dwf as u32).clamp(2, 32768);
    let dh = (dhf as u32).clamp(2, 32768);

    let dst = [
        (0.0f32, 0.0f32),
        (dw as f32, 0.0),
        (dw as f32, dh as f32),
        (0.0, dh as f32),
    ];
    if !hull_is_quad(corners) {
        if crop_debug() {
            eprintln!("  [crop] warp_fallback reason=hull -> original");
        }
        return None;
    }
    let (h, gauss_degenerate) = homography(&dst, corners);
    let (res, res_mean, res_rel) = warp_residual(&h, &dst, corners);
    if crop_debug() {
        let (denom_min, jac_min) = warp_degeneracy(&h, dw as f32, dh as f32);
        eprintln!(
            "  [crop] warp dst={}x{} gauss_degen={} denom_min={:.3e} jac_min={:.3e} res={:.3e} res_rel={:.3e} res_mean={:.3e}",
            dw,
            dh,
            u8::from(gauss_degenerate),
            denom_min,
            jac_min,
            res,
            res_rel,
            res_mean
        );
    }
    if !res.is_finite() || res > WARP_RES_TOL_PX {
        if crop_debug() {
            eprintln!(
                "  [crop]   warp_fallback res={:.3e} tol={:.1e} -> original",
                res, WARP_RES_TOL_PX
            );
        }
        return None;
    }

    // Corner residuals alone can be tiny even when the sheet is almost
    // folded onto a diagonal. The area scale varies as 1 / denominator^3.
    // The denominator is affine and normalized to +1 at (0,0), so checking
    // the four corners bounds the whole page. Keep the frame on a pole or
    // more than 64:1 variation in sampled area. Even at this limit a
    // stroke at the far end can have just 1/8 the equivalent linear
    // resolution of one at the near end. Prefer the uncropped original.
    const MAX_DEPTH_RATIO: f32 = 4.;
    let depths = dst.map(|(x, y)| h[6] * x + h[7] * y + h[8]);
    let nearest = depths.into_iter().fold(f32::INFINITY, f32::min);
    let farthest = depths.into_iter().fold(f32::NEG_INFINITY, f32::max);
    if gauss_degenerate || !depths.into_iter().all(f32::is_finite)
        || nearest <= 0. || farthest > MAX_DEPTH_RATIO * nearest
    {
        if crop_debug() {
            eprintln!("  [crop] warp_fallback reason=perspective -> original");
        }
        return None;
    }

    let channels = if img.color().has_alpha() { 4 } else { 3 };
    let conversion = match img {
        image::DynamicImage::ImageRgb8(_) | image::DynamicImage::ImageRgba8(_) => 0,
        _ => u64::from(img.width()) * u64::from(img.height()) * channels,
    };
    let need = u64::from(dw) * u64::from(dh) * channels + conversion;
    if !reserve(img.as_bytes().len() as u64, need) {
        if crop_debug() {
            eprintln!("  [crop] warp fallback reason=budget need={} MiB -> original", need / (1024 * 1024));
        }
        return None;
    }
    if channels == 4 {
        let owned;
        let rgba = match img {
            image::DynamicImage::ImageRgba8(buf) => buf,
            other => {
                owned = other.to_rgba8();
                &owned
            }
        };
        let out = sample_warp::<4>(rgba.as_raw(), rgba.dimensions(), dw, dh, &h);
        return Some(image::DynamicImage::ImageRgba8(
            image::RgbaImage::from_raw(dw, dh, out)?,
        ));
    }
    let src_owned;
    let src_rgb: &image::RgbImage = match img {
        image::DynamicImage::ImageRgb8(inner) => inner,
        other => {
            src_owned = other.to_rgb8();
            &src_owned
        }
    };
    let out = sample_warp::<3>(src_rgb.as_raw(), src_rgb.dimensions(), dw, dh, &h);
    Some(image::DynamicImage::ImageRgb8(
        image::RgbImage::from_raw(dw, dh, out)?,
    ))
}

fn sample_warp<const N: usize>(
    src: &[u8],
    (sw, sh): (u32, u32),
    dw: u32,
    dh: u32,
    h: &[f32; 9],
) -> Vec<u8> {
    let (sw, sh) = (sw as i32, sh as i32);
    let stride = N * sw as usize;
    let mut out = vec![0u8; dw as usize * dh as usize * N];
    out.par_chunks_mut(dw as usize * N).enumerate().for_each(|(y, row)| {
        let fy = y as f32;
        let row_nx = h[1] * fy + h[2];
        let row_ny = h[4] * fy + h[5];
        let row_denom = h[7] * fy + h[8];

        for x in 0..dw as usize {
            let fx = x as f32;
            let inv = 1.0 / (h[6] * fx + row_denom);
            let sx = (h[0] * fx + row_nx) * inv;
            let sy = (h[3] * fx + row_ny) * inv;
            // A clipped paper corner can be outside the photograph. Leave
            // the missing triangle blank instead of smearing the last line
            // of handwriting across it. Ignore round-off at the sensor.
            if N == 3 && (sx < -0.5 || sy < -0.5 || sx > sw as f32 + 0.5 || sy > sh as f32 + 0.5) {
                row[x * N..][..N].fill(255);
                continue;
            }
            let sx = sx.clamp(0.0, (sw - 1) as f32);
            let sy = sy.clamp(0.0, (sh - 1) as f32);

            let xi = (sx.floor() as i32).clamp(0, sw - 2);
            let yi = (sy.floor() as i32).clamp(0, sh - 2);
            let tx = (sx - xi as f32).clamp(0.0, 1.0);
            let ty = (sy - yi as f32).clamp(0.0, 1.0);
            let tx1 = 1.0 - tx;
            let ty1 = 1.0 - ty;

            let i = (yi * sw + xi) as usize * N;
            let j = i + stride;
            let dst = &mut row[x * N..][..N];
            if N == 4 {
                // Premultiply only the four neighbours. Hidden RGB must never
                // bleed through a partially transparent boundary.
                let a = src[i + 3] as f32 * tx1 * ty1;
                let b = src[i + N + 3] as f32 * tx * ty1;
                let c = src[j + 3] as f32 * tx1 * ty;
                let d = src[j + N + 3] as f32 * tx * ty;
                let alpha = a + b + c + d;
                dst[3] = alpha.round() as u8;
                if dst[3] != 0 {
                    for k in 0..3 {
                        let color = a * src[i + k] as f32 + b * src[i + N + k] as f32
                            + c * src[j + k] as f32 + d * src[j + N + k] as f32;
                        dst[k] = (color / alpha).round() as u8;
                    }
                }
            } else {
                for k in 0..3 {
                    let v = src[i + k] as f32 * tx1 * ty1
                        + src[i + N + k] as f32 * tx * ty1
                        + src[j + k] as f32 * tx1 * ty
                        + src[j + N + k] as f32 * tx * ty;
                    dst[k] = v.round() as u8;
                }
            }
        }
    });
    out
}

// G2 entry gate for 2.6: privacy-safe unit tests for the deskew geometry core.
// Structural invariants (grep-provable; see warp_has_single_call_site below):
//   1. the warp helper is called from exactly one place, `deskew`, so the
//      perspective stage cannot be reached without detect_corners;
//   2. every candidate quad is canonicalised by order_corners (detect_corners
//      returns order_corners(&rect)) and gated by validate_reason before it is
//      scored or warped.
// Violating either makes the stage unreachable or unsound, so both assumptions
// are asserted here instead of being trusted.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_surface_contour_crosses_sheet_only_with_transverse_contrast() {
        let (w, h) = (240, 320);
        let q = [(0., 0.), (200., 0.), (200., 320.), (0., 320.)];
        let mut image = vec![40; w * h];
        let check = |pixels: &[u8]| cuts_across_sheet(&q, pixels, w, h);
        for y in 100..220 {
            image[y * w..y * w + 200].fill(212);
        }
        assert!(!check(&image), "the edge follows the sheet");
        for y in 100..220 {
            image[y * w + 200..(y + 1) * w].fill(212);
        }
        assert!(check(&image), "the edge crosses the sheet");
        image.fill(212);
        assert!(!check(&image), "no transverse contrast");
        image.fill(40);
        image[140 * w..150 * w].fill(212);
        assert!(!check(&image), "isolated glint");
    }

    #[test]
    fn crop_surface_prefer_frame_when_one_corner_nearly_flattens() {
        let image = image::DynamicImage::new_rgb8(360, 360);
        // For this family the ratio of depths is 360 / (2 * t - 360).
        // The quadrilaterals are convex, even at a ratio of six.
        for (t, allowed) in [(210., false), (240., true)] {
            let mut q = [(0., 0.), (360., 0.), (t, t), (0., 360.)];
            for _ in 0..4 {
                assert!(clockwise_page(&q));
                assert_eq!(warp(&image, &q, None, |_, _| true).is_some(), allowed);
                q.rotate_left(1);
            }
        }
    }

    #[test]
    fn reject_extreme_perspective_before_resampling() {
        // Convex and exactly projectable, but the last corner almost lies on
        // the diagonal. A successful corner fit alone does not protect text.
        let image = image::DynamicImage::new_rgb8(320, 420);
        let mut folded = [(0., 0.), (300., 0.), (300., 400.), (60., 96.)];
        let mut page = [(0., 0.), (300., 0.), (300., 400.), (60., 300.)];
        for _ in 0..4 {
            assert!(clockwise_page(&folded));
            assert!(warp(&image, &folded, None, |_, _| true).is_none());
            assert!(warp(&image, &page, None, |_, _| true).is_some());
            folded.rotate_left(1);
            page.rotate_left(1);
        }
    }

    #[test]
    fn review_proxy_corners_and_opposite_sides() {
        let q = [(0., 0.), (512., 0.), (512., 321.), (0., 321.)];
        assert_eq!(from_proxy(q, 8000, 5008, 512, 321)[2], (8000., 5008.));
        assert!(clockwise_page(&q));
        assert!(!clockwise_page(&[(0., 0.), (100., 0.), (80., 100.), (40., 30.)]));
        assert!(!clockwise_page(&[(f32::NAN, 0.), q[1], q[2], q[3]]));
        let mut trapezoid = [(0., 0.), (200., 0.), (200., 270.), (-100., 270.)];
        let r = quad_aspect(&trapezoid);
        assert!(r > 0.8 && r < 0.95);
        trapezoid.rotate_left(2);
        assert_eq!(quad_aspect(&trapezoid), r);
    }

    #[test]
    fn review_clipped_page_distinguishes_acute_from_obtuse() {
        let page = |y| [(0., 0.), (1000., 0.), (1000., 800.), (200., y)];
        assert!(!paper::ambiguous(&page(470.), 1000., 800.));
        assert!(paper::ambiguous(&page(160.), 1000., 800.));
    }

    #[test]
    fn detector_ignores_hidden_gray_before_resampling() {
        let make = |value| image::DynamicImage::ImageLumaA8(
            image::GrayAlphaImage::from_fn(8, 8, |x, _| {
                if x < 4 { image::LumaA([value, 0]) } else { image::LumaA([10, 128]) }
            }),
        );
        assert_eq!(detector_luma(&make(0), 3, 3), detector_luma(&make(255), 3, 3));
        assert_eq!(detector_luma(&make(0), 8, 8).get_pixel(0, 0)[0], 255);
    }

    #[test]
    fn detector_keeps_a_white_page_visible_on_a_clear_canvas() {
        let make = |red| image::DynamicImage::ImageRgba8(
            image::RgbaImage::from_fn(64, 48, |x, y| {
                if (8..56).contains(&x) && (6..42).contains(&y) {
                    image::Rgba([255; 4])
                } else {
                    image::Rgba([red, 0, 0, 0])
                }
            }),
        );
        let proxy = detector_luma(&make(0), 32, 24);
        assert_eq!(proxy, detector_luma(&make(255), 32, 24));
        assert_eq!(proxy.get_pixel(0, 0)[0], 0);
        assert_eq!(proxy.get_pixel(16, 12)[0], 255);
    }

    #[test]
    fn transparent_red_cannot_contaminate_the_blue_edge() {
        let src = [255, 0, 0, 0, 0, 0, 240, 255].repeat(2);
        let h = [1., 0., 0.5, 0., 1., 0., 0., 0., 1.];
        assert_eq!(sample_warp::<4>(&src, (2, 2), 1, 1, &h), [0, 0, 240, 128]);
        assert_eq!(sample_warp::<4>(&[0; 16], (2, 2), 1, 1, &h), [0; 4]);
    }

    type Case = ([(f32, f32); 4], f32, f32);

    const SKEWED_QUAD: [(f32, f32); 4] = [
        (10.0, 12.0),
        (110.0, 10.0),
        (112.0, 90.0),
        (8.0, 92.0),
    ];

    fn permutations4() -> Vec<[usize; 4]> {
        let mut out = Vec::new();
        for a in 0..4 {
            for b in 0..4 {
                for c in 0..4 {
                    for d in 0..4 {
                        let p = [a, b, c, d];
                        let mut uniq = true;
                        for i in 0..4 {
                            for j in (i + 1)..4 {
                                if p[i] == p[j] {
                                    uniq = false;
                                }
                            }
                        }
                        if uniq {
                            out.push(p);
                        }
                    }
                }
            }
        }
        out
    }

    fn hyp(area: f32, score: f32, score_region: f32) -> Hypothesis {
        Hypothesis {
            quad: [(20.0, 20.0), (80.0, 20.0), (80.0, 80.0), (20.0, 80.0)],
            area_ratio: area,
            ok_edges: 0,
            frame_touch: false,
            score,
            score_region,
            source: "test",
            step_ok: 0,
            ring_fg: 0.0,
            ring_bg: 0.0,
        }
    }

    fn hyp_q(quad: [(f32, f32); 4], area: f32, score: f32, score_region: f32) -> Hypothesis {
        Hypothesis {
            quad,
            area_ratio: area,
            ok_edges: 0,
            frame_touch: false,
            score,
            score_region,
            source: "test",
            step_ok: 0,
            ring_fg: 0.0,
            ring_bg: 0.0,
        }
    }

    fn quad_portrait(aspect: f32) -> [(f32, f32); 4] {
        let w = 60.0 * aspect;
        [
            (20.0, 20.0),
            (20.0 + w, 20.0),
            (20.0 + w, 80.0),
            (20.0, 80.0),
        ]
    }

    fn pick(list: &[Hypothesis], region_mode: bool) -> (usize, &'static str) {
        pick_index(list, region_mode, 100.0, 100.0)
    }

    fn pick_ctr(list: &[Hypothesis]) -> (usize, &'static str) {
        pick_index_mode(list, false, true, 100.0, 100.0)
    }

    fn with_ring(mut h: Hypothesis, fg: f32, bg: f32) -> Hypothesis {
        h.ring_fg = fg;
        h.ring_bg = bg;
        h
    }

    #[test]
    fn sheet_contrast_area_index_prefers_sheet_over_bigger_desk() {
        let list = [
            with_ring(hyp(0.95, 0.02, 0.02), 0.50, 0.50),
            with_ring(hyp(0.85, 0.04, 0.04), 0.92, 0.30),
        ];
        assert_eq!(sheet_contrast_area_index(&list), Some(1));
    }

    #[test]
    fn sheet_contrast_area_index_prefers_larger_area_at_equal_contrast() {
        let list = [
            with_ring(hyp(0.60, 0.05, 0.05), 0.90, 0.30),
            with_ring(hyp(0.80, 0.05, 0.05), 0.90, 0.30),
        ];
        assert_eq!(sheet_contrast_area_index(&list), Some(1));
    }

    #[test]
    fn pick_index_area_contrast_mode_picks_contrasted_sheet() {
        let list = [
            with_ring(hyp(0.95, 0.02, 0.02), 0.50, 0.50),
            with_ring(hyp(0.85, 0.04, 0.04), 0.92, 0.30),
        ];
        let (idx, reason) = pick_ctr(&list);
        assert_eq!(idx, 1);
        assert_eq!(reason, "legacy_area_contrast");
    }

    #[test]
    fn pick_index_legacy_mode_ignores_contrast_widening() {
        let list = [
            with_ring(hyp(0.95, 0.02, 0.02), 0.50, 0.50),
            with_ring(hyp(0.85, 0.04, 0.04), 0.92, 0.30),
        ];
        let (idx, reason) = pick(&list, false);
        assert_eq!(idx, 0);
        assert_eq!(reason, "legacy_score");
    }

    #[test]
    fn pick_index_keeps_winner_when_no_fragment_and_no_gate() {
        let list = [hyp(0.60, 0.20, 0.19), hyp(0.70, 0.19, 0.05)];
        let (idx, reason) = pick(&list, false);
        assert_eq!(idx, 0);
        assert_eq!(reason, "legacy_score");
    }

    #[test]
    fn pick_index_prefers_region_pick_above_ratio_gate() {
        let list = [hyp(0.30, 0.20, 0.05), hyp(0.62, 0.10, 0.19)];
        let (idx, reason) = pick(&list, false);
        assert_eq!(idx, 1);
        assert_eq!(reason, "legacy_page_detector");
    }

    #[test]
    fn pick_index_ignores_region_pick_below_ratio_gate() {
        let list = [hyp(0.50, 0.20, 0.05), hyp(0.60, 0.10, 0.19)];
        let (idx, reason) = pick(&list, false);
        assert_eq!(idx, 0);
        assert_eq!(reason, "legacy_score");
    }

    #[test]
    fn quad_aspect_is_rotation_invariant() {
        assert!((quad_aspect(&quad_portrait(0.71)) - 0.71).abs() < 1e-5);
        let landscape = [(0.0f32, 0.0f32), (1.0, 0.0), (1.0, 0.71), (0.0, 0.71)];
        assert!((quad_aspect(&landscape) - 0.71).abs() < 1e-5);
        assert!((quad_aspect(&quad_portrait(1.0)) - 1.0).abs() < 1e-5);
        let degenerate = [(0.0f32, 0.0f32), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)];
        assert_eq!(quad_aspect(&degenerate), 0.0);
    }

    #[test]
    fn sheet_band_max_index_picks_largest_within_band() {
        let list = [
            hyp_q(quad_portrait(0.71), 0.30, 0.30, 0.10),
            hyp_q(quad_portrait(0.71), 0.62, 0.10, 0.05),
            hyp_q(quad_portrait(1.60), 0.90, 0.05, 0.02),
        ];
        assert_eq!(sheet_band_max_index(&list, 100.0, 100.0), Some(1));
        let only_wide = [hyp_q(quad_portrait(1.60), 0.90, 0.05, 0.02)];
        assert_eq!(sheet_band_max_index(&only_wide, 100.0, 100.0), None);
    }

    #[test]
    fn sheet_band_accepts_landscape_sheet() {
        let list = [
            hyp_q(quad_portrait(0.50), 0.30, 0.30, 0.10),
            hyp_q(quad_portrait(1.40), 0.62, 0.10, 0.05),
        ];
        assert_eq!(sheet_band_max_index(&list, 100.0, 100.0), Some(1));
    }

    #[test]
    fn pick_index_widens_to_sheet_band_above_ratio() {
        let list = [
            hyp_q(quad_portrait(0.71), 0.30, 0.30, 0.10),
            hyp_q(quad_portrait(0.71), 0.60, 0.10, 0.05),
        ];
        let (idx, reason) = pick(&list, false);
        assert_eq!(idx, 1);
        assert_eq!(reason, "legacy_sheet_band");
    }

    #[test]
    fn pick_index_keeps_winner_below_widen_ratio() {
        let list = [
            hyp_q(quad_portrait(0.71), 0.30, 0.30, 0.10),
            hyp_q(quad_portrait(0.71), 0.34, 0.10, 0.05),
        ];
        let (idx, reason) = pick(&list, false);
        assert_eq!(idx, 0);
        assert_eq!(reason, "legacy_score");
    }

    #[test]
    fn pick_index_keeps_fragment_rule_first() {
        let list = [
            hyp_q(quad_portrait(0.71), 0.20, 0.30, 0.10),
            hyp_q(quad_portrait(0.71), 0.62, 0.10, 0.05),
        ];
        let (idx, reason) = pick(&list, false);
        assert_eq!(idx, 1);
        assert_eq!(reason, "legacy_fragment");
    }

    #[test]
    fn pick_index_region_mode_ignores_sheet_band() {
        let list = [
            hyp_q(quad_portrait(0.71), 0.20, 0.30, 0.02),
            hyp_q(quad_portrait(0.71), 0.60, 0.10, 0.0100),
        ];
        let (idx, reason) = pick(&list, true);
        assert_eq!(idx, 0);
        assert_eq!(reason, "region_tiebreak");
    }

    #[test]
    fn pick_index_takes_largest_area_for_fragment() {
        let list = [hyp(0.20, 0.30, 0.05), hyp(0.25, 0.10, 0.06), hyp(0.88, 0.01, 0.02)];
        let (idx, reason) = pick(&list, false);
        assert_eq!(idx, 2);
        assert_eq!(reason, "legacy_fragment");
    }

    #[test]
    fn pick_index_region_mode_uses_area_within_tolerance() {
        let list = [hyp(0.74, 0.09, 0.0913), hyp(0.75, 0.09, 0.0888), hyp(0.20, 0.09, 0.02)];
        let (idx, reason) = pick(&list, true);
        assert_eq!(idx, 1);
        assert_eq!(reason, "region_tiebreak");
    }

    #[test]
    fn pick_index_region_mode_ignores_areas_below_tolerance() {
        let list = [hyp(0.20, 0.09, 0.0300), hyp(0.90, 0.09, 0.0001)];
        let (idx, reason) = pick(&list, true);
        assert_eq!(idx, 0);
        assert_eq!(reason, "region_tiebreak");
    }

    #[test]
    fn pick_index_is_safe_on_single_hypothesis() {
        let list = [hyp(0.90, 0.10, 0.10)];
        assert_eq!(pick(&list, false).0, 0);
        assert_eq!(pick(&list, true).0, 0);
    }

    #[test]
    fn sheet_widen_ok_rejects_frame_sized_quad() {
        let frame = [(0.0f32, 0.0f32), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)];
        assert!(frame_hugging(&frame, 100.0, 100.0));
        assert!(!sheet_widen_ok(&frame, 0.98, 100.0, 100.0));
    }

    #[test]
    fn sheet_widen_ok_rejects_near_full_area_quad() {
        let slanted = [(0.0f32, 6.0f32), (78.0, 0.0), (100.0, 124.0), (22.0, 130.0)];
        assert!(!frame_hugging(&slanted, 100.0, 130.0));
        assert!(!sheet_widen_ok(&slanted, 0.94, 100.0, 130.0));
        assert!(sheet_widen_ok(&slanted, 0.74, 100.0, 130.0));
    }

    #[test]
    fn sheet_widen_ok_rejects_frame_hugging_quad() {
        let hugging = [(0.0f32, 0.0f32), (75.0, 0.0), (75.0, 100.0), (0.0, 100.0)];
        let aspect = quad_aspect(&hugging);
        assert!(aspect > SHEET_BAND_ASPECT_MIN && aspect < SHEET_BAND_ASPECT_MAX);
        assert!(!frame_hugging(&quad_portrait(0.71), 100.0, 100.0));
        assert!(frame_hugging(&hugging, 100.0, 100.0));
        assert!(!sheet_widen_ok(&hugging, 0.75, 100.0, 100.0));
    }

    #[test]
    fn sheet_widen_ok_accepts_inset_sheet() {
        let inset = [(10.0f32, 12.0f32), (72.0, 8.0), (68.0, 96.0), (8.0, 92.0)];
        assert!(!frame_hugging(&inset, 100.0, 100.0));
        assert!(sheet_widen_ok(&inset, 0.51, 100.0, 100.0));
    }

    #[test]
    fn winner_is_fragment_flags_table_inside_sheet() {
        let c = with_ring(hyp(0.320, 0.1724, 0.1724), 0.60, 0.96);
        assert!(winner_is_fragment(&c));
    }

    #[test]
    fn winner_is_fragment_flags_tight_margin_fragment() {
        let c = with_ring(hyp(0.283, 0.1050, 0.1050), 0.80, 0.79);
        assert!(winner_is_fragment(&c));
    }

    #[test]
    fn winner_is_fragment_keeps_full_frame_sheet() {
        let c = with_ring(hyp(0.867, 0.2227, 0.2227), 0.77, 0.98);
        assert!(!winner_is_fragment(&c));
    }

    #[test]
    fn winner_is_fragment_keeps_small_sheet_on_dark_desk() {
        let c = with_ring(hyp(0.422, 0.1139, 0.1139), 1.00, 0.48);
        assert!(!winner_is_fragment(&c));
    }

    #[test]
    fn winner_is_fragment_ignores_unmeasured_ring() {
        let c = hyp(0.134, 0.0436, 0.0436);
        assert!(!winner_is_fragment(&c));
    }

    #[test]
    fn pick_index_rejects_frame_hugging_band_candidate() {
        let list = [
            hyp_q(quad_portrait(0.71), 0.30, 0.30, 0.10),
            hyp_q(
                [(0.0f32, 0.0f32), (75.0, 0.0), (75.0, 100.0), (0.0, 100.0)],
                0.75,
                0.10,
                0.05,
            ),
        ];
        let (idx, reason) = pick(&list, false);
        assert_eq!(idx, 0);
        assert_eq!(reason, "legacy_score");
    }

    #[test]
    fn pick_index_accepts_inset_band_candidate() {
        let list = [
            hyp_q(quad_portrait(0.71), 0.30, 0.30, 0.10),
            hyp_q(
                [(10.0f32, 12.0f32), (72.0, 8.0), (68.0, 96.0), (8.0, 92.0)],
                0.51,
                0.10,
                0.05,
            ),
        ];
        let (idx, reason) = pick(&list, false);
        assert_eq!(idx, 1);
        assert_eq!(reason, "legacy_sheet_band");
    }

    #[test]
    fn pick_index_fragment_skips_frame_hugging_candidate() {
        let list = [
            hyp_q(quad_portrait(0.71), 0.20, 0.30, 0.10),
            hyp_q(
                [(8.0f32, 8.0f32), (70.0, 8.0), (70.0, 92.0), (8.0, 92.0)],
                0.50,
                0.10,
                0.05,
            ),
            hyp_q(
                [
                    (0.0f32, 0.0f32),
                    (100.0, 0.0),
                    (100.0, 100.0),
                    (0.0, 100.0),
                ],
                0.98,
                0.09,
                0.04,
            ),
        ];
        let (idx, reason) = pick(&list, false);
        assert_eq!(idx, 1);
        assert_eq!(reason, "legacy_fragment");
    }

    #[test]
    fn order_corners_is_permutation_invariant() {
        let perms = permutations4();
        assert_eq!(perms.len(), 24);
        let canon = order_corners(&SKEWED_QUAD);
        for p in perms {
            let q = [
                SKEWED_QUAD[p[0]],
                SKEWED_QUAD[p[1]],
                SKEWED_QUAD[p[2]],
                SKEWED_QUAD[p[3]],
            ];
            assert_eq!(order_corners(&q), canon, "perm={:?}", p);
        }
    }

    #[test]
    fn order_corners_is_idempotent() {
        let c1 = order_corners(&SKEWED_QUAD);
        assert_eq!(order_corners(&c1), c1);
    }

    #[test]
    fn order_corners_is_start_and_direction_stable() {
        let base = order_corners(&SKEWED_QUAD);
        let rotated = [
            SKEWED_QUAD[1],
            SKEWED_QUAD[2],
            SKEWED_QUAD[3],
            SKEWED_QUAD[0],
        ];
        let reversed = [
            SKEWED_QUAD[3],
            SKEWED_QUAD[2],
            SKEWED_QUAD[1],
            SKEWED_QUAD[0],
        ];
        assert_eq!(order_corners(&rotated), base);
        assert_eq!(order_corners(&reversed), base);
    }

    #[test]
    fn order_corners_returns_tl_tr_br_bl() {
        let tl = (10.0f32, 10.0f32);
        let tr = (100.0f32, 14.0f32);
        let br = (96.0f32, 104.0f32);
        let bl = (12.0f32, 100.0f32);
        assert_eq!(order_corners(&[br, bl, tl, tr]), [tl, tr, br, bl]);
    }

    #[test]
    fn quad_edges_and_exits_are_winding_independent() {
        let mut q = [(0., 0.), (90., 0.), (90., 60.), (0., 60.)];
        for _ in 0..2 {
            let sign = quad_orientation(&q);
            assert!(quad_contains(&q, sign, 0., 0.));
            assert!(quad_contains(&q, sign, 90., 30.));
            assert!(!quad_contains(&q, sign, 90.01, 30.));
            assert_eq!(ray_quad_exit(&q, 40., 20., 1., 0.), 50.);
            assert_eq!(ray_quad_exit(&q, 40., 20., 0., -1.), 20.);
            assert_eq!(ray_quad_exit(&q, 40., 20., 0., 0.), -1.);
            assert_eq!(point_seg_dist((93., 64.), (90., 0.), (90., 60.)), 5.);
            q.reverse();
        }
    }

    #[test]
    fn order_corners_handles_diagonal_quads() {
        let diamond = [
            (0.0f32, -10.0f32),
            (10.0f32, 0.0f32),
            (0.0f32, 10.0f32),
            (-10.0f32, 0.0f32),
        ];
        let canon = order_corners(&diamond);
        let mut distinct: Vec<(f32, f32)> = Vec::new();
        for p in canon {
            assert!(!distinct.contains(&p), "order_corners duplicated a corner: {p:?}");
            distinct.push(p);
        }
        assert_eq!(distinct.len(), 4);
        for p in permutations4() {
            let q = [diamond[p[0]], diamond[p[1]], diamond[p[2]], diamond[p[3]]];
            assert_eq!(order_corners(&q), canon, "perm={:?}", p);
        }
        assert_eq!(order_corners(&canon), canon, "not idempotent on a diamond");
    }

    #[test]
    fn cross_f_is_positive_counter_clockwise() {
        assert!(cross_f((0.0, 0.0), (1.0, 0.0), (0.0, 1.0)) > 0.0);
        assert!(cross_f((0.0, 0.0), (0.0, 1.0), (1.0, 0.0)) < 0.0);
    }

    #[test]
    fn hull_is_quad_accepts_convex_quad() {
        let square = [(0.0f32, 0.0f32), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        assert!(hull_is_quad(&square));
        let diamond = [(0.0f32, 10.0f32), (10.0, 0.0), (20.0, 10.0), (10.0, 20.0)];
        assert!(hull_is_quad(&diamond));
    }

    #[test]
    fn hull_is_quad_rejects_interior_point() {
        let c = [(0.0f32, 0.0f32), (10.0, 0.0), (10.0, 10.0), (5.0, 5.0)];
        assert!(!hull_is_quad(&c));
    }

    #[test]
    fn hull_is_quad_rejects_collinear_points() {
        let c = [(0.0f32, 0.0f32), (10.0, 0.0), (20.0, 0.0), (30.0, 0.0)];
        assert!(!hull_is_quad(&c));
    }

    #[test]
    fn hull_is_quad_rejects_duplicate_vertex() {
        let c = [
            (1356.0f32, 68.0f32),
            (1356.0, 68.0),
            (1972.0, 1312.0),
            (108.0, 1440.0),
        ];
        assert!(!hull_is_quad(&c));
    }

    #[test]
    fn fragment_guard_skips_degenerate_pick() {
        let c = with_ring(
            hyp_q(
                [
                    (1356.0f32, 68.0f32),
                    (1356.0, 68.0),
                    (1972.0, 1312.0),
                    (108.0, 1440.0),
                ],
                0.381,
                0.1724,
                0.1724,
            ),
            0.97,
            0.99,
        );
        assert!(winner_is_fragment(&c));
        assert!(!hull_is_quad(&c.quad));
    }

    #[test]
    fn hull_is_quad_is_permutation_invariant() {
        let c = [(0.0f32, 0.0f32), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        for p in permutations4() {
            let q = [c[p[0]], c[p[1]], c[p[2]], c[p[3]]];
            assert!(hull_is_quad(&q), "perm={:?}", p);
        }
    }

    #[test]
    fn polygon_area_matches_known_square() {
        let square = [(0.0f32, 0.0f32), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        assert!((polygon_area(&square) - 100.0).abs() < 1e-3);
    }

    #[test]
    fn validate_accepts_healthy_quad() {
        let c = [
            (100.0f32, 100.0f32),
            (400.0, 110.0),
            (390.0, 540.0),
            (95.0, 520.0),
        ];
        assert_eq!(validate_reason(&c, 640.0, 640.0), None);
        assert!(validate(&c, 640.0, 640.0));
    }

    #[test]
    fn validate_reason_rejects_frame() {
        let c = [
            (-5.0f32, 100.0f32),
            (400.0, 100.0),
            (400.0, 500.0),
            (0.0, 500.0),
        ];
        assert_eq!(validate_reason(&c, 640.0, 640.0), Some("frame"));
        assert!(!validate(&c, 640.0, 640.0));
    }

    #[test]
    fn validate_reason_rejects_area() {
        let c = [
            (300.0f32, 300.0f32),
            (400.0, 300.0),
            (400.0, 400.0),
            (300.0, 400.0),
        ];
        assert_eq!(validate_reason(&c, 640.0, 640.0), Some("area"));
    }

    #[test]
    fn validate_reason_rejects_aspect() {
        let c = [
            (50.0f32, 50.0f32),
            (150.0, 50.0),
            (150.0, 550.0),
            (50.0, 550.0),
        ];
        assert_eq!(validate_reason(&c, 640.0, 640.0), Some("aspect"));
    }

    #[test]
    fn validate_reason_rejects_selfintersecting_order() {
        let c = [
            (0.0f32, 0.0f32),
            (639.0, 0.0),
            (0.0, 639.0),
            (100.0, 100.0),
        ];
        assert_eq!(validate_reason(&c, 640.0, 640.0), Some("convex"));
        assert!(!validate(&c, 640.0, 640.0));
    }

    #[test]
    fn validate_tracks_reason_exactly() {
        let cases: [Case; 5] = [
            (
                [
                    (100.0, 100.0),
                    (400.0, 110.0),
                    (390.0, 540.0),
                    (95.0, 520.0),
                ],
                640.0,
                640.0,
            ),
            (
                [(-5.0, 100.0), (400.0, 100.0), (400.0, 500.0), (0.0, 500.0)],
                640.0,
                640.0,
            ),
            (
                [
                    (300.0, 300.0),
                    (400.0, 300.0),
                    (400.0, 400.0),
                    (300.0, 400.0),
                ],
                640.0,
                640.0,
            ),
            (
                [(50.0, 50.0), (150.0, 50.0), (150.0, 550.0), (50.0, 550.0)],
                640.0,
                640.0,
            ),
            (
                [(0.0, 0.0), (639.0, 0.0), (0.0, 639.0), (100.0, 100.0)],
                640.0,
                640.0,
            ),
        ];
        for (c, dw, dh) in cases {
            assert_eq!(validate(&c, dw, dh), validate_reason(&c, dw, dh).is_none());
        }
    }

    #[test]
    fn validate_implies_consistent_cross_signs() {
        let cases: [Case; 4] = [
            (
                [
                    (100.0, 100.0),
                    (400.0, 110.0),
                    (390.0, 540.0),
                    (95.0, 520.0),
                ],
                640.0,
                640.0,
            ),
            (
                [(50.0, 50.0), (600.0, 90.0), (590.0, 600.0), (60.0, 560.0)],
                640.0,
                640.0,
            ),
            (
                [
                    (300.0, 300.0),
                    (400.0, 300.0),
                    (400.0, 400.0),
                    (300.0, 400.0),
                ],
                640.0,
                640.0,
            ),
            (
                [(0.0, 0.0), (639.0, 0.0), (0.0, 639.0), (100.0, 100.0)],
                640.0,
                640.0,
            ),
        ];
        for (c, dw, dh) in cases {
            if !validate(&c, dw, dh) {
                continue;
            }
            let signs = [
                cross_f(c[0], c[1], c[2]).signum(),
                cross_f(c[1], c[2], c[3]).signum(),
                cross_f(c[2], c[3], c[0]).signum(),
                cross_f(c[3], c[0], c[1]).signum(),
            ];
            assert!(signs[0] != 0.0, "degenerate corner set accepted: {:?}", c);
            for s in signs {
                assert_eq!(s, signs[0], "inconsistent cross sign for {:?}", c);
            }
        }
    }

    #[test]
    fn warp_residual_is_zero_for_identity() {
        let h = [1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        let q = [(0.0f32, 0.0f32), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let (worst, mean, rel) = warp_residual(&h, &q, &q);
        assert!(worst.abs() < 1e-4, "worst={worst}");
        assert!(mean.abs() < 1e-4, "mean={mean}");
        assert!(rel.abs() < 1e-4, "rel={rel}");
    }

    #[test]
    fn warp_residual_reports_worst_mismatch() {
        let h = [1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        let from = [(0.0f32, 0.0f32), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let to = [(0.0f32, 0.0f32), (12.5, 0.0), (12.5, 10.0), (0.0, 10.0)];
        let (worst, _, _) = warp_residual(&h, &from, &to);
        assert!((worst - 2.5).abs() < 1e-3, "worst={worst}");
    }

    #[test]
    fn warp_residual_is_infinite_when_denominator_vanishes() {
        let h = [1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
        let from = [(1.0f32, 1.0f32), (2.0, 2.0), (3.0, 3.0), (4.0, 4.0)];
        let to = [(0.0f32, 0.0f32); 4];
        let (worst, mean, rel) = warp_residual(&h, &from, &to);
        assert!(worst.is_infinite() && mean.is_infinite() && rel.is_infinite());
    }

    #[test]
    fn warp_degeneracy_is_one_for_identity() {
        let h = [1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        let (denom_min, jac_min) = warp_degeneracy(&h, 100.0, 100.0);
        assert!((denom_min - 1.0).abs() < 1e-6, "denom_min={denom_min}");
        assert!((jac_min - 1.0).abs() < 1e-6, "jac_min={jac_min}");
    }

    #[test]
    fn warp_degeneracy_collapses_on_zero_matrix() {
        let h = [0.0f32; 9];
        let (denom_min, jac_min) = warp_degeneracy(&h, 100.0, 100.0);
        assert!(denom_min == 0.0, "denom_min={denom_min}");
        assert!(jac_min == 0.0, "jac_min={jac_min}");
    }

    #[test]
    fn homography_reproduces_its_own_correspondence() {
        let dst = [(0.0f32, 0.0f32), (100.0, 0.0), (100.0, 50.0), (0.0, 50.0)];
        let src = [(10.0f32, 12.0f32), (120.0, 8.0), (118.0, 60.0), (14.0, 58.0)];
        let (h, degenerate) = homography(&dst, &src);
        assert!(!degenerate, "well-conditioned 4-point DLT flagged degenerate");
        let (worst, _, _) = warp_residual(&h, &dst, &src);
        assert!(worst < WARP_RES_TOL_PX, "worst={worst}");
    }

    #[test]
    fn homography_on_coincident_corners_yields_no_solution() {
        let from = [(5.0f32, 5.0f32), (5.0, 5.0), (5.0, 5.0), (5.0, 5.0)];
        let to = [(0.0f32, 0.0f32), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        let (h, degenerate) = homography(&from, &to);
        let (worst, _, _) = warp_residual(&h, &from, &to);
        assert!(
            degenerate || !worst.is_finite() || worst > WARP_RES_TOL_PX,
            "degenerate input produced an accepted solve: degen={degenerate} worst={worst}"
        );
    }

    fn synth_paper(
        w: usize,
        h: usize,
        rect: (usize, usize, usize, usize),
        paper: u8,
        bg: u8,
    ) -> Vec<u8> {
        let mut v = vec![bg; w * h];
        for y in rect.1..rect.3 {
            for x in rect.0..rect.2 {
                v[y * w + x] = paper;
            }
        }
        v
    }

    fn synth_rings(w: usize, h: usize, rings: &[(usize, u8)], outside: u8) -> Vec<u8> {
        let cx = (w / 2) as i64;
        let cy = (h / 2) as i64;
        let mut v = vec![outside; w * h];
        for y in 0..h {
            for x in 0..w {
                let d = (x as i64 - cx).abs().max((y as i64 - cy).abs()) as usize;
                for &(lim, val) in rings.iter() {
                    if d < lim {
                        v[y * w + x] = val;
                        break;
                    }
                }
            }
        }
        v
    }

    fn refine_pick_by_ray_edge(
        luma: &[u8],
        w: usize,
        h: usize,
        pick: &[(f32, f32); 4],
    ) -> Option<[(f32, f32); 4]> {
        refine_pick_by_ray_edge_scaled(luma, w, h, pick, 1.0, &EdgeRefineCfg::default()).0
    }

    #[test]
    fn edge_refine_shrinks_pick_to_paper_edge() {
        let (w, h) = (160usize, 200usize);
        let img = synth_paper(w, h, (16, 20, 144, 180), 200, 40);
        let pick = [
            (8.0f32, 12.0f32),
            (152.0, 12.0),
            (152.0, 188.0),
            (8.0, 188.0),
        ];
        let res = refine_pick_by_ray_edge(&img, w, h, &pick).expect("expected a shrink proposal");
        let expect = [
            (16.0f32, 20.0f32),
            (144.0, 20.0),
            (144.0, 180.0),
            (16.0, 180.0),
        ];
        for i in 0..4 {
            assert!(
                (res[i].0 - expect[i].0).abs() <= 3.0,
                "corner {i} x={} expected {}",
                res[i].0,
                expect[i].0
            );
            assert!(
                (res[i].1 - expect[i].1).abs() <= 3.0,
                "corner {i} y={} expected {}",
                res[i].1,
                expect[i].1
            );
        }
        assert!(polygon_area(&res) < polygon_area(&pick));
        assert_eq!(res, order_corners(&res));
        assert!(validate(&res, w as f32, h as f32));
    }

    #[test]
    fn edge_refine_is_no_op_without_edge_signal() {
        let (w, h) = (160usize, 200usize);
        let img = vec![205u8; w * h];
        let pick = [
            (20.0f32, 24.0f32),
            (140.0, 24.0),
            (140.0, 176.0),
            (20.0, 176.0),
        ];
        assert!(refine_pick_by_ray_edge(&img, w, h, &pick).is_none());
    }

    #[test]
    fn edge_refine_scaled_keeps_geometry_at_double_resolution() {
        let (w, h) = (240usize, 340usize);
        let img = synth_paper(w, h, (28, 38, 212, 302), 200, 40);
        let pick = [
            (14.0f32, 19.0f32),
            (226.0, 19.0),
            (226.0, 321.0),
            (14.0, 321.0),
        ];
        let base = refine_pick_by_ray_edge(&img, w, h, &pick).expect("proxy propose");
        let (w2, h2) = (w * 2, h * 2);
        let img2 = synth_paper(w2, h2, (56, 76, 424, 604), 200, 40);
        let pick2 = pick.map(|(x, y)| (x * 2.0, y * 2.0));
        let (scaled, st) = refine_pick_by_ray_edge_scaled(
            &img2,
            w2,
            h2,
            &pick2,
            2.0,
            &EdgeRefineCfg::default(),
        );
        let scaled = scaled.expect("double resolution propose");
        assert_eq!(st.gate, "ok");
        assert!((st.step - 2.0 * EDGE_REFINE_STEP).abs() < 1e-3, "step={}", st.step);
        assert_eq!(st.win, 2 * EDGE_REFINE_WIN);
        for i in 0..4 {
            assert!(
                (scaled[i].0 - base[i].0 * 2.0).abs() <= 5.0,
                "corner {i} x={} expected {}",
                scaled[i].0,
                base[i].0 * 2.0
            );
            assert!(
                (scaled[i].1 - base[i].1 * 2.0).abs() <= 5.0,
                "corner {i} y={} expected {}",
                scaled[i].1,
                base[i].1 * 2.0
            );
        }
    }

    #[test]
    fn edge_refine_scaled_reports_ray_gate() {
        let (w, h) = (160usize, 200usize);
        let img = vec![205u8; w * h];
        let pick = [
            (20.0f32, 24.0f32),
            (140.0, 24.0),
            (140.0, 176.0),
            (20.0, 176.0),
        ];
        let (res, st) = refine_pick_by_ray_edge_scaled(
            &img,
            w,
            h,
            &pick,
            1.0,
            &EdgeRefineCfg::default(),
        );
        assert!(res.is_none());
        assert_eq!(st.gate, "side_pts");
        assert!(st.rays[3] >= EDGE_REFINE_RAYS - 4, "rays={:?}", st.rays);
    }

    #[test]
    fn edge_refine_scaled_tie_break_prefers_the_nearest_jump() {
        let (w, h) = (1520usize, 1520usize);
        let img = synth_rings(w, h, &[(642, 200), (669, 40), (696, 200)], 40);
        let pick = [
            (120.0f32, 120.0f32),
            (1400.0, 120.0),
            (1400.0, 1400.0),
            (120.0, 1400.0),
        ];
        let probe = |k: f32, cfg: &EdgeRefineCfg| {
            let (quad, st) = refine_pick_by_ray_edge_scaled(&img, w, h, &pick, k, cfg);
            let info = format!(
                "k={} gate={} step={} win={} jump={:.1} sides={:?} rays={:?} quad={:?}",
                k, st.gate, st.step, st.win, st.jump_thr, st.sides, st.rays, quad
            );
            (quad, info)
        };
        let (base_quad, base_info) = probe(1.0, &EdgeRefineCfg::default());
        let (scaled_quad, scaled_info) = probe(1.5, &EdgeRefineCfg::default());
        let detail = format!("{base_info} | {scaled_info}");
        let base_quad =
            base_quad.unwrap_or_else(|| panic!("proxy tie-break propose -> {detail}"));
        let scaled_quad =
            scaled_quad.unwrap_or_else(|| panic!("scaled tie-break propose -> {detail}"));
        for i in 0..4 {
            assert!(
                (scaled_quad[i].0 - base_quad[i].0).abs() <= 3.0,
                "corner {i} {detail}"
            );
            assert!(
                (scaled_quad[i].1 - base_quad[i].1).abs() <= 3.0,
                "corner {i} {detail}"
            );
        }
        assert!((base_quad[0].0 - 118.0).abs() <= 3.0, "{detail}");
    }

    #[test]
    fn edge_paper_out_detects_edge_cutting_into_sheet() {
        let (w, h) = (240usize, 240usize);
        let img = synth_paper(w, h, (40, 40, 200, 200), 210, 30);

        let inside = [
            (60.0f32, 60.0f32),
            (180.0, 60.0),
            (180.0, 180.0),
            (60.0, 180.0),
        ];
        let (all, frac, med, tail) = edge_paper_out_stats(&inside, &img, w, h);
        assert!(all > 0.9, "all={all}");
        assert_eq!(frac.iter().filter(|f| **f > 0.9).count(), 4, "frac={frac:?}");
        assert!((med - 210.0).abs() < 1.0, "med={med}");
        assert!((tail - 4.0).abs() < 1.0, "tail={tail}");

        let on_edge = [
            (40.0f32, 40.0f32),
            (200.0, 40.0),
            (200.0, 200.0),
            (40.0, 200.0),
        ];
        let (all, frac, _, _) = edge_paper_out_stats(&on_edge, &img, w, h);
        assert!(all < 0.1, "all={all}");
        assert_eq!(frac.iter().filter(|f| **f > 0.1).count(), 0, "frac={frac:?}");

        let cut = [
            (40.0f32, 40.0f32),
            (120.0, 40.0),
            (120.0, 200.0),
            (40.0, 200.0),
        ];
        let (all, frac, _, _) = edge_paper_out_stats(&cut, &img, w, h);
        assert!(frac[1] > 0.9, "right={}", frac[1]);
        assert!(frac[3] < 0.1, "left={}", frac[3]);
        assert!(all > 0.2 && all < 0.3, "all={all}");
    }

    #[test]
    fn edge_refine_rejects_degenerate_point_quad() {
        let (w, h) = (256usize, 256usize);
        let img = synth_paper(w, h, (78, 78, 178, 178), 210, 30);
        let pick = [
            (28.0f32, 28.0f32),
            (228.0, 28.0),
            (228.0, 228.0),
            (28.0, 228.0),
        ];
        assert!(refine_pick_by_ray_edge(&img, w, h, &pick).is_none());
    }

    #[test]
    fn edge_refine_rejects_widening_beyond_pick() {
        let (w, h) = (240usize, 240usize);
        let mut img = synth_paper(w, h, (40, 40, 200, 200), 210, 30);
        for y in 78..162 {
            for x in 78..162 {
                img[y * w + x] = 40;
            }
        }
        let pick = [
            (90.0f32, 90.0f32),
            (150.0, 90.0),
            (150.0, 150.0),
            (90.0, 150.0),
        ];
        assert!(refine_pick_by_ray_edge(&img, w, h, &pick).is_none());
    }

    #[test]
    fn edge_refine_requires_support_on_every_side() {
        let (w, h) = (160usize, 240usize);
        let img = synth_paper(w, h, (40, 0, 120, 240), 200, 40);
        let pick = [
            (30.0f32, 10.0f32),
            (130.0, 10.0),
            (130.0, 230.0),
            (30.0, 230.0),
        ];
        assert!(refine_pick_by_ray_edge(&img, w, h, &pick).is_none());
    }

    #[test]
    fn edge_refine_is_safe_on_degenerate_pick() {
        let img = vec![128u8; 64 * 64];
        let pick = [(10.0f32, 10.0f32), (10.0, 10.0), (10.0, 10.0), (10.0, 10.0)];
        assert!(refine_pick_by_ray_edge(&img, 64, 64, &pick).is_none());
    }


    #[test]
    fn warp_has_single_call_site() {
        let src = include_str!("crop.rs");
        let production = src.split("#[cfg(test)]").next().unwrap_or(src);
        let calls = production.lines().filter(|l| l.contains("warp(&")).count();
        let defs = production
            .lines()
            .filter(|l| l.trim_start().starts_with("fn warp("))
            .count();
        assert_eq!(calls, 1, "expected a single warp( call site, got {calls}");
        assert_eq!(defs, 1, "expected a single warp( definition, got {defs}");
    }

    #[test]
    fn box_blur_radius_zero_is_a_pure_copy() {
        let (w, h) = (8usize, 5usize);
        let src: Vec<u8> = (0..(w * h) as u32).map(|i| (i * 37 % 251) as u8).collect();
        assert_eq!(box_blur_gray(&src, w, h, 0), src);
    }
}
