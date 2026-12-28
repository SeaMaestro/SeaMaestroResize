use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use image::{DynamicImage, RgbaImage};
use ort::ep;
use ort::session::Session;
use ort::value::Tensor;

use crate::Config;

const MODEL: &[u8] = include_bytes!(env!("SEAMAESTRO_CUT_MODEL"));
const MODEL_PATH: &str = env!("SEAMAESTRO_CUT_MODEL");
const INPUT_SIZE: usize = 1024;
const TILE_OVERLAP: u32 = 256;
const DE_FRINGE_BASE_RADIUS: f64 = 90.0;
const DE_FRINGE_BASE_SIDE: f64 = 1024.0;
const DE_FRINGE_MIN_RADIUS: usize = 4;
const ALPHA_LEVELS: Option<(f32, f32)> = Some((0.03, 0.50));
const CUT_MIN_FREE_RAM: u64 = 3 * 1024 * 1024 * 1024;
const DE_FRINGE_BLEND: f32 = 0.75;
const DE_FRINGE_STRIP_H: usize = 512;
const DE_FRINGE_STRIP_MIN_H: usize = 128;
const DE_FRINGE_STRIP_BUDGET: usize = 512 * 1024 * 1024;

#[allow(dead_code)]
pub(crate) const EP_AUTO: u8 = 0;
pub(crate) const EP_CPU: u8 = 1;
pub(crate) const EP_DML: u8 = 2;

struct Engine {
    session: Session,
    dml: bool,
    requested: (u8, usize),
}

static SESSION: Mutex<Option<Engine>> = Mutex::new(None);
static CPU_REFINE_NOTE_SHOWN: AtomicBool = AtomicBool::new(false);

fn cpu_refine_note_once(is_dml: bool) -> bool {
    if is_dml {
        return false;
    }
    !CPU_REFINE_NOTE_SHOWN.swap(true, Ordering::Relaxed)
}

fn ort_err<R>(err: ort::Error<R>) -> anyhow::Error {
    anyhow::anyhow!("{err}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DmlFailure {
    Oom,
    Gpu,
}

#[derive(Debug)]
struct DmlFatal {
    kind: DmlFailure,
    detail: String,
}

impl std::fmt::Display for DmlFatal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.detail)
    }
}

impl std::error::Error for DmlFatal {}

fn classify_dml_failure(text: &str) -> Option<DmlFailure> {
    let lower = text.to_ascii_lowercase();
    // ORT can print the entire provider list even for an unrelated CPU error.
    let has_code = |code: &str| {
        lower.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|token| token.strip_prefix("0x").unwrap_or(token) == code)
    };
    if has_code("8007000e")
        || has_code("e_outofmemory")
        || lower.contains("out of memory")
        || lower.contains("not enough memory")
    {
        return Some(DmlFailure::Oom);
    }
    let gpu = has_code("887a0020")
        || has_code("887a0005")
        || has_code("887a0006")
        || has_code("887a0001")
        || lower.contains("driver's state is probably suspect")
        || lower.contains("an internal issue prevented the driver")
        || lower.contains("device removed")
        || lower.contains("device hung")
        || lower.contains("dmlexecutionprovider failure")
        || lower.contains("dmlgraphfusionhelper")
        || lower.contains("directml failure");
    if gpu {
        Some(DmlFailure::Gpu)
    } else {
        None
    }
}

fn classify_ort_failure(code: ort::error::ErrorCode, text: &str) -> Option<DmlFailure> {
    use ort::error::ErrorCode;
    match code {
        ErrorCode::ExecutionProviderFailure => classify_dml_failure(text).or(Some(DmlFailure::Gpu)),
        ErrorCode::GenericFailure | ErrorCode::RuntimeException | ErrorCode::EngineError => {
            classify_dml_failure(text)
        }
        // An invalid tensor or graph is not fixed by retrying on the CPU.
        _ => None,
    }
}

fn model_name() -> &'static str {
    Path::new(MODEL_PATH)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(MODEL_PATH)
}

fn session_bytes(use_dml: bool) -> u64 {
    (if use_dml { 3072 } else { 4864 }) << 20
}

pub(crate) fn frame_headroom(ep: u8, available: u64) -> u64 {
    available.saturating_sub(session_bytes(ep == EP_DML))
}

#[cfg(any(windows, test))]
fn session_commit_ready(use_dml: bool, available: Option<u64>) -> bool {
    available.is_none_or(|bytes| bytes >= session_bytes(use_dml) + (128 << 20))
}

fn wait_session_memory(use_dml: bool) -> Result<()> {
    #[cfg(windows)]
    crate::wait_for_memory(|| {
        session_commit_ready(use_dml, crate::windows_memory().map(|m| m.ull_avail_page_file))
    }).with_context(|| {
        let device = if use_dml { "DirectML" } else { "CPU" };
        let available = crate::windows_memory().map(|m| (m.ull_avail_page_file >> 20).to_string())
            .unwrap_or_else(|| "?".into());
        format!("BEN2 · {device} · Windows commit {available} MiB < {} MiB", (session_bytes(use_dml) >> 20) + 128)
    })?;
    #[cfg(not(windows))]
    let _ = use_dml;
    Ok(())
}

fn is_dml_placement(location: &str, message: &str) -> bool {
    if !location.contains("VerifyEachNodeIsAssignedToAnEp") {
        return false;
    }
    let line = message.trim();
    line.strip_prefix("All nodes placed on [DmlExecutionProvider]. Number of nodes: ")
        .or_else(|| line.strip_prefix("Node(s) placed on [DmlExecutionProvider]. Number of nodes: "))
        .and_then(|n| n.parse::<usize>().ok())
        .is_some_and(|n| n > 0)
}

#[cfg(any(windows, test))]
fn session_threads(threads: usize, use_dml: bool, masks: Option<(usize, usize)>) -> usize {
    if threads == 0 && !use_dml {
        if let Some((allowed, system)) = masks {
            let count = allowed.count_ones() as usize;
            if allowed != system && (1..=2).contains(&count) {
                return count;
            }
        }
    }
    threads
}

fn create_session(use_dml: bool, threads: usize) -> Result<Session> {
    let mut builder = Session::builder().map_err(ort_err)?;
    let threads = crate::effective_threads(threads);
    #[cfg(windows)]
    let threads = session_threads(threads, use_dml, crate::process_cpu_masks());
    if threads > 0 {
        builder = builder.with_intra_threads(threads).map_err(ort_err)?;
    }
    // DirectML requires this. On CPU, replaying the BEN2 memory pattern grows
    // the ORT arena by 4 GiB on the second frame.
    builder = builder.with_memory_pattern(false).map_err(ort_err)?;
    let dml_active = std::sync::Arc::new(AtomicBool::new(false));
    if use_dml {
        let placed = dml_active.clone();
        let log = ort_logger();
        builder = builder
            .with_parallel_execution(false)
            .map_err(ort_err)?
            .with_log_level(ort::logging::LogLevel::Verbose)
            .map_err(ort_err)?
            .with_logger(std::sync::Arc::new(move |level, category, id, location, message| {
                if is_dml_placement(location, message) {
                    placed.store(true, Ordering::Release);
                }
                log(level, category, id, location, message);
            }))
            .map_err(ort_err)?
            .with_execution_providers([ep::DirectML::default().build().error_on_failure()])
            .map_err(ort_err)?;
    }
    let session = builder
        .commit_from_memory(MODEL)
        .map_err(ort_err)
        .context(crate::msg().err_session_create)?;
    if use_dml && !dml_active.load(Ordering::Acquire) {
        bail!("DmlExecutionProvider: no confirmed node placement");
    }
    Ok(session)
}

fn session_ready(config: &Config, backend: &str, started: Instant) {
    note(
        config,
        &crate::msg()
            .session_ready
            .replacen("{}", backend, 1)
            .replacen("{}", model_name(), 1)
            .replacen("{}", &format!("{:.1}", started.elapsed().as_secs_f64()), 1),
    );
}

// Only the worker holding SESSION reports the active inference stage. The
// outer progress bar counts completed files separately, including in batches.
fn note(config: &Config, text: &str) {
    if let Some((bar, _)) = &config.cut_progress {
        bar.println(text);
    } else {
        eprintln!("{text}");
    }
}

fn stage(config: &Config, text: &str) {
    if let Some((bar, current)) = &config.cut_progress {
        let total = bar.length().unwrap_or(1);
        bar.set_message(format!("{} {current}/{total} · {text}", crate::msg().cut_photo));
    } else {
        eprintln!("  {text}");
    }
}

pub(crate) fn saving(config: &Config) {
    // In a batch another worker may already be running inference on the next photo.
    if let Some((bar, _)) = &config.cut_progress {
        if bar.length() != Some(1) {
            return;
        }
    }
    let format = config.format.extension().to_ascii_uppercase();
    stage(config, &crate::msg().progress_save.replacen("{}", &format, 1));
}

fn region(config: &Config, is_dml: bool, label: &str, current: usize, total: usize) {
    let device = if is_dml { "GPU" } else { "CPU" };
    if config.cut_progress.is_some() {
        stage(config, &format!("{device} · {label} {current}/{total}"));
    } else if current == 1 {
        // A redirected log needs just one line, even for a very large tiled image.
        stage(config, &format!("{device} · {label} (×{total})"));
    }
}

fn build_session(ep_choice: u8, threads: usize, config: &Config) -> Result<(Session, &'static str)> {
    wait_session_memory(ep_choice != EP_CPU)?;
    if ep_choice == EP_CPU {
        note(config, crate::msg().cold_start_cpu);
        stage(config, &format!("CPU · {}", crate::msg().progress_start));
        return Ok((create_session(false, threads)?, "CPU"));
    }
    note(config, crate::msg().cold_start_gpu);
    stage(config, &format!("GPU · {}", crate::msg().progress_start));
    match create_session(true, threads) {
        Ok(session) => Ok((session, "DirectML")),
        Err(err) if ep_choice == EP_DML => {
            Err(err.context(crate::msg().err_dml_requested))
        }
        Err(err) => {
            note(config, crate::msg().note_dml_fallback);
            if std::env::var_os("SEAMAESTRO_ORT_LOG").is_some() {
                eprintln!("  DirectML: {err:#}");
            }
            stage(config, &format!("CPU · {}", crate::msg().progress_start));
            wait_session_memory(false)?;
            Ok((create_session(false, threads)?, "CPU"))
        }
    }
}

fn preprocess(img: &DynamicImage) -> Result<Tensor<f32>> {
    let small = img
        .resize_exact(INPUT_SIZE as u32, INPUT_SIZE as u32, image::imageops::FilterType::Triangle)
        .to_rgb8();
    let mean = [0.485f32, 0.456, 0.406];
    let std = [0.229f32, 0.224, 0.225];
    let mut data = vec![0f32; 3 * INPUT_SIZE * INPUT_SIZE];
    let plane = INPUT_SIZE * INPUT_SIZE;
    for (x, y, pixel) in small.enumerate_pixels() {
        let index = y as usize * INPUT_SIZE + x as usize;
        for channel in 0..3 {
            let value = pixel.0[channel] as f32 / 255.0;
            data[channel * plane + index] = (value - mean[channel]) / std[channel];
        }
    }
    Tensor::from_array((vec![1usize, 3, INPUT_SIZE, INPUT_SIZE], data))
        .context(crate::msg().err_tensor_build)
}

fn infer(session: &mut Session, tensor: Tensor<f32>) -> Result<Vec<f32>> {
    crate::check_running_memory()?;
    let input_name = session
        .inputs()
        .first()
        .map(|input| input.name().to_string())
        .unwrap_or_else(|| "input".to_string());
    let outputs = session
        .run(ort::inputs![input_name.as_str() => tensor])
        .map_err(|err| {
            let detail = format!("{err:#}");
            match classify_ort_failure(err.code(), &detail) {
                Some(kind) => anyhow::Error::new(DmlFatal { kind, detail }),
                None => ort_err(err).context(crate::msg().err_infer_failed),
            }
        })?;
    let output = &outputs[0];
    let data = match output.try_extract_tensor::<f32>() {
        Ok((_, values)) => values.to_vec(),
        Err(_) => {
            let (_, values) = output
                .try_extract_tensor::<half::f16>()
                .map_err(ort_err)
                .context(crate::msg().err_model_output)?;
            values.iter().map(|value| value.to_f32()).collect()
        }
    };
    let expected = INPUT_SIZE * INPUT_SIZE;
    if data.len() != expected {
        bail!(
            "{}",
            crate::msg()
                .err_model_shape
                .replacen("{}", &data.len().to_string(), 1)
                .replacen("{}", &expected.to_string(), 1)
        );
    }
    Ok(data)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BorderMask {
    top: bool,
    bottom: bool,
    left: bool,
    right: bool,
}

impl BorderMask {
    const ALL: Self = Self {
        top: true,
        bottom: true,
        left: true,
        right: true,
    };

    fn is_empty(self) -> bool {
        !self.top && !self.bottom && !self.left && !self.right
    }
}

fn patch_border_mask(
    x: u32,
    y: u32,
    patch_w: u32,
    patch_h: u32,
    frame_w: u32,
    frame_h: u32,
) -> BorderMask {
    BorderMask {
        top: y == 0,
        bottom: y.saturating_add(patch_h) >= frame_h,
        left: x == 0,
        right: x.saturating_add(patch_w) >= frame_w,
    }
}

const BORDER_SPIKE_MAX: f32 = 0.5;

#[inline]
fn clamp_border_spike(slot: &mut f32, limit: f32) {
    if !slot.is_nan() && *slot < BORDER_SPIKE_MAX {
        *slot = slot.min(limit);
    }
}

fn suppress_outer_border_spike(
    logits: &mut [f32],
    width: usize,
    height: usize,
    borders: BorderMask,
) {
    if borders.is_empty() || width < 4 || height < 4 || logits.len() < width * height {
        return;
    }
    let w = width;
    let h = height;
    let ix_min = usize::from(borders.left);
    let ix_max = if borders.right { w - 2 } else { w - 1 };
    let iy_min = usize::from(borders.top);
    let iy_max = if borders.bottom { h - 2 } else { h - 1 };

    let row_neighbor_max = |row: usize, x: usize, data: &[f32]| -> f32 {
        let lo = (x - 1).max(ix_min);
        let hi = (x + 1).min(ix_max);
        let base = row * w;
        let mut best = f32::NEG_INFINITY;
        for nx in lo..=hi {
            best = best.max(data[base + nx]);
        }
        best
    };

    let col_neighbor_max = |col: usize, y: usize, data: &[f32]| -> f32 {
        let lo = (y - 1).max(iy_min);
        let hi = (y + 1).min(iy_max);
        let mut best = f32::NEG_INFINITY;
        for ny in lo..=hi {
            best = best.max(data[ny * w + col]);
        }
        best
    };

    if borders.top {
        for x in 1..w - 1 {
            let limit = row_neighbor_max(1, x, logits);
            clamp_border_spike(&mut logits[x], limit);
        }
    }
    if borders.bottom {
        let row = (h - 1) * w;
        for x in 1..w - 1 {
            let limit = row_neighbor_max(h - 2, x, logits);
            clamp_border_spike(&mut logits[row + x], limit);
        }
    }
    if borders.left {
        for y in 1..h - 1 {
            let limit = col_neighbor_max(1, y, logits);
            clamp_border_spike(&mut logits[y * w], limit);
        }
    }
    if borders.right {
        for y in 1..h - 1 {
            let limit = col_neighbor_max(w - 2, y, logits);
            clamp_border_spike(&mut logits[y * w + (w - 1)], limit);
        }
    }

    if borders.top && borders.left {
        let limit = logits[w + 1].max(logits[w + 2]).max(logits[2 * w + 1]);
        clamp_border_spike(&mut logits[0], limit);
    } else if borders.top {
        let limit = logits[w].max(logits[w + 1]);
        clamp_border_spike(&mut logits[0], limit);
    } else if borders.left {
        let limit = logits[1].max(logits[w + 1]);
        clamp_border_spike(&mut logits[0], limit);
    }

    if borders.top && borders.right {
        let limit = logits[w + (w - 2)]
            .max(logits[w + (w - 3)])
            .max(logits[2 * w + (w - 2)]);
        clamp_border_spike(&mut logits[w - 1], limit);
    } else if borders.top {
        let limit = logits[w + (w - 1)].max(logits[w + (w - 2)]);
        clamp_border_spike(&mut logits[w - 1], limit);
    } else if borders.right {
        let limit = logits[w - 2].max(logits[w + (w - 2)]);
        clamp_border_spike(&mut logits[w - 1], limit);
    }

    let bl = (h - 1) * w;
    if borders.bottom && borders.left {
        let limit = logits[(h - 2) * w + 1]
            .max(logits[(h - 2) * w + 2])
            .max(logits[(h - 3) * w + 1]);
        clamp_border_spike(&mut logits[bl], limit);
    } else if borders.bottom {
        let limit = logits[(h - 2) * w].max(logits[(h - 2) * w + 1]);
        clamp_border_spike(&mut logits[bl], limit);
    } else if borders.left {
        let limit = logits[bl + 1].max(logits[(h - 2) * w + 1]);
        clamp_border_spike(&mut logits[bl], limit);
    }

    let br = bl + (w - 1);
    if borders.bottom && borders.right {
        let limit = logits[(h - 2) * w + (w - 2)]
            .max(logits[(h - 2) * w + (w - 3)])
            .max(logits[(h - 3) * w + (w - 2)]);
        clamp_border_spike(&mut logits[br], limit);
    } else if borders.bottom {
        let limit = logits[(h - 2) * w + (w - 1)].max(logits[(h - 2) * w + (w - 2)]);
        clamp_border_spike(&mut logits[br], limit);
    } else if borders.right {
        let limit = logits[bl + (w - 2)].max(logits[(h - 2) * w + (w - 2)]);
        clamp_border_spike(&mut logits[br], limit);
    }
}

fn resize_logits(logits: &[f32], width: u32, height: u32) -> Vec<f32> {
    if width == INPUT_SIZE as u32 && height == INPUT_SIZE as u32 {
        return logits.to_vec();
    }
    let source = image::ImageBuffer::<image::Luma<f32>, Vec<f32>>::from_raw(
        INPUT_SIZE as u32,
        INPUT_SIZE as u32,
        logits.to_vec(),
    )
    .expect("logits size mismatch");
    let resized =
        image::imageops::resize(&source, width, height, image::imageops::FilterType::Triangle);
    resized.into_raw()
}

fn post_alpha(values: Vec<f32>) -> Vec<f32> {
    let mut alpha = values;
    if std::env::var("SEAMAESTRO_CUT_ALPHA_PROBE").is_ok() {
        let mut low = f32::INFINITY;
        let mut high = f32::NEG_INFINITY;
        for value in alpha.iter() {
            low = low.min(*value);
            high = high.max(*value);
        }
        eprintln!("  alpha raw range: low={low:.6} high={high:.6}");
    }
    for value in alpha.iter_mut() {
        *value = if value.is_nan() {
            0.0
        } else {
            value.clamp(0.0, 1.0)
        };
    }
    alpha
}

fn tile_origins(width: u32, height: u32, tile: u32, overlap: u32) -> Vec<(u32, u32)> {
    let step = tile - overlap;
    let last_x = width.saturating_sub(tile);
    let last_y = height.saturating_sub(tile);
    let mut xs = Vec::new();
    let mut x = 0u32;
    while x < last_x {
        xs.push(x);
        x += step;
    }
    xs.push(last_x);
    let mut ys = Vec::new();
    let mut y = 0u32;
    while y < last_y {
        ys.push(y);
        y += step;
    }
    ys.push(last_y);
    let mut origins = Vec::with_capacity(xs.len() * ys.len());
    for y in ys {
        for x in &xs {
            origins.push((*x, y));
        }
    }
    origins
}

fn apply_ramp(slot: &mut f32, ramp: f32) {
    if ramp < *slot {
        *slot = ramp;
    }
}

fn tile_weight(width: usize, height: usize, overlap: usize) -> Vec<f32> {
    let mut rows = vec![1f32; height];
    let mut columns = vec![1f32; width];
    if overlap > 0 && overlap * 2 < width.min(height) {
        for index in 0..overlap {
            let ramp = 0.08 + 0.92 * index as f32 / (overlap - 1).max(1) as f32;
            apply_ramp(&mut rows[index], ramp);
            apply_ramp(&mut rows[height - 1 - index], ramp);
            apply_ramp(&mut columns[index], ramp);
            apply_ramp(&mut columns[width - 1 - index], ramp);
        }
    }
    let mut weights = vec![1f32; width * height];
    for y in 0..height {
        for x in 0..width {
            weights[y * width + x] = rows[y] * columns[x];
        }
    }
    weights
}

const EDGE_REFINE_LOW: f32 = 0.03;
const EDGE_REFINE_HIGH: f32 = 0.97;
const EDGE_REFINE_MAX_TILES: usize = 48;
const EDGE_REFINE_MAX_TILES_CPU: usize = 12;
const EDGE_REFINE_SCALES: [u32; 3] = [1, 2, 4];

fn edge_tiles(
    coarse: &[f32],
    width: u32,
    height: u32,
    tile: u32,
    overlap: u32,
) -> Vec<(u32, u32, usize)> {
    let small = INPUT_SIZE;
    let mut picked: Vec<(u32, u32, usize)> = Vec::new();
    for (x, y) in tile_origins(width, height, tile, overlap) {
        let inner_x = if x == 0 { 0 } else { x + overlap / 2 };
        let inner_y = if y == 0 { 0 } else { y + overlap / 2 };
        let right = (x + tile).min(width);
        let bottom = (y + tile).min(height);
        let inner_right = if right >= width {
            width
        } else {
            right.saturating_sub(overlap / 2)
        };
        let inner_bottom = if bottom >= height {
            height
        } else {
            bottom.saturating_sub(overlap / 2)
        };
        let inner_w = inner_right.saturating_sub(inner_x).max(1);
        let inner_h = inner_bottom.saturating_sub(inner_y).max(1);
        let sx0 = (inner_x as usize * small) / width.max(1) as usize;
        let sx1 = (((inner_x + inner_w) as usize * small) / width.max(1) as usize).clamp(sx0 + 1, small);
        let sy0 = (inner_y as usize * small) / height.max(1) as usize;
        let sy1 = (((inner_y + inner_h) as usize * small) / height.max(1) as usize).clamp(sy0 + 1, small);
        let mut edge = 0usize;
        for row in sy0..sy1 {
            for column in sx0..sx1 {
                let value = coarse[row * small + column];
                if value > EDGE_REFINE_LOW && value < EDGE_REFINE_HIGH {
                    edge += 1;
                }
            }
        }
        if edge > 0 {
            picked.push((x, y, edge));
        }
    }
    picked.sort_by_key(|item| std::cmp::Reverse(item.2));
    picked
}

fn grid_extreme(src: &[f32], size: usize, radius: isize, want_min: bool) -> Vec<f32> {
    let mut out = vec![0f32; src.len()];
    let last = size as isize - 1;
    for y in 0..size {
        for x in 0..size {
            let mut best = if want_min { f32::MAX } else { f32::MIN };
            for dy in -radius..=radius {
                let yy = (y as isize + dy).clamp(0, last) as usize;
                for dx in -radius..=radius {
                    let xx = (x as isize + dx).clamp(0, last) as usize;
                    let value = src[yy * size + xx];
                    best = if want_min { best.min(value) } else { best.max(value) };
                }
            }
            out[y * size + x] = best;
        }
    }
    out
}

enum RefinePlan {
    Empty,
    Scaled(u32, Vec<(u32, u32, usize)>),
    Capped,
}

fn refine_plan(coarse: &[f32], width: u32, height: u32, cap: usize) -> RefinePlan {
    for scale in EDGE_REFINE_SCALES {
        let tile = INPUT_SIZE as u32 * scale;
        let overlap = TILE_OVERLAP * scale;
        let picked = edge_tiles(coarse, width, height, tile, overlap);
        if picked.is_empty() {
            return RefinePlan::Empty;
        }
        if picked.len() <= cap {
            return RefinePlan::Scaled(scale, picked);
        }
    }
    RefinePlan::Capped
}

const GUARD_SOLID_DEEP_LOW: f32 = 0.85;
const GUARD_SOLID_DEEP_HIGH: f32 = 0.90;
const GUARD_SOLID_NEAR_LOW: f32 = 0.75;
const GUARD_SOLID_NEAR_HIGH: f32 = 0.85;
const GUARD_SOLID_FG_LOW: f32 = 0.15;
const GUARD_SOLID_FG_HIGH: f32 = 0.35;
const GUARD_BG_HIGH: f32 = 0.04;
const GUARD_BG_LOW: f32 = 0.02;
const BG_MICRO_NOISE_CMAX: f32 = 0.02;
const BG_MICRO_NOISE_MAX_U8: u8 = 5;

const BG_HAZE_SOLID_CORE_U8: u8 = 200;
const BG_HAZE_DIST_CAP: u8 = 16;
const BG_HAZE_FLAT_MAX_ALPHA_U8: u8 = 199;
const BG_HAZE_FLAT_MIN_DIST: u8 = 2;
const BG_HAZE_FLAT_SEED_GRAD: u8 = 2;
const BG_HAZE_FLAT_MAX_GRAD: u8 = 3;
const BG_HAZE_FLAT_COLOR_TOL: u8 = 4;
const BG_HAZE_LOW_MAX_ALPHA_U8: u8 = 45;
const BG_HAZE_LOW_MIN_DIST: u8 = 6;
const BG_HAZE_LOW_SEED_GRAD: u8 = 4;
const BG_HAZE_LOW_MAX_GRAD: u8 = 4;
const BG_HAZE_LOW_COLOR_TOL: u8 = 6;

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if x.is_nan() {
        return 0.0;
    }
    let span = edge1 - edge0;
    if span.abs() <= f32::EPSILON {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / span).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn bilinear_coord(index: usize, dst_len: usize, src_len: usize) -> (usize, usize, f32) {
    let max_coord = (src_len - 1) as f32;
    let g = ((index as f32 + 0.5) * src_len as f32 / dst_len as f32 - 0.5).clamp(0.0, max_coord);
    let i0 = g.floor() as usize;
    let i1 = (i0 + 1).min(src_len - 1);
    (i0, i1, g - i0 as f32)
}

fn precompute_bilinear_axis(dst_len: usize, src_len: usize) -> Vec<(usize, usize, f32)> {
    (0..dst_len)
        .map(|index| bilinear_coord(index, dst_len, src_len))
        .collect()
}

#[inline]
fn bilinear_from_rows(
    grid: &[f32],
    row0: usize,
    row1: usize,
    x0: usize,
    x1: usize,
    fx: f32,
    fy: f32,
) -> f32 {
    let v00 = grid[row0 + x0];
    let v10 = grid[row0 + x1];
    let v01 = grid[row1 + x0];
    let v11 = grid[row1 + x1];
    let top = v00 + (v10 - v00) * fx;
    let bot = v01 + (v11 - v01) * fx;
    top + (bot - top) * fy
}

#[cfg(test)]
fn sample_grid_bilinear(
    grid: &[f32],
    grid_size: usize,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
) -> f32 {
    debug_assert!(grid_size > 0 && width > 0 && height > 0 && grid.len() >= grid_size * grid_size);
    let (x0, x1, fx) = bilinear_coord(x, width, grid_size);
    let (y0, y1, fy) = bilinear_coord(y, height, grid_size);
    bilinear_from_rows(grid, y0 * grid_size, y1 * grid_size, x0, x1, fx, fy)
}

#[inline]
fn apply_smooth_guard(base: f32, blended: f32, cmin_deep: f32, cmin_near: f32, cmax: f32) -> f32 {
    let deep_solid_w = smoothstep(GUARD_SOLID_DEEP_LOW, GUARD_SOLID_DEEP_HIGH, cmin_deep);
    let near_solid_w = smoothstep(GUARD_SOLID_NEAR_LOW, GUARD_SOLID_NEAR_HIGH, cmin_near)
        * smoothstep(GUARD_SOLID_FG_LOW, GUARD_SOLID_FG_HIGH, blended);
    let solid_w = deep_solid_w.max(near_solid_w);
    let bg_w = smoothstep(GUARD_BG_HIGH, GUARD_BG_LOW, cmax);
    let solid_protected = blended + (blended.max(base) - blended) * solid_w;
    solid_protected + (solid_protected.min(base) - solid_protected) * bg_w
}

fn suppress_bg_micro_noise(
    alpha: &mut [f32],
    coarse_max: &[f32],
    grid_size: usize,
    width: usize,
    height: usize,
) {
    if width == 0 || height == 0 || grid_size == 0 || coarse_max.len() < grid_size * grid_size {
        return;
    }
    let len = alpha.len().min(width * height);
    let x_samples = precompute_bilinear_axis(width, grid_size);
    for y in 0..height {
        let row_start = y * width;
        if row_start >= len {
            break;
        }
        let row_end = (row_start + width).min(len);
        let (y0, y1, fy) = bilinear_coord(y, height, grid_size);
        let g_row0 = y0 * grid_size;
        let g_row1 = y1 * grid_size;
        for (x, slot) in alpha[row_start..row_end].iter_mut().enumerate() {
            let clamped = if slot.is_nan() {
                0.0
            } else {
                slot.clamp(0.0, 1.0)
            };
            if clamped > 0.0 && (clamped * 255.0).round() as u8 <= BG_MICRO_NOISE_MAX_U8 {
                let (x0, x1, fx) = x_samples[x];
                let cmax = bilinear_from_rows(coarse_max, g_row0, g_row1, x0, x1, fx, fy);
                *slot = if cmax <= BG_MICRO_NOISE_CMAX {
                    0.0
                } else {
                    clamped
                };
            } else {
                *slot = clamped;
            }
        }
    }
}

#[inline]
fn alpha_to_u8(value: f32) -> u8 {
    if value.is_nan() {
        0
    } else {
        (value.clamp(0.0, 1.0) * 255.0).round() as u8
    }
}

/// Exact 2-pass Chebyshev (L-infinity) distance transform to pixels with `alpha >= solid_u8`,
/// capped at `cap`. Uses 1 byte per pixel.
fn solid_chebyshev_distance(
    alpha: &[f32],
    width: usize,
    height: usize,
    solid_u8: u8,
    cap: u8,
) -> Vec<u8> {
    let pixels = width * height;
    let mut dist = vec![cap; pixels];
    for (slot, &a) in dist.iter_mut().zip(alpha.iter().take(pixels)) {
        if alpha_to_u8(a) >= solid_u8 {
            *slot = 0;
        }
    }
    // Forward pass (top-to-bottom): downward/diagonal steps + bidirectional row propagation.
    for y in 0..height {
        let row = y * width;
        if y > 0 {
            let prev = (y - 1) * width;
            for x in 0..width {
                let mut best = dist[row + x];
                best = best.min(dist[prev + x].saturating_add(1));
                if x > 0 {
                    best = best.min(dist[prev + x - 1].saturating_add(1));
                    best = best.min(dist[row + x - 1].saturating_add(1));
                }
                if x + 1 < width {
                    best = best.min(dist[prev + x + 1].saturating_add(1));
                }
                dist[row + x] = best.min(cap);
            }
        } else {
            for x in 1..width {
                let cand = dist[row + x - 1].saturating_add(1).min(cap);
                if cand < dist[row + x] {
                    dist[row + x] = cand;
                }
            }
        }
        for x in (0..width.saturating_sub(1)).rev() {
            let cand = dist[row + x + 1].saturating_add(1).min(cap);
            if cand < dist[row + x] {
                dist[row + x] = cand;
            }
        }
    }
    // Backward pass (bottom-to-top): upward/diagonal steps + bidirectional row propagation.
    for y in (0..height).rev() {
        let row = y * width;
        if y + 1 < height {
            let next = (y + 1) * width;
            for x in (0..width).rev() {
                let mut best = dist[row + x];
                best = best.min(dist[next + x].saturating_add(1));
                if x + 1 < width {
                    best = best.min(dist[next + x + 1].saturating_add(1));
                    best = best.min(dist[row + x + 1].saturating_add(1));
                }
                if x > 0 {
                    best = best.min(dist[next + x - 1].saturating_add(1));
                }
                dist[row + x] = best.min(cap);
            }
        } else {
            for x in (0..width.saturating_sub(1)).rev() {
                let cand = dist[row + x + 1].saturating_add(1).min(cap);
                if cand < dist[row + x] {
                    dist[row + x] = cand;
                }
            }
        }
        for x in 1..width {
            let cand = dist[row + x - 1].saturating_add(1).min(cap);
            if cand < dist[row + x] {
                dist[row + x] = cand;
            }
        }
    }
    dist
}

#[inline]
fn pixel_rgb(raw_rgb: &[u8], idx: usize) -> [u8; 3] {
    let o = idx * 3;
    [raw_rgb[o], raw_rgb[o + 1], raw_rgb[o + 2]]
}

#[inline]
fn rgb_within(a: [u8; 3], b: [u8; 3], tol: u8) -> bool {
    a[0].abs_diff(b[0]) <= tol && a[1].abs_diff(b[1]) <= tol && a[2].abs_diff(b[2]) <= tol
}

#[inline]
fn rgb_range3(raw_rgb: &[u8], width: usize, height: usize, x: usize, y: usize) -> u8 {
    let y0 = y.saturating_sub(1);
    let y1 = (y + 1).min(height - 1);
    let x0 = x.saturating_sub(1);
    let x1 = (x + 1).min(width - 1);
    let mut r_min = 255u8;
    let mut g_min = 255u8;
    let mut b_min = 255u8;
    let mut r_max = 0u8;
    let mut g_max = 0u8;
    let mut b_max = 0u8;
    for ny in y0..=y1 {
        let row = ny * width;
        for nx in x0..=x1 {
            let o = (row + nx) * 3;
            let r = raw_rgb[o];
            let g = raw_rgb[o + 1];
            let b = raw_rgb[o + 2];
            r_min = r_min.min(r);
            g_min = g_min.min(g);
            b_min = b_min.min(b);
            r_max = r_max.max(r);
            g_max = g_max.max(g);
            b_max = b_max.max(b);
        }
    }
    (r_max - r_min).max(g_max - g_min).max(b_max - b_min)
}

#[derive(Clone, Copy)]
struct HazeFloodParams {
    max_alpha_u8: u8,
    min_solid_dist: u8,
    seed_max_grad: u8,
    max_grad: u8,
    color_tol: u8,
}

#[allow(clippy::too_many_arguments)]
fn flood_suppress_bg_haze_pass(
    alpha: &mut [f32],
    raw_rgb: &[u8],
    dist: &[u8],
    width: usize,
    height: usize,
    params: HazeFloodParams,
    visited: &mut [u8],
    stack: &mut Vec<usize>,
) {
    visited.fill(0);
    let is_candidate = |alpha: &[f32], visited: &[u8], idx: usize| -> bool {
        if visited[idx] != 0 || dist[idx] < params.min_solid_dist {
            return false;
        }
        let a = alpha_to_u8(alpha[idx]);
        a >= 1 && a <= params.max_alpha_u8
    };

    for y in 0..height {
        let row = y * width;
        for x in 0..width {
            let idx = row + x;
            if alpha_to_u8(alpha[idx]) != 0 {
                continue;
            }
            // Fast pre-check: skip 3x3 gradient computation unless a 4-neighbor is an unvisited haze candidate.
            let has_neighbor = (x > 0 && is_candidate(alpha, visited, idx - 1))
                || (x + 1 < width && is_candidate(alpha, visited, idx + 1))
                || (y > 0 && is_candidate(alpha, visited, idx - width))
                || (y + 1 < height && is_candidate(alpha, visited, idx + width));
            if !has_neighbor {
                continue;
            }
            if rgb_range3(raw_rgb, width, height, x, y) > params.seed_max_grad {
                continue;
            }
            let seed_rgb = pixel_rgb(raw_rgb, idx);
            stack.clear();
            let neighbors = [
                (x > 0).then(|| (x - 1, y)),
                (x + 1 < width).then(|| (x + 1, y)),
                (y > 0).then(|| (x, y - 1)),
                (y + 1 < height).then(|| (x, y + 1)),
            ];
            for (nx, ny) in neighbors.into_iter().flatten() {
                let nidx = ny * width + nx;
                if is_candidate(alpha, visited, nidx)
                    && rgb_within(pixel_rgb(raw_rgb, nidx), seed_rgb, params.color_tol)
                    && rgb_range3(raw_rgb, width, height, nx, ny) <= params.max_grad
                {
                    visited[nidx] = 1;
                    stack.push(nidx);
                }
            }
            while let Some(cur) = stack.pop() {
                alpha[cur] = 0.0;
                let cx = cur % width;
                let cy = cur / width;
                let next_neighbors = [
                    (cx > 0).then(|| (cx - 1, cy)),
                    (cx + 1 < width).then(|| (cx + 1, cy)),
                    (cy > 0).then(|| (cx, cy - 1)),
                    (cy + 1 < height).then(|| (cx, cy + 1)),
                ];
                for (nx, ny) in next_neighbors.into_iter().flatten() {
                    let nidx = ny * width + nx;
                    if is_candidate(alpha, visited, nidx)
                        && rgb_within(pixel_rgb(raw_rgb, nidx), seed_rgb, params.color_tol)
                        && rgb_range3(raw_rgb, width, height, nx, ny) <= params.max_grad
                    {
                        visited[nidx] = 1;
                        stack.push(nidx);
                    }
                }
            }
        }
    }
}

/// Hardware-independent spatial-color background haze suppressor.
///
/// Must run strictly before `apply_de_fringe` so de-fringe does not bleed foreground colors
/// into flat background fog produced by FP16 GPU drift.
///
/// Propagates from confirmed zero-alpha background pixels through spatially connected,
/// low-RGB-gradient, background-color-matched regions kept away from the solid core (`alpha >= 200`):
/// - Pass 1 removes uniform flat-backdrop fog (`alpha <= 199`, `dist >= 2`, `grad3 <= 3`, `|dRGB| <= 4`).
/// - Pass 2 removes gentler low-gradient background haze (`alpha in 1..=45`, `dist >= 6`, `grad3 <= 4`, `|dRGB| <= 6`).
fn suppress_bg_haze(alpha: &mut [f32], rgb: &image::RgbImage) {
    let (width, height) = (rgb.width() as usize, rgb.height() as usize);
    let pixels = width.saturating_mul(height);
    if width < 3 || height < 3 || alpha.len() < pixels {
        return;
    }
    let mut has_zero = false;
    let mut has_semi = false;
    for &a in alpha.iter().take(pixels) {
        let u = alpha_to_u8(a);
        if u == 0 {
            has_zero = true;
        } else if u < BG_HAZE_SOLID_CORE_U8 {
            has_semi = true;
        }
        if has_zero && has_semi {
            break;
        }
    }
    if !has_zero || !has_semi {
        return;
    }

    let raw_rgb = rgb.as_raw();
    let dist = solid_chebyshev_distance(alpha, width, height, BG_HAZE_SOLID_CORE_U8, BG_HAZE_DIST_CAP);
    let mut visited = vec![0u8; pixels];
    let mut stack: Vec<usize> = Vec::new();

    // Pass 1: flat uniform backdrop fog (eliminates strong FP16 DirectML fog on studio backdrops).
    flood_suppress_bg_haze_pass(
        alpha,
        raw_rgb,
        &dist,
        width,
        height,
        HazeFloodParams {
            max_alpha_u8: BG_HAZE_FLAT_MAX_ALPHA_U8,
            min_solid_dist: BG_HAZE_FLAT_MIN_DIST,
            seed_max_grad: BG_HAZE_FLAT_SEED_GRAD,
            max_grad: BG_HAZE_FLAT_MAX_GRAD,
            color_tol: BG_HAZE_FLAT_COLOR_TOL,
        },
        &mut visited,
        &mut stack,
    );

    // Pass 2: low-gradient background haze (alpha in 1..=45) safely away from solid edges and fur/hair.
    flood_suppress_bg_haze_pass(
        alpha,
        raw_rgb,
        &dist,
        width,
        height,
        HazeFloodParams {
            max_alpha_u8: BG_HAZE_LOW_MAX_ALPHA_U8,
            min_solid_dist: BG_HAZE_LOW_MIN_DIST,
            seed_max_grad: BG_HAZE_LOW_SEED_GRAD,
            max_grad: BG_HAZE_LOW_MAX_GRAD,
            color_tol: BG_HAZE_LOW_COLOR_TOL,
        },
        &mut visited,
        &mut stack,
    );
}

#[allow(clippy::too_many_arguments)]
fn refine_edge_logits(
    session: &mut Session,
    img: &DynamicImage,
    coarse: &[f32],
    coarse_max: &[f32],
    full: &mut [f32],
    width: u32,
    height: u32,
    cap: usize,
    is_dml: bool,
    config: &Config,
) -> Result<(usize, u32)> {
    let (scale, picked) = match refine_plan(coarse, width, height, cap) {
        RefinePlan::Empty => return Ok((0, 1)),
        RefinePlan::Capped => {
            let reason = if is_dml {
                crate::msg().note_refine_skip_dml
            } else {
                crate::msg().note_refine_skip_cpu
            };
            note(config, reason);
            return Ok((0, 1));
        }
        RefinePlan::Scaled(scale, picked) => (scale, picked),
    };
    if cpu_refine_note_once(is_dml) {
        note(config, crate::msg().note_cpu_refine_slow);
    }
    if scale > 1 {
        note(
            config,
            &crate::msg()
                .note_refine_scaled
                .replacen("{}", &scale.to_string(), 1)
                .replacen("{}", &picked.len().to_string(), 1)
                .replacen("{}", &cap.to_string(), 1)
        );
    }
    let w = width as usize;
    let h = height as usize;
    let overlap = (TILE_OVERLAP * scale) as usize;
    let guard_grid =
        coarse.len() == INPUT_SIZE * INPUT_SIZE && coarse_max.len() == INPUT_SIZE * INPUT_SIZE;
    let (coarse_min_deep, coarse_min_near) = if guard_grid {
        (
            grid_extreme(coarse, INPUT_SIZE, 2, true),
            grid_extreme(coarse, INPUT_SIZE, 1, true),
        )
    } else {
        (Vec::new(), Vec::new())
    };
    let mut value = vec![0f32; full.len()];
    let mut weight_total = vec![0f32; full.len()];
    let patch_side = INPUT_SIZE as u32 * scale;
    for (i, (x, y, _)) in picked.iter().enumerate() {
        region(config, is_dml, crate::msg().progress_edges, i + 1, picked.len());
        let patch_width = patch_side.min(width - x);
        let patch_height = patch_side.min(height - y);
        let patch = img.crop_imm(*x, *y, patch_width, patch_height);
        let mut logits = infer(session, preprocess(&patch)?)?;
        suppress_outer_border_spike(
            &mut logits,
            INPUT_SIZE,
            INPUT_SIZE,
            patch_border_mask(*x, *y, patch_width, patch_height, width, height),
        );
        let small = resize_logits(&logits, patch_width, patch_height);
        let weights = tile_weight(patch_width as usize, patch_height as usize, overlap);
        let (pw, ph) = (patch_width as usize, patch_height as usize);
        for row in 0..ph {
            let source = row * pw;
            let target = (*y as usize + row) * w + *x as usize;
            for column in 0..pw {
                let weight = weights[source + column];
                value[target + column] += small[source + column] * weight;
                weight_total[target + column] += weight;
            }
        }
    }
    if !guard_grid {
        for (index, slot) in full.iter_mut().enumerate() {
            let total = weight_total[index];
            if total <= 1e-6 {
                continue;
            }
            let refined = value[index] / total;
            let blend = total.min(1.0);
            *slot = *slot * (1.0 - blend) + refined * blend;
        }
    } else {
        let x_samples = precompute_bilinear_axis(w, INPUT_SIZE);
        for row in 0..h {
            let (y0, y1, fy) = bilinear_coord(row, h, INPUT_SIZE);
            let g_row0 = y0 * INPUT_SIZE;
            let g_row1 = y1 * INPUT_SIZE;
            let row_offset = row * w;
            for (column, &(x0, x1, fx)) in x_samples.iter().enumerate() {
                let index = row_offset + column;
                let total = weight_total[index];
                if total <= 1e-6 {
                    continue;
                }
                let base = full[index];
                let refined = value[index] / total;
                let blend = total.min(1.0);
                let blended = base * (1.0 - blend) + refined * blend;
                let cmin_deep =
                    bilinear_from_rows(&coarse_min_deep, g_row0, g_row1, x0, x1, fx, fy);
                let cmin_near =
                    bilinear_from_rows(&coarse_min_near, g_row0, g_row1, x0, x1, fx, fy);
                let cmax = bilinear_from_rows(coarse_max, g_row0, g_row1, x0, x1, fx, fy);
                full[index] = apply_smooth_guard(base, blended, cmin_deep, cmin_near, cmax);
            }
        }
    }
    Ok((picked.len(), scale))
}

struct FrameLogits {
    logits: Vec<f32>,
    coarse_max: Option<Vec<f32>>,
    tiles: usize,
    patch_px: u32,
    overlap_px: u32,
}

fn frame_logits(
    session: &mut Session,
    img: &DynamicImage,
    cap: usize,
    is_dml: bool,
    config: &Config,
    retry: bool,
) -> Result<FrameLogits> {
    let width = img.width();
    let height = img.height();
    let tile = INPUT_SIZE as u32;
    if !config.tile || (width <= tile && height <= tile) {
        let device = if is_dml { "GPU" } else { "CPU" };
        let task = if retry { crate::msg().progress_retry } else { crate::msg().progress_mask };
        stage(config, &format!("{device} · {task}"));
        let t_infer = std::time::Instant::now();
        let mut logits = infer(session, preprocess(img)?)?;
        suppress_outer_border_spike(&mut logits, INPUT_SIZE, INPUT_SIZE, BorderMask::ALL);
        let mut combined = resize_logits(&logits, width, height);
        let infer_secs = t_infer.elapsed();
        let t_refine = std::time::Instant::now();
        let coarse = post_alpha(logits);
        let coarse_max = grid_extreme(&coarse, INPUT_SIZE, 1, false);
        let (refined, scale) = if (width > tile || height > tile) && !config.no_refine {
            refine_edge_logits(
                session,
                img,
                &coarse,
                &coarse_max,
                &mut combined,
                width,
                height,
                cap,
                is_dml,
                config,
            )?
        } else {
            (0, 1)
        };
        if config.profile {
            eprintln!(
                "  ⏱ cut infer {:.2} s | refine {:.2} s",
                infer_secs.as_secs_f64(),
                t_refine.elapsed().as_secs_f64()
            );
        }
        return Ok(FrameLogits {
            logits: combined,
            coarse_max: Some(coarse_max),
            tiles: 1 + refined,
            patch_px: tile * scale,
            overlap_px: TILE_OVERLAP * scale,
        });
    }
    let (w, h) = (width as usize, height as usize);
    let overlap = TILE_OVERLAP as usize;
    let t_tile = std::time::Instant::now();
    let mut combined = vec![0f32; w * h];
    let mut total = vec![0f32; w * h];
    let mut count = 0usize;
    let origins = tile_origins(width, height, tile, TILE_OVERLAP);
    let regions = origins.len();
    for (x, y) in origins {
        region(config, is_dml, crate::msg().progress_tiles, count + 1, regions);
        let patch_width = tile.min(width - x);
        let patch_height = tile.min(height - y);
        let patch = img.crop_imm(x, y, patch_width, patch_height);
        let mut logits = infer(session, preprocess(&patch)?)?;
        suppress_outer_border_spike(
            &mut logits,
            INPUT_SIZE,
            INPUT_SIZE,
            patch_border_mask(x, y, patch_width, patch_height, width, height),
        );
        let small = resize_logits(&logits, patch_width, patch_height);
        let weights = tile_weight(patch_width as usize, patch_height as usize, overlap);
        let (pw, ph) = (patch_width as usize, patch_height as usize);
        for row in 0..ph {
            let source = row * pw;
            let target = (y as usize + row) * w + x as usize;
            for column in 0..pw {
                let weight = weights[source + column];
                combined[target + column] += small[source + column] * weight;
                total[target + column] += weight;
            }
        }
        count += 1;
    }
    for index in 0..combined.len() {
        combined[index] /= total[index].max(1e-6);
    }
    if config.profile {
        eprintln!(
            "  ⏱ cut tiled {:.2} s ({} tiles)",
            t_tile.elapsed().as_secs_f64(),
            count
        );
    }
    Ok(FrameLogits {
        logits: combined,
        coarse_max: None,
        tiles: count,
        patch_px: tile,
        overlap_px: TILE_OVERLAP,
    })
}

struct BlurScratch {
    tmp: Vec<f32>,
    fg: Vec<f32>,
    bg: Vec<f32>,
}

impl BlurScratch {
    fn new() -> Self {
        Self {
            tmp: Vec::new(),
            fg: Vec::new(),
            bg: Vec::new(),
        }
    }
}

const EL_CHUNK: usize = 1 << 15;

/// Horizontal clipped-window mean of one row (running sum in f64: exact to far below 1 LSB).
fn blur_row_h(src: &[f32], dst: &mut [f32], r: usize) {
    let w = src.len();
    let mut sum = 0f64;
    for v in &src[..(r + 1).min(w)] {
        sum += *v as f64;
    }
    for x in 0..w {
        let x0 = x.saturating_sub(r);
        let x1 = (x + r + 1).min(w);
        dst[x] = (sum / (x1 - x0) as f64) as f32;
        if x + r + 1 < w {
            sum += src[x + r + 1] as f64;
        }
        if x >= r {
            sum -= src[x - r] as f64;
        }
    }
}

/// Separable clipped box blur (same result as the former f64 summed-area table): a row-wise running
/// sum horizontally, then a cache-friendly row-wise running sum vertically, both parallel via rayon.
fn box_blur_into(
    src: &[f32],
    width: usize,
    height: usize,
    radius: usize,
    scratch: &mut BlurScratch,
    out: &mut [f32],
) {
    use rayon::prelude::*;
    let pixels = width * height;
    if radius <= 1 {
        out[..pixels].copy_from_slice(&src[..pixels]);
        return;
    }
    let r = radius / 2;
    if scratch.tmp.len() < pixels {
        scratch.tmp.resize(pixels, 0.0);
    }
    let tmp = &mut scratch.tmp[..pixels];
    tmp.par_chunks_mut(width)
        .zip(src[..pixels].par_chunks(width))
        .for_each(|(dst, s)| blur_row_h(s, dst, r));
    let tmp: &[f32] = tmp;
    let threads = rayon::current_num_threads().max(1);
    let strip = height.div_ceil(threads * 2).max(2 * r + 1).max(16);
    out[..pixels]
        .par_chunks_mut(strip * width)
        .enumerate()
        .for_each_init(
            || vec![0f64; width],
            |acc, (si, orows)| {
                let y_start = si * strip;
                let rows = orows.len() / width;
                acc.iter_mut().for_each(|a| *a = 0.0);
                let w0 = y_start.saturating_sub(r);
                let w1 = (y_start + r + 1).min(height);
                for yy in w0..w1 {
                    for (a, v) in acc.iter_mut().zip(&tmp[yy * width..(yy + 1) * width]) {
                        *a += *v as f64;
                    }
                }
                for k in 0..rows {
                    let y = y_start + k;
                    let y0 = y.saturating_sub(r);
                    let y1 = (y + r + 1).min(height);
                    let inv = 1.0 / (y1 - y0) as f64;
                    for (o, a) in orows[k * width..(k + 1) * width].iter_mut().zip(acc.iter()) {
                        *o = (*a * inv) as f32;
                    }
                    if y + r + 1 < height {
                        for (a, v) in acc
                            .iter_mut()
                            .zip(&tmp[(y + r + 1) * width..(y + r + 2) * width])
                        {
                            *a += *v as f64;
                        }
                    }
                    if y >= r {
                        for (a, v) in acc.iter_mut().zip(&tmp[(y - r) * width..(y - r + 1) * width]) {
                            *a -= *v as f64;
                        }
                    }
                }
            },
        );
}

#[allow(clippy::too_many_arguments)]
fn fb_estimate(
    image: &[f32],
    foreground: &[f32],
    background: &[f32],
    alpha: &[f32],
    blurred_alpha: &[f32],
    width: usize,
    height: usize,
    radius: usize,
    scratch: &mut BlurScratch,
) -> (Vec<f32>, Vec<f32>) {
    use rayon::prelude::*;
    let pixels = width * height;
    let mut refined = vec![0f32; pixels];
    let mut background_scaled = vec![0f32; pixels];
    refined
        .par_chunks_mut(EL_CHUNK)
        .zip(background_scaled.par_chunks_mut(EL_CHUNK))
        .enumerate()
        .for_each(|(ci, (rf, bs))| {
            let o = ci * EL_CHUNK;
            for i in 0..rf.len() {
                let a = alpha[o + i];
                rf[i] = foreground[o + i] * a;
                bs[i] = background[o + i] * (1.0 - a);
            }
        });
    // Reusable work buffers: no per-call full-frame allocation for the two blur outputs.
    let mut blurred_foreground = std::mem::take(&mut scratch.fg);
    let mut blurred_background = std::mem::take(&mut scratch.bg);
    blurred_foreground.resize(pixels, 0.0);
    blurred_background.resize(pixels, 0.0);
    box_blur_into(&refined, width, height, radius, scratch, &mut blurred_foreground);
    box_blur_into(
        &background_scaled,
        width,
        height,
        radius,
        scratch,
        &mut blurred_background,
    );
    {
        let (bf, bb) = (&blurred_foreground, &blurred_background);
        refined
            .par_chunks_mut(EL_CHUNK)
            .zip(background_scaled.par_chunks_mut(EL_CHUNK))
            .enumerate()
            .for_each(|(ci, (rf, bs))| {
                let o = ci * EL_CHUNK;
                for i in 0..rf.len() {
                    let a = alpha[o + i];
                    let ba = blurred_alpha[o + i];
                    let f_star = bf[o + i] / (ba + 1e-5);
                    let b_star = bb[o + i] / ((1.0 - ba) + 1e-5);
                    bs[i] = b_star;
                    rf[i] = f_star + a * (image[o + i] - a * f_star - (1.0 - a) * b_star);
                }
            });
    }
    scratch.fg = blurred_foreground;
    scratch.bg = blurred_background;
    (refined, background_scaled)
}

fn de_fringe_radius(max_side: u32) -> usize {
    let scaled = DE_FRINGE_BASE_RADIUS * max_side as f64 / DE_FRINGE_BASE_SIDE;
    (scaled.round() as usize).max(DE_FRINGE_MIN_RADIUS)
}

#[allow(clippy::too_many_arguments)]
fn refine_channel(
    image: &[f32],
    alpha: &[f32],
    blurred_alpha: &[f32],
    blurred_alpha_second: &[f32],
    width: usize,
    height: usize,
    radius: usize,
    scratch: &mut BlurScratch,
) -> Vec<f32> {
    let (first, background) = fb_estimate(
        image,
        image,
        image,
        alpha,
        blurred_alpha,
        width,
        height,
        radius,
        scratch,
    );
    let (second, _) = fb_estimate(
        image,
        &first,
        &background,
        alpha,
        blurred_alpha_second,
        width,
        height,
        6,
        scratch,
    );
    second
}

const DE_FRINGE_PARALLEL_MAX_PX: usize = 4 * 1024 * 1024;
const DE_FRINGE_PARALLEL_BYTES_PER_PX: u64 = 192;

fn de_fringe_parallel_ok(pixels: usize) -> bool {
    pixels <= DE_FRINGE_PARALLEL_MAX_PX
        || crate::usable_ram() >= (pixels as u64).saturating_mul(DE_FRINGE_PARALLEL_BYTES_PER_PX)
}

#[allow(clippy::too_many_arguments)]
fn refine_channels(
    channels: &[Vec<f32>; 3],
    alpha: &[f32],
    blurred_alpha: &[f32],
    blurred_alpha_second: &[f32],
    width: usize,
    height: usize,
    radius: usize,
    scratches: &mut [BlurScratch; 3],
    parallel: bool,
) -> Vec<Vec<f32>> {
    if parallel && de_fringe_parallel_ok(width * height) {
        use rayon::prelude::*;
        channels
            .par_iter()
            .zip(scratches.par_iter_mut())
            .map(|(channel, scratch)| {
                refine_channel(
                    channel,
                    alpha,
                    blurred_alpha,
                    blurred_alpha_second,
                    width,
                    height,
                    radius,
                    scratch,
                )
            })
            .collect()
    } else {
        channels
            .iter()
            .map(|channel| {
                refine_channel(
                    channel,
                    alpha,
                    blurred_alpha,
                    blurred_alpha_second,
                    width,
                    height,
                    radius,
                    &mut scratches[0],
                )
            })
            .collect()
    }
}

fn apply_de_fringe(rgba: &mut RgbaImage, radius: usize, parallel: bool) {
    let (width, height) = (rgba.width() as usize, rgba.height() as usize);
    let pixels = width * height;
    let mut alpha = vec![0f32; pixels];
    let mut channels = [vec![0f32; pixels], vec![0f32; pixels], vec![0f32; pixels]];
    load_planes(rgba.as_raw(), &mut alpha, &mut channels);
    let mut blur_scratch = BlurScratch::new();
    let mut blurred_alpha = vec![0f32; pixels];
    let mut blurred_alpha_second = vec![0f32; pixels];
    box_blur_into(&alpha, width, height, radius, &mut blur_scratch, &mut blurred_alpha);
    box_blur_into(&alpha, width, height, 6, &mut blur_scratch, &mut blurred_alpha_second);
    let mut channel_scratch = [blur_scratch, BlurScratch::new(), BlurScratch::new()];
    let refined_channels = refine_channels(
        &channels,
        &alpha,
        &blurred_alpha,
        &blurred_alpha_second,
        width,
        height,
        radius,
        &mut channel_scratch,
        parallel,
    );
    store_planes(&mut rgba.as_mut()[..pixels * 4], &refined_channels, 0);
}

/// Split interleaved RGBA8 into an alpha plane and three colour planes in [0, 1] (parallel).
fn load_planes(raw: &[u8], alpha: &mut [f32], channels: &mut [Vec<f32>; 3]) {
    use rayon::prelude::*;
    let [c0, c1, c2] = channels;
    alpha
        .par_chunks_mut(EL_CHUNK)
        .zip(c0.par_chunks_mut(EL_CHUNK))
        .zip(c1.par_chunks_mut(EL_CHUNK))
        .zip(c2.par_chunks_mut(EL_CHUNK))
        .enumerate()
        .for_each(|(ci, (((a, p0), p1), p2))| {
            let o = ci * EL_CHUNK * 4;
            for i in 0..a.len() {
                let px = &raw[o + i * 4..o + i * 4 + 4];
                p0[i] = px[0] as f32 / 255.0;
                p1[i] = px[1] as f32 / 255.0;
                p2[i] = px[2] as f32 / 255.0;
                a[i] = px[3] as f32 / 255.0;
            }
        });
}

/// Blend refined planes into `dst` (RGBA8 rows) starting at plane pixel `plane_offset` (parallel).
fn store_planes(dst: &mut [u8], refined: &[Vec<f32>], plane_offset: usize) {
    use rayon::prelude::*;
    dst.par_chunks_mut(EL_CHUNK * 4)
        .enumerate()
        .for_each(|(ci, chunk)| {
            let base = plane_offset + ci * EL_CHUNK;
            let (pixels, _) = chunk.as_chunks_mut::<4>();
            for (i, px) in pixels.iter_mut().enumerate() {
                for channel in 0..3 {
                    let original = px[channel] as f32 / 255.0;
                    let r = refined[channel][base + i];
                    let blended = original * (1.0 - DE_FRINGE_BLEND) + r * DE_FRINGE_BLEND;
                    px[channel] = (blended.clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
        });
}

#[derive(Clone, Copy)]
struct FringePlan {
    block: (u32, u32),
    parallel: bool,
    bytes: u64,
}

fn fringe_plan(width: u32, height: u32, budget: u64) -> Option<FringePlan> {
    fringe_plan_with_room(width, height, budget, u64::MAX)
}

fn live_fringe_plan(width: u32, height: u32, budget: u64, room: u64) -> Option<FringePlan> {
    let reserved = fringe_plan(width, height, budget)?;
    if reserved.bytes <= room {
        return Some(reserved);
    }
    fringe_plan_with_room(width, height, budget, room).filter(|p| p.bytes <= room)
}

fn fringe_plan_with_room(width: u32, height: u32, budget: u64, room: u64) -> Option<FringePlan> {
    let side = width.max(height);
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 { return None; }
    let limit = if side <= crate::CUT_MAX_FRINGE_SIDE { budget / 2 } else { (budget / 2).min(DE_FRINGE_STRIP_BUDGET as u64) };
    let overlap = 2 * (de_fringe_radius(side) / 2 + 8) as u64;
    let copy_bytes = pixels.saturating_mul(4);
    let block_limit = limit.min(room.saturating_sub(copy_bytes));
    for (parallel, bpp) in [(true, 112u64), (false, 64)] {
        if pixels <= limit.min(room) / bpp {
            return Some(FringePlan { block: (width, height), parallel, bytes: pixels * bpp });
        }
        if parallel && room < limit && pixels <= room / 64 {
            continue;
        }
        let capacity = block_limit / bpp;
        let square = capacity.isqrt();
        if square == 0 { continue; }
        let w = u64::from(width).min(square.max(capacity / u64::from(height)));
        let h = u64::from(height).min(capacity / w);
        let inner = |span: u64, full: u32| {
            if span == u64::from(full) { return full; }
            let usable = span.saturating_sub(overlap);
            if usable < DE_FRINGE_STRIP_MIN_H as u64 { return 0; }
            usable.min(DE_FRINGE_STRIP_H as u64) as u32
        };
        let block = (inner(w, width), inner(h, height));
        if block.0 != 0 && block.1 != 0 {
            let outer = |n: u32, full: u32| u64::from(full).min(u64::from(n) + overlap);
            let work = outer(block.0, width) * outer(block.1, height) * bpp;
            return Some(FringePlan { block, parallel, bytes: work.saturating_add(copy_bytes) });
        }
    }
    None
}

pub(crate) fn fringe_need(width: u32, height: u32) -> u64 {
    fringe_plan(width, height, crate::decode::budget_total()).map_or(0, |p| p.bytes)
}

fn apply_de_fringe_blocks(rgba: &mut RgbaImage, radius: usize, plan: FringePlan) {
    let (width, height) = rgba.dimensions();
    let (bw, bh) = plan.block;
    if plan.block == (width, height) {
        apply_de_fringe(rgba, radius, plan.parallel);
        return;
    }
    let margin = (radius / 2 + 8) as u32;
    let original = rgba.clone();
    for y in (0..height).step_by(bh as usize) {
        for x in (0..width).step_by(bw as usize) {
            let left = x.saturating_sub(margin);
            let top = y.saturating_sub(margin);
            let right = (x + bw + margin).min(width);
            let bottom = (y + bh + margin).min(height);
            let mut chunk = image::imageops::crop_imm(&original, left, top, right-left, bottom-top).to_image();
            apply_de_fringe(&mut chunk, radius, plan.parallel);
            let count = (width - x).min(bw) as usize * 4;
            for row in y..(y + bh).min(height) {
                let from = ((row-top) as usize * chunk.width() as usize + (x-left) as usize) * 4;
                let to = (row as usize * width as usize + x as usize) * 4;
                rgba.as_mut()[to..to+count].copy_from_slice(&chunk.as_raw()[from..from+count]);
            }
        }
    }
}

fn has_directml_in_system() -> bool {
    std::env::var("SystemRoot")
        .ok()
        .map(|root| Path::new(&root).join("System32").join("DirectML.dll").is_file())
        .unwrap_or(false)
}

fn env_runtime() -> Option<PathBuf> {
    std::env::var("ONNXRUNTIME_DLL")
        .ok()
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

fn exe_side_runtime() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let path = dir.join("onnxruntime.dll");
    if path.is_file() {
        Some(path)
    } else {
        None
    }
}

fn ort_logger() -> ort::logging::LoggerFunction {
    std::sync::Arc::new(
        |level: ort::logging::LogLevel, category: &str, _id: &str, location: &str, message: &str| {
            if std::env::var_os("SEAMAESTRO_ORT_LOG").is_none() {
                return;
            }
            eprintln!("  {level:?} {category} {location}: {message}");
        },
    )
}

fn init_from(path: &Path, bundled: bool) -> Result<()> {
    let path = std::path::absolute(path)?;
    let _module = crate::ort_runtime::prepare(&path, bundled)
        .with_context(|| crate::msg().err_cut_load.replacen("{}", &path.display().to_string(), 1))?;
    let configured = ort::init_from(&path)
        .map_err(|err| {
            anyhow::anyhow!(
                "{}: {err}",
                crate::msg()
                    .err_cut_load
                    .replacen("{}", &path.display().to_string(), 1)
            )
        })?
        .with_telemetry(false)
        .with_logger(ort_logger())
        .commit();
    // A previous implicit initialization would keep the default telemetry
    // setting. Never run inference against an unconfigured environment.
    anyhow::ensure!(configured, "ONNX Runtime environment was already configured");
    Ok(())
}

pub(crate) fn init_ort() -> Result<()> {
    // Only remember our own successful configuration. An unrelated environment
    // remains an error, and an unsuccessful attempt can be retried.
    static OUR_RUNTIME: Mutex<bool> = Mutex::new(false);
    let mut initialized = OUR_RUNTIME.lock().unwrap_or_else(|e| e.into_inner());
    if !*initialized {
        configure_runtime()?;
        *initialized = true;
    }
    Ok(())
}

fn configure_runtime() -> Result<()> {
    let mut failures: Vec<String> = Vec::new();
    if let Some(path) = env_runtime() {
        match init_from(&path, false) {
            Ok(()) => return Ok(()),
            Err(err) => failures.push(format!("ONNXRUNTIME_DLL: {err:#}")),
        }
    }
    match crate::ort_runtime::ensure_runtime().and_then(|path| init_from(&path, true)) {
        Ok(()) => return Ok(()),
        Err(err) => failures.push(format!("unpacked runtime: {err:#}")),
    }
    if let Some(path) = exe_side_runtime() {
        if let Some(dir) = path.parent() {
            let beside = |name: &str| dir.join(name).is_file();
            if !beside("onnxruntime_providers_shared.dll") {
                eprintln!("{}", crate::msg().note_providers_shared_missing);
            }
            if !beside("DirectML.dll") && !has_directml_in_system() {
                eprintln!("{}", crate::msg().note_directml_missing);
            }
        }
        match init_from(&path, false) {
            Ok(()) => return Ok(()),
            Err(err) => failures.push(format!("{}: {err:#}", path.display())),
        }
    }
    bail!(
        "{}",
        crate::msg()
            .err_cut_runtime_load
            .replacen("{}", &failures.join(" | "), 1)
    )
}

fn finish_frame(
    logits: Vec<f32>,
    coarse_max: Option<&[f32]>,
    img: &DynamicImage,
    de_fringe: bool,
    raw_alpha: bool,
) -> (RgbaImage, Option<String>) {
    let (width, height) = (img.width(), img.height());
    let mut alpha = post_alpha(logits);
    if let Some(cmax) = coarse_max {
        suppress_bg_micro_noise(&mut alpha, cmax, INPUT_SIZE, width as usize, height as usize);
    }
    let rgb_owned;
    let rgb: &image::RgbImage = match img {
        DynamicImage::ImageRgb8(inner) => inner,
        other => {
            rgb_owned = other.to_rgb8();
            &rgb_owned
        }
    };
    suppress_bg_haze(&mut alpha, rgb);
    let has_alpha = img.color().has_alpha();
    let bounded_alpha = |index: usize, value: f32| {
        use image::GenericImageView;
        let predicted = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        if has_alpha {
            let x = (index % width as usize) as u32;
            let y = (index / width as usize) as u32;
            predicted.min(img.get_pixel(x, y)[3])
        } else {
            predicted
        }
    };
    let mut rgba = RgbaImage::new(width, height);
    {
        use rayon::prelude::*;
        let w = width as usize;
        let src: &[u8] = rgb.as_raw();
        let alpha_ref = &alpha;
        let rows_per = (height as usize).div_ceil(rayon::current_num_threads() * 4).max(1);
        let out: &mut [u8] = &mut rgba;
        out.par_chunks_mut(w * 4 * rows_per)
            .enumerate()
            .for_each(|(ci, chunk)| {
                let first = ci * rows_per * w;
                let (pixels, _) = chunk.as_chunks_mut::<4>();
                for (i, px) in pixels.iter_mut().enumerate() {
                    let index = first + i;
                    px[0] = src[index * 3];
                    px[1] = src[index * 3 + 1];
                    px[2] = src[index * 3 + 2];
                    px[3] = bounded_alpha(index, alpha_ref[index]);
                }
            });
    }
    let mut skipped = None;
    if de_fringe {
        let max_side = width.max(height);
        let radius = de_fringe_radius(max_side);
        let budget = crate::decode::budget_total();
        let room = crate::live_headroom();
        if let Some(plan) = live_fringe_plan(width, height, budget, room) {
            apply_de_fringe_blocks(&mut rgba, radius, plan);
        } else {
            skipped = Some(crate::msg().note_de_fringe_skipped
                .replacen("{}", &width.to_string(), 1)
                .replacen("{}", &height.to_string(), 1)
                .replacen("{}", &(budget.min(room) >> 20).to_string(), 1));
        }
    }
    let levels = if raw_alpha { None } else { ALPHA_LEVELS };
    if let Some((black, white)) = levels {
        let span = (white - black).max(1e-8);
        {
            use rayon::prelude::*;
            let out: &mut [u8] = &mut rgba;
            out.par_chunks_mut(EL_CHUNK * 4)
                .enumerate()
                .for_each(|(ci, chunk)| {
                    let (pixels, _) = chunk.as_chunks_mut::<4>();
                    for (i, px) in pixels.iter_mut().enumerate() {
                        let index = ci * EL_CHUNK + i;
                        px[3] = bounded_alpha(index, (alpha[index] - black) / span);
                    }
                });
        }
    }
    (rgba, skipped)
}

pub(crate) fn apply_cut(img: &DynamicImage, config: &Config, input: Option<&Path>) -> Result<DynamicImage> {
    let (logits, coarse_max) = {
        let mut guard = match SESSION.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                let mut guard = poisoned.into_inner();
                *guard = None;
                guard
            }
        };
        // Reuse a warm session across console jobs, never across incompatible requests.
        let requested = (config.ep, crate::effective_threads(config.threads));
        if guard.as_ref().is_some_and(|engine| engine.requested != requested) {
            *guard = None;
            CPU_REFINE_NOTE_SHOWN.store(false, Ordering::Relaxed);
        }
        if guard.is_none() {
            let mut ep = config.ep;
            if ep == EP_AUTO && crate::usable_ram() < CUT_MIN_FREE_RAM {
                note(config, crate::msg().note_cut_low_ram);
                ep = EP_CPU;
            }
            let started = Instant::now();
            let eff_cfg_threads = requested.1;
            let (session, backend) = build_session(ep, eff_cfg_threads, config)?;
            session_ready(config, backend, started);
            let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
            let effective_threads = if eff_cfg_threads == 0 { cores } else { eff_cfg_threads };
            if backend.starts_with("CPU") && effective_threads <= 2 {
                note(config, crate::msg().note_cut_cpu_slow);
            }
            *guard = Some(Engine { session, dml: !backend.starts_with("CPU"), requested });
        }
        let is_dml = guard.as_ref().is_some_and(|engine| engine.dml);
        let cap = if is_dml {
            EDGE_REFINE_MAX_TILES
        } else {
            EDGE_REFINE_MAX_TILES_CPU
        };
        let t_model = std::time::Instant::now();
        let first = {
            let session = &mut guard.as_mut().expect("session is initialized above").session;
            frame_logits(session, img, cap, is_dml, config, false)
        };
        let FrameLogits {
            logits,
            coarse_max,
            tiles,
            patch_px,
            overlap_px,
        } = match first {
            Ok(result) => result,
            Err(err) if err.is::<DmlFatal>() && guard.as_ref().is_some_and(|engine| engine.dml) => {
                let oom = matches!(
                    err.downcast_ref::<DmlFatal>().map(|fatal| fatal.kind),
                    Some(DmlFailure::Oom)
                );
                if oom {
                    if config.ep == EP_DML {
                        note(config, crate::msg().warn_dml_oom_explicit);
                    } else {
                        note(config, crate::msg().note_dml_oom_fallback);
                    }
                } else {
                    note(config, crate::msg().note_dml_gpu_fallback);
                }
                *guard = None;
                let started = Instant::now();
                let eff_cfg_threads = requested.1;
                let (session, backend) = build_session(EP_CPU, eff_cfg_threads, config)?;
                session_ready(config, backend, started);
                *guard = Some(Engine { session, dml: false, requested });
                let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
                let effective_threads = if eff_cfg_threads == 0 { cores } else { eff_cfg_threads };
                if effective_threads <= 2 {
                    note(config, crate::msg().note_cut_cpu_slow);
                }
                let session = &mut guard.as_mut().expect("session is initialized above").session;
                frame_logits(session, img, EDGE_REFINE_MAX_TILES_CPU, false, config, true)?
            }
            Err(err) if err.downcast_ref::<DmlFatal>().is_some_and(|e| e.kind == DmlFailure::Oom) => {
                bail!("{}", crate::msg().err_cut_oom_no_fallback);
            }
            Err(err) => return Err(err),
        };
        if tiles > 1 {
            let (summary, regions) = if config.tile {
                (crate::msg().note_tiles, tiles)
            } else {
                (crate::msg().note_edge_passes, tiles - 1)
            };
            note(
                config,
                &summary
                    .replacen("{}", &regions.to_string(), 1)
                    .replacen("{}", &patch_px.to_string(), 1)
                    .replacen("{}", &overlap_px.to_string(), 1)
            );
        }
        if config.profile {
            eprintln!("  ⏱ cut model {:.2} s", t_model.elapsed().as_secs_f64());
        }
        stage(config, crate::msg().progress_finish);
        (logits, coarse_max)
    };
    let t_de_fringe = std::time::Instant::now();
    let (rgba, skipped) = finish_frame(logits, coarse_max.as_deref(), img, config.de_fringe, config.raw_alpha);
    if let Some(reason) = skipped {
        crate::note_skipped_stage(input, &reason);
    }
    if config.profile {
        eprintln!("  ⏱ cut de-fringe {:.2} s", t_de_fringe.elapsed().as_secs_f64());
    }
    Ok(DynamicImage::ImageRgba8(rgba))
}



#[cfg(test)]
mod tests {
    use super::{
        apply_smooth_guard, classify_dml_failure, cpu_refine_note_once, finish_frame,
        patch_border_mask, post_alpha, sample_grid_bilinear, smoothstep, solid_chebyshev_distance,
        suppress_bg_haze, suppress_bg_micro_noise, suppress_outer_border_spike, BorderMask,
        DmlFailure,
    };

    #[test]
    fn directml_requires_confirmed_assignment_and_allows_mixed_graphs() {
        let source = "session_state.cc:1310 onnxruntime::VerifyEachNodeIsAssignedToAnEp";
        let dml = " All nodes placed on [DmlExecutionProvider]. Number of nodes: 1";
        assert!(super::is_dml_placement(source, dml));
        assert!(super::is_dml_placement(source, " Node(s) placed on [DmlExecutionProvider]. Number of nodes: 8"));
        assert!(!super::is_dml_placement(source, " All nodes placed on [CPUExecutionProvider]. Number of nodes: 3048"));
        assert!(!super::is_dml_placement(source, " All nodes placed on [DmlExecutionProvider]. Number of nodes: 0"));
        assert!(!super::is_dml_placement(source, "DmlExecutionProvider"));
        assert!(!super::is_dml_placement("other", dml));
    }

    #[test]
    fn cpu_auto_threads_respect_restricted_small_masks_only() {
        use super::session_threads;
        assert_eq!(session_threads(0, false, Some((8, 15))), 1);
        assert_eq!(session_threads(0, false, Some((9, 15))), 2);
        assert_eq!(session_threads(0, false, Some((3, 3))), 0);
        assert_eq!(session_threads(0, false, Some((7, 15))), 0);
        assert_eq!(session_threads(0, false, None), 0);
        assert_eq!(session_threads(0, true, Some((3, 15))), 0);
        assert_eq!(session_threads(1, false, Some((3, 15))), 1);
    }

    #[test]
    fn session_commit_is_rechecked_for_cpu_after_gpu_failure() {
        let enough_for_gpu = Some(3200_u64 << 20);
        assert!(super::session_commit_ready(true, enough_for_gpu));
        assert!(!super::session_commit_ready(false, enough_for_gpu));
        assert!(!super::session_commit_ready(true, Some(0)));
        let mut readings = [enough_for_gpu, Some(4992_u64 << 20)].into_iter();
        crate::wait_for_memory(|| super::session_commit_ready(false, readings.next().unwrap())).unwrap();
        assert_eq!(readings.len(), 0);
        assert!(crate::wait_for_memory(|| super::session_commit_ready(false, enough_for_gpu)).is_err());
    }

    #[test]
    fn border_spike_suppresses_corner_and_edge_spikes_on_zero_background() {
        let (w, h) = (10usize, 10usize);
        let mut grid = vec![0.0f32; w * h];
        grid[0] = 0.30;
        grid[w - 1] = 0.25;
        grid[(h - 1) * w] = 0.22;
        grid[(h - 1) * w + (w - 1)] = 0.28;
        grid[1] = 0.06;
        grid[w] = 0.05;
        for x in 2..w - 1 {
            grid[x] = 0.08;
            grid[(h - 1) * w + x] = 0.07;
        }
        for y in 2..h - 1 {
            grid[y * w] = 0.06;
            grid[y * w + (w - 1)] = 0.09;
        }
        grid[5 * w + 5] = 0.95;

        suppress_outer_border_spike(&mut grid, w, h, BorderMask::ALL);

        for x in 0..w {
            assert_eq!(grid[x], 0.0, "top border x={x}");
            assert_eq!(grid[(h - 1) * w + x], 0.0, "bottom border x={x}");
        }
        for y in 0..h {
            assert_eq!(grid[y * w], 0.0, "left border y={y}");
            assert_eq!(grid[y * w + (w - 1)], 0.0, "right border y={y}");
        }
        assert_eq!(grid[5 * w + 5], 0.95);
    }

    #[test]
    fn border_spike_preserves_real_object_and_thin_diagonal_reaching_border() {
        let (w, h) = (12usize, 12usize);
        let mut grid = vec![0.0f32; w * h];
        for k in 0..6 {
            grid[k * w + k] = 1.0;
        }
        for y in 8..h {
            for x in 8..w {
                grid[y * w + x] = 0.9;
            }
        }
        grid[w - 1] = 0.29;
        grid[(h - 1) * w] = 0.20;
        grid[6] = 0.08;

        suppress_outer_border_spike(&mut grid, w, h, BorderMask::ALL);

        assert_eq!(grid[0], 1.0, "1-px diagonal reaching (0,0) must stay intact");
        assert_eq!(grid[w + 1], 1.0);
        assert_eq!(grid[(h - 1) * w + (w - 1)], 0.9, "solid corner object must stay intact");
        assert_eq!(grid[(h - 1) * w + 9], 0.9);
        assert_eq!(grid[9 * w + (w - 1)], 0.9);
        assert_eq!(grid[w - 1], 0.0, "isolated top-right corner spike must be suppressed");
        assert_eq!(grid[(h - 1) * w], 0.0, "isolated bottom-left corner spike must be suppressed");
        assert_eq!(grid[6], 0.0, "isolated top-edge spike must be suppressed");
    }

    #[test]
    fn border_spike_leaves_internal_tiles_untouched_and_respects_partial_borders() {
        let (w, h) = (8usize, 8usize);
        let mut internal = vec![0.0f32; w * h];
        internal[0] = 0.30;
        internal[4] = 0.08;
        internal[(h - 1) * w + (w - 1)] = 0.25;
        let snapshot = internal.clone();

        let inner_mask = patch_border_mask(768, 768, 1024, 1024, 3000, 3000);
        assert!(inner_mask.is_empty());
        suppress_outer_border_spike(&mut internal, w, h, inner_mask);
        assert_eq!(internal, snapshot);

        let mut top_only = snapshot.clone();
        top_only[3 * w] = 0.19;
        top_only[3 * w + (w - 1)] = 0.21;
        let top_mask = patch_border_mask(768, 0, 1024, 1024, 3000, 3000);
        assert_eq!(
            top_mask,
            BorderMask {
                top: true,
                bottom: false,
                left: false,
                right: false,
            }
        );
        suppress_outer_border_spike(&mut top_only, w, h, top_mask);
        assert_eq!(top_only[0], 0.0);
        assert_eq!(top_only[4], 0.0);
        assert_eq!(top_only[3 * w], 0.19, "internal left seam untouched");
        assert_eq!(top_only[3 * w + (w - 1)], 0.21, "internal right seam untouched");
        assert_eq!(
            top_only[(h - 1) * w + (w - 1)],
            0.25,
            "internal bottom-right seam untouched"
        );
    }

    #[test]
    fn border_spike_preserves_strong_1px_line_along_border_and_suppresses_weak_spikes() {
        let (w, h) = (10usize, 8usize);
        let mut grid = vec![0.0f32; w * h];
        grid[0] = 0.85;
        grid[1] = 0.85;
        grid[2] = 0.50;
        grid[4] = 0.49;
        grid[6] = 0.29;
        grid[w - 1] = 0.29;
        grid[3] = f32::NAN;

        suppress_outer_border_spike(&mut grid, w, h, BorderMask::ALL);

        assert_eq!(grid[0], 0.85, "strong corner >= 0.50 must stay untouched");
        assert_eq!(grid[1], 0.85, "strong 1-px top-edge pixel >= 0.50 must stay untouched");
        assert_eq!(grid[2], 0.50, "exact 0.50 threshold pixel must stay untouched");
        assert!(grid[3].is_nan(), "NaN must not be clamped");
        assert_eq!(grid[4], 0.0, "weak 0.49 spike on top border must be suppressed");
        assert_eq!(grid[6], 0.0, "weak 0.29 spike on top border must be suppressed");
        assert_eq!(grid[w - 1], 0.0, "weak 0.29 corner spike must be suppressed");

        let mut empty_patch = vec![0.0f32; w * h];
        empty_patch[0] = 0.29;
        empty_patch[5] = 0.15;
        suppress_outer_border_spike(
            &mut empty_patch,
            w,
            h,
            patch_border_mask(0, 0, 1024, 1024, 3000, 3000),
        );
        assert_eq!(empty_patch[0], 0.0);
        assert_eq!(empty_patch[5], 0.0);
    }

    #[test]
    fn oom_signatures_are_classified_as_oom() {
        assert_eq!(
            classify_dml_failure(
                "[E:onnxruntime:, sequential_executor.cc:572] Non-zero status code returned while running Add node. Status Message: DmlCommon::TranslateHresult] 0x8007000E"
            ),
            Some(DmlFailure::Oom)
        );
        assert_eq!(
            classify_dml_failure("Not enough memory resources are available to complete this operation."),
            Some(DmlFailure::Oom)
        );
        assert_eq!(classify_dml_failure("E_OUTOFMEMORY"), Some(DmlFailure::Oom));
        assert_eq!(classify_dml_failure("dml out of memory"), Some(DmlFailure::Oom));
    }

    #[test]
    fn cpu_refine_note_fires_once_and_only_on_cpu() {
        assert!(
            !cpu_refine_note_once(true),
            "a GPU backend must never show the CPU note"
        );
        assert!(
            cpu_refine_note_once(false),
            "the first CPU refine pass must show the note"
        );
        assert!(
            !cpu_refine_note_once(false),
            "the note must not repeat for the next files"
        );
    }

    #[test]
    fn review_only_explicit_provider_failures_and_whole_codes_trigger_fallback() {
        for text in ["invalid shape (DirectML, DmlExecutionProvider, CPU)", "0x18007000e",
                     "8007000ef", "foo887a0006", "0x887a00201"] {
            assert_eq!(classify_dml_failure(text), None);
        }
        assert_eq!(classify_dml_failure("HRESULT=0x8007000E."), Some(DmlFailure::Oom));
        assert_eq!(classify_dml_failure("(0x887A0005)"), Some(DmlFailure::Gpu));
        use ort::error::ErrorCode;
        assert_eq!(super::classify_ort_failure(ErrorCode::InvalidArgument, "device removed"), None);
        assert_eq!(super::classify_ort_failure(ErrorCode::ExecutionProviderFailure, "failed kernel"), Some(DmlFailure::Gpu));
        assert_eq!(super::classify_ort_failure(ErrorCode::RuntimeException, "0x8007000E"), Some(DmlFailure::Oom));
    }

    #[test]
    fn dxgi_driver_errors_are_classified_as_gpu_failure() {
        assert_eq!(
            classify_dml_failure(
                "Exception(2) tid(4e30) 887A0020 An internal issue prevented the driver from carrying out the specified operation. The driver's state is probably suspect, and the application should not continue."
            ),
            Some(DmlFailure::Gpu)
        );
        assert_eq!(
            classify_dml_failure("887A0005 The GPU device instance has been suspended"),
            Some(DmlFailure::Gpu)
        );
        assert_eq!(
            classify_dml_failure("887A0006 The GPU will not respond to more commands"),
            Some(DmlFailure::Gpu)
        );
        assert_eq!(
            classify_dml_failure("Non-zero status code returned while running Add: DmlExecutionProvider failure 0x1"),
            Some(DmlFailure::Gpu)
        );
    }

    #[test]
    fn other_errors_are_not_treated_as_dml_failures() {
        assert_eq!(classify_dml_failure("cannot build input tensor"), None);
        assert_eq!(
            classify_dml_failure("Non-zero status code returned while running Resize: Invalid argument"),
            None
        );
        assert_eq!(
            classify_dml_failure("unexpected model output (expected float32 or float16)"),
            None
        );
    }

    #[test]
    fn smoothstep_supports_ascending_descending_and_bounds() {
        // Ascending edge (solid guard: 0.75 -> 0.0, 0.85 -> 1.0)
        assert_eq!(smoothstep(0.75, 0.85, 0.70), 0.0);
        assert_eq!(smoothstep(0.75, 0.85, 0.75), 0.0);
        assert!((smoothstep(0.75, 0.85, 0.80) - 0.5).abs() < 1e-6);
        assert!((smoothstep(0.75, 0.85, 0.775) - 0.15625).abs() < 1e-5);
        assert!((smoothstep(0.75, 0.85, 0.825) - 0.84375).abs() < 1e-5);
        assert_eq!(smoothstep(0.75, 0.85, 0.85), 1.0);
        assert_eq!(smoothstep(0.75, 0.85, 1.00), 1.0);

        // Descending edge (bg guard: 0.04 -> 0.0, 0.02 -> 1.0)
        assert_eq!(smoothstep(0.04, 0.02, 0.06), 0.0);
        assert_eq!(smoothstep(0.04, 0.02, 0.04), 0.0);
        assert!((smoothstep(0.04, 0.02, 0.03) - 0.5).abs() < 1e-6);
        assert!((smoothstep(0.04, 0.02, 0.035) - 0.15625).abs() < 1e-5);
        assert!((smoothstep(0.04, 0.02, 0.025) - 0.84375).abs() < 1e-5);
        assert_eq!(smoothstep(0.04, 0.02, 0.02), 1.0);
        assert_eq!(smoothstep(0.04, 0.02, 0.00), 1.0);
        assert_eq!(smoothstep(0.75, 0.85, f32::NAN), 0.0);
    }

    #[test]
    fn smooth_guard_transitions_cleanly_between_solid_edge_and_background() {
        // Deep solid interior (cmin_deep >= 0.90): 100% protected even if tile drops to 0.0
        assert!((apply_smooth_guard(0.95, 0.00, 0.90, 0.95, 0.99) - 0.95).abs() < 1e-6);
        assert!((apply_smooth_guard(0.95, 0.98, 0.95, 0.98, 1.00) - 0.98).abs() < 1e-6);

        // Deep transition midpoint (cmin_deep = 0.875, blended = 0.0 -> deep_solid_w = 0.5)
        assert!((apply_smooth_guard(0.90, 0.00, 0.875, 0.90, 0.95) - 0.45).abs() < 1e-6);

        // Near-interior washout (cmin_deep < 0.85, cmin_near >= 0.85, blended >= 0.35): 100% protected
        assert!((apply_smooth_guard(0.99, 0.48, 0.47, 0.88, 0.99) - 0.99).abs() < 1e-6);
        // Near-interior transition midpoint (cmin_near = 0.80, blended = 0.55 -> near_solid_w = 0.5)
        assert!((apply_smooth_guard(0.95, 0.55, 0.50, 0.80, 0.95) - 0.75).abs() < 1e-6);

        // High-res tile trimming global overshoot (cmin_deep <= 0.85, cmin_near = 0.90, blended = 0.0):
        // must stay 0.0 (no halo regression on large frames)
        assert!((apply_smooth_guard(0.95, 0.00, 0.80, 0.90, 0.95) - 0.00).abs() < 1e-6);

        // Edge band (cmin_near <= 0.75, cmax >= 0.04): full refined blend in both directions
        assert!((apply_smooth_guard(0.40, 0.80, 0.40, 0.50, 0.60) - 0.80).abs() < 1e-6);
        assert!((apply_smooth_guard(0.40, 0.10, 0.10, 0.20, 0.30) - 0.10).abs() < 1e-6);

        // Background transition midpoint (cmax = 0.03 -> bg_w = 0.5)
        assert!((apply_smooth_guard(0.01, 0.21, 0.00, 0.00, 0.03) - 0.11).abs() < 1e-6);

        // Pure background (cmax <= 0.02): blocks tile fog (min with base) without lifting cleaner tiles
        assert!((apply_smooth_guard(0.005, 0.25, 0.00, 0.00, 0.02) - 0.005).abs() < 1e-6);
        assert!((apply_smooth_guard(0.000, 0.18, 0.00, 0.00, 0.00) - 0.000).abs() < 1e-6);
        assert!((apply_smooth_guard(0.015, 0.00, 0.00, 0.00, 0.02) - 0.000).abs() < 1e-6);
        assert!((apply_smooth_guard(0.015, 0.00, 0.00, 0.00, 0.03) - 0.000).abs() < 1e-6);
    }

    #[test]
    fn bilinear_guard_sampling_eliminates_nearest_neighbor_steps() {
        // 1:1 grid sampling must return exact cell values
        let grid_2x2 = [0.0f32, 0.4, 0.6, 1.0];
        assert!((sample_grid_bilinear(&grid_2x2, 2, 0, 0, 2, 2) - 0.0).abs() < 1e-6);
        assert!((sample_grid_bilinear(&grid_2x2, 2, 1, 0, 2, 2) - 0.4).abs() < 1e-6);
        assert!((sample_grid_bilinear(&grid_2x2, 2, 0, 1, 2, 2) - 0.6).abs() < 1e-6);
        assert!((sample_grid_bilinear(&grid_2x2, 2, 1, 1, 2, 2) - 1.0).abs() < 1e-6);

        // 2x2 upscaled to 3x3: center pixel (1,1) maps to (0.5, 0.5) -> average 0.5
        assert!((sample_grid_bilinear(&grid_2x2, 2, 1, 1, 3, 3) - 0.5).abs() < 1e-6);

        // Horizontal step 0 -> 1 upscaled to 4 columns produces smooth ramp 0, 0.25, 0.75, 1.0
        let ramp_grid = [0.0f32, 1.0, 0.0, 1.0];
        let row: Vec<f32> = (0..4)
            .map(|x| sample_grid_bilinear(&ramp_grid, 2, x, 0, 4, 2))
            .collect();
        assert!((row[0] - 0.00).abs() < 1e-6);
        assert!((row[1] - 0.25).abs() < 1e-6);
        assert!((row[2] - 0.75).abs() < 1e-6);
        assert!((row[3] - 1.00).abs() < 1e-6);
    }

    #[test]
    fn post_alpha_clamps_directly_without_stretching_low_noise() {
        let out = post_alpha(vec![-0.25, 0.0, 0.002, 0.5, 1.0, 1.35, f32::NAN]);
        assert_eq!(out[0], 0.0);
        assert_eq!(out[1], 0.0);
        assert!((out[2] - 0.002).abs() < 1e-6);
        assert!((out[3] - 0.5).abs() < 1e-6);
        assert_eq!(out[4], 1.0);
        assert_eq!(out[5], 1.0);
        assert_eq!(out[6], 0.0);

        // Empty-frame background noise must stay tiny instead of stretching to 1.0
        let empty_frame = post_alpha(vec![0.0, 0.001, 0.003]);
        assert_eq!(empty_frame[0], 0.0);
        assert!((empty_frame[1] - 0.001).abs() < 1e-6);
        assert!((empty_frame[2] - 0.003).abs() < 1e-6);
    }

    #[test]
    fn bg_micro_noise_suppression_cleans_pure_bg_and_preserves_semitones() {
        // 2x2 frame matching 2x2 coarse_max grid:
        // (0,0): cmax=0.00 (pure bg), (1,0): cmax=0.02 (boundary of pure bg)
        // (0,1): cmax=0.05 (edge/hair), (1,1): cmax=0.01 (pure bg)
        let cmax = [0.00f32, 0.02, 0.05, 0.01];
        let mut alpha = vec![
            3.0 / 255.0,  // pure bg, quantizes to 3 <= 5 -> must zero
            5.4 / 255.0,  // pure bg boundary, quantizes to 5 <= 5 -> must zero
            4.0 / 255.0,  // cmax=0.05 > 0.02 (hair/fur edge) -> must preserve
            6.0 / 255.0,  // pure bg, quantizes to 6 > 5 -> must preserve semitone
        ];
        suppress_bg_micro_noise(&mut alpha, &cmax, 2, 2, 2);
        assert_eq!(alpha[0], 0.0, "3/255 dust in pure bg must be zeroed");
        assert_eq!(
            alpha[1], 0.0,
            "5.4/255 (rounds to u8=5) at cmax=0.02 must be zeroed"
        );
        assert!(
            (alpha[2] - 4.0 / 255.0).abs() < 1e-6,
            "4/255 outside pure bg (cmax=0.05) must be preserved for hair/fur"
        );
        assert!(
            (alpha[3] - 6.0 / 255.0).abs() < 1e-6,
            "6/255 semitone (> 5/255) must be preserved"
        );

        // Boundary around quantization cutoff 5.5/255: 5.0/255 and 5.49/255 -> 0, 5.6/255 -> preserved
        let mut cutoff = vec![5.0 / 255.0, 5.49 / 255.0, 5.6 / 255.0, 0.0];
        suppress_bg_micro_noise(&mut cutoff, &[0.0; 4], 2, 2, 2);
        assert_eq!(cutoff[0], 0.0, "exact 5/255 must be zeroed");
        assert_eq!(cutoff[1], 0.0, "5.49/255 rounds to 5 and must be zeroed");
        assert!(
            (cutoff[2] - 5.6 / 255.0).abs() < 1e-6,
            "5.6/255 rounds to 6 and must be preserved"
        );
        assert_eq!(cutoff[3], 0.0);

        // Clamping guarantee inside suppress_bg_micro_noise
        let mut out_of_bounds = vec![-0.1, 1.4, f32::NAN, 0.5];
        suppress_bg_micro_noise(&mut out_of_bounds, &[0.0; 4], 2, 2, 2);
        assert_eq!(out_of_bounds[0], 0.0);
        assert_eq!(out_of_bounds[1], 1.0);
        assert_eq!(out_of_bounds[2], 0.0);
        assert!((out_of_bounds[3] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn solid_chebyshev_distance_matches_brute_force() {
        let (w, h) = (17usize, 13usize);
        let seeds = [(2usize, 3usize), (14, 1), (9, 10), (0, 12)];
        let mut alpha = vec![0.0f32; w * h];
        for &(sx, sy) in &seeds {
            alpha[sy * w + sx] = 200.0 / 255.0;
        }
        // Below solid threshold (199/255) must NOT act as distance=0 seed
        alpha[6 * w + 6] = 199.0 / 255.0;

        let cap = 16u8;
        let dist = solid_chebyshev_distance(&alpha, w, h, 200, cap);
        for y in 0..h {
            for x in 0..w {
                let expected = seeds
                    .iter()
                    .map(|&(sx, sy)| x.abs_diff(sx).max(y.abs_diff(sy)))
                    .min()
                    .unwrap()
                    .min(cap as usize) as u8;
                assert_eq!(dist[y * w + x], expected, "mismatch at ({x}, {y})");
            }
        }
    }

    #[test]
    fn bg_haze_suppresses_connected_flat_fog_and_low_gradient_haze() {
        // 24x24 flat white background [255, 255, 255] with a colored solid square [180, 140, 120]
        // at x=2..6, y=2..6.
        let (w, h) = (24u32, 24u32);
        let mut rgb = image::RgbImage::from_pixel(w, h, image::Rgb([255, 255, 255]));
        let mut alpha = vec![0.0f32; (w * h) as usize];

        for y in 2..6 {
            for x in 2..6 {
                rgb.put_pixel(x, y, image::Rgb([180, 140, 120]));
                alpha[(y * w + x) as usize] = 1.0;
            }
        }
        // DirectML-style strong flat fog (alpha = 120/255) on white background adjacent to square
        // starting at x=8..14, y=2..6 (dist >= 2 from solid x=5).
        for y in 2..6 {
            for x in 8..14 {
                alpha[(y * w + x) as usize] = 120.0 / 255.0;
            }
        }
        // Pass 2 low-gradient haze (alpha = 30/255) on a smooth background gradient
        // 255 -> 254 -> 252 -> 250 (every 3x3 window has range <= 4; interior 250 differs
        // from the 255 background seed by 5, exceeding Pass 1 tol=4 so Pass 2 tol=6 clears it).
        for y in 14..22 {
            for x in 14..22 {
                let d_edge = (x - 14).min(21 - x).min(y - 14).min(21 - y);
                let v = match d_edge {
                    0 => 254u8,
                    1 => 252u8,
                    _ => 250u8,
                };
                rgb.put_pixel(x, y, image::Rgb([v, v, v]));
                alpha[(y * w + x) as usize] = 30.0 / 255.0;
            }
        }

        suppress_bg_haze(&mut alpha, &rgb);

        // Solid core must stay 1.0
        for y in 2..6 {
            for x in 2..6 {
                assert_eq!(alpha[(y * w + x) as usize], 1.0, "solid core ({x},{y}) altered");
            }
        }
        // Flat fog at dist >= 2 must be completely zeroed
        for y in 2..6 {
            for x in 8..14 {
                assert_eq!(alpha[(y * w + x) as usize], 0.0, "flat fog ({x},{y}) not suppressed");
            }
        }
        // Low-gradient haze (alpha=30/255) far from solid must be suppressed by Pass 2
        for y in 15..19 {
            for x in 15..19 {
                assert_eq!(
                    alpha[(y * w + x) as usize],
                    0.0,
                    "low-gradient haze ({x},{y}) not suppressed"
                );
            }
        }
    }

    #[test]
    fn bg_haze_preserves_solid_boundary_textured_hair_and_contrasting_fur() {
        // 24x24 uniform gray background [120, 120, 120]
        let (w, h) = (24u32, 24u32);
        let mut rgb = image::RgbImage::from_pixel(w, h, image::Rgb([120, 120, 120]));
        let mut alpha = vec![0.0f32; (w * h) as usize];

        // 1) Solid core at x=2..5, y=2..5 and 1-px anti-aliased boundary at x=5, y=2..5 (dist == 1)
        for y in 2..5 {
            for x in 2..5 {
                rgb.put_pixel(x, y, image::Rgb([120, 120, 120]));
                alpha[(y * w + x) as usize] = 1.0;
            }
            alpha[(y * w + 5) as usize] = 80.0 / 255.0;
        }
        // 2) Thin textured hair/fur strand extending into background at y=10, x=8..18 (high RGB gradient)
        for x in 8..18 {
            rgb.put_pixel(x, 10, image::Rgb([40, 30, 25]));
            alpha[(10 * w + x) as usize] = 28.0 / 255.0;
        }
        // 3) Low-gradient dark shadow fur patch (flat dark RGB [10, 10, 10], different from bg [120, 120, 120])
        for y in 15..21 {
            for x in 14..20 {
                rgb.put_pixel(x, y, image::Rgb([10, 10, 10]));
                alpha[(y * w + x) as usize] = 35.0 / 255.0;
            }
        }

        suppress_bg_haze(&mut alpha, &rgb);

        // 1-px boundary at dist == 1 must be preserved even if color matches background
        for y in 2..5 {
            assert!(
                (alpha[(y * w + 5) as usize] - 80.0 / 255.0).abs() < 1e-6,
                "1-px boundary at y={y} must be preserved"
            );
        }
        // Textured hair strand must be 100% preserved
        for x in 8..18 {
            assert!(
                (alpha[(10 * w + x) as usize] - 28.0 / 255.0).abs() < 1e-6,
                "hair pixel x={x} must be preserved"
            );
        }
        // Contrasting dark fur/shadow patch must be 100% preserved
        for y in 15..21 {
            for x in 14..20 {
                assert!(
                    (alpha[(y * w + x) as usize] - 35.0 / 255.0).abs() < 1e-6,
                    "contrasting fur ({x},{y}) must be preserved"
                );
            }
        }
    }

    #[test]
    fn dev11_fringe_shortage_surfaces_only_when_requested() {
        let img = image::DynamicImage::new_rgb8(32, 32);
        crate::TEST_HEADROOM.with(|room| {
            let before = room.replace(Some(0));
            let (actual, reason) = finish_frame(vec![1.0; 1024], None, &img, true, true);
            let (plain, disabled) = finish_frame(vec![1.0; 1024], None, &img, false, true);
            room.set(before);
            assert_eq!(actual, plain);
            assert!(reason.unwrap().contains("32"));
            assert!(disabled.is_none());
        });
    }

    #[test]
    fn cut_never_increases_opacity_even_after_levels_or_a_second_pass() {
        let source = image::RgbaImage::from_fn(32, 32, |x, _| {
            image::Rgba([214, 52, 33, [0, 64, 128, 255][x as usize % 4]])
        });
        for raw in [false, true] {
            let mut input = image::DynamicImage::ImageRgba8(source.clone());
            for _ in 0..2 {
                let result = finish_frame(vec![1.0; 1024], None, &input, true, raw).0;
                for (p, original) in result.pixels().zip(source.pixels()) {
                    assert_eq!(p[3], original[3]);
                }
                input = image::DynamicImage::ImageRgba8(result);
            }
        }
    }

    #[test]
    fn finish_frame_cleans_haze_before_de_fringe_preventing_color_bleed() {
        let (w, h) = (32u32, 32u32);
        let mut rgb = image::RgbImage::from_pixel(w, h, image::Rgb([255, 255, 255]));
        let mut logits = vec![0.0f32; (w * h) as usize];

        // Colored foreground block [220, 180, 160] on left
        for y in 8..24 {
            for x in 4..12 {
                rgb.put_pixel(x, y, image::Rgb([220, 180, 160]));
                logits[(y * w + x) as usize] = 1.0;
            }
        }
        // Flat white background haze (alpha = 40/255) next to foreground at x=15..24, y=10..22
        for y in 10..22 {
            for x in 15..24 {
                logits[(y * w + x) as usize] = 40.0 / 255.0;
            }
        }

        let dyn_img = image::DynamicImage::ImageRgb8(rgb);
        let rgba = finish_frame(logits, None, &dyn_img, true, true).0;

        for y in 10..22 {
            for x in 15..24 {
                let p = rgba.get_pixel(x, y).0;
                assert_eq!(p[3], 0, "haze alpha at ({x},{y}) must be zeroed before de-fringe");
            }
        }
        // Solid foreground core remains opaque
        assert_eq!(rgba.get_pixel(8, 16).0[3], 255);
    }
}

#[cfg(test)]
mod strip_probe {
    use super::{
        apply_de_fringe, apply_de_fringe_blocks, de_fringe_radius, fringe_plan, live_fringe_plan,
        FringePlan,
    };
    use image::{Rgba, RgbaImage};

    fn sample(width: u32, height: u32) -> RgbaImage {
        let mut img = RgbaImage::new(width, height);
        for (x, y, pixel) in img.enumerate_pixels_mut() {
            let hard = if (y / 512) % 2 == 0 { 250 } else { 10 };
            let soft = if x < width / 2 { 255 } else { 0 };
            *pixel = Rgba([hard, (x % 251) as u8, (y % 241) as u8, soft]);
        }
        img
    }

    #[test]
    fn strips_match_whole_frame() {
        let (width, height) = (48u32, 1600u32);
        let source = sample(width, height);
        let radius = 12usize;
        let mut whole = source.clone();
        apply_de_fringe(&mut whole, radius, true);
        for strip in [128usize, 512usize, height as usize] {
            let mut tiled = source.clone();
            apply_de_fringe_blocks(&mut tiled, radius, FringePlan {
                block: (31, strip as u32), parallel: strip != 128, bytes: 0,
            });
            assert_eq!(
                whole.as_raw(),
                tiled.as_raw(),
                "strip={strip} de-fringe differs from the whole-frame result"
            );
        }
    }

    #[test]
    fn large_fringe_blocks_match_whole_rgba() {
        // Force the production planner to split both axes, regardless of host RAM.
        let (w, h) = (1500, 995);
        let mut whole = RgbaImage::from_fn(w, h, |x, y| {
            Rgba([
                (x % 251) as u8,
                (y % 241) as u8,
                ((x + y) / 11) as u8,
                ((x * 3 + y * 5) % 256) as u8,
            ])
        });
        let mut split = whole.clone();
        let radius = de_fringe_radius(w);
        let plan = live_fringe_plan(w, h, 1 << 30, 40 << 20).unwrap();
        assert!(plan.block.0 < w && plan.block.1 < h);
        apply_de_fringe(&mut whole, radius, true);
        apply_de_fringe_blocks(&mut split, radius, plan);
        let max_error = whole
            .as_raw()
            .iter()
            .zip(split.as_raw())
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        assert_eq!(max_error, Some(0));
    }

    #[test]
    fn fringe_replans_when_runtime_memory_drops() {
        let plan = |mib: u64| live_fringe_plan(4096, 4096, 4 << 30, mib << 20);
        let full = plan(1792u64).unwrap();
        assert!(full.parallel);
        assert_eq!(full.bytes, 1792 << 20);
        let serial = plan(1229).unwrap();
        assert!(!serial.parallel);
        assert_eq!(serial.block, (4096, 4096));
        assert_eq!(serial.bytes, 1024 << 20);
        for mib in [100, 128, 512] {
            let tiled = plan(mib).unwrap();
            assert!(tiled.block.0 < 4096 && tiled.bytes <= mib << 20);
            assert!(tiled.bytes > 64 << 20);
        }
        assert!(plan(64).is_none());
        for (w, h) in [(5000, 1000), (20000, 1000), (4000, 4000), (4096, 40)] {
            let reserved = fringe_plan(w, h, 4 << 30).unwrap();
            for room in [64u64, 128, 200, 400, 1000, 2000].map(|m| m << 20) {
                if let Some(p) = live_fringe_plan(w, h, 4 << 30, room) {
                    assert!(p.bytes <= room.min(reserved.bytes));
                } else {
                    assert!(reserved.bytes > room);
                }
            }
        }
    }

    #[test]
    fn fringe_replanned_blocks_match_the_full_image() {
        let original = RgbaImage::from_fn(540, 327, |x, y| {
            image::Rgba([(x / 3) as u8, (y / 2) as u8, ((x+y) / 4) as u8, ((3*x+y)%256) as u8])
        });
        let radius = de_fringe_radius(540);
        let mut reference = original.clone();
        apply_de_fringe(&mut reference, radius, true);
        for mib in [12u64, 6] {
            let p = live_fringe_plan(540, 327, 1 << 30, mib << 20).unwrap();
            assert_eq!(p.block == original.dimensions(), mib == 12);
            let mut output = original.clone();
            apply_de_fringe_blocks(&mut output, radius, p);
            let delta = reference.as_raw().iter().zip(output.as_raw()).map(|(a,b)| a.abs_diff(*b)).max();
            assert_eq!(delta, Some(0));
        }
    }

    #[test]
    fn fringe_budget_respects_margins_and_short_frames() {
        let budget = 4 << 30;
        assert_eq!(fringe_plan(5000, 100, budget).unwrap().block, (5000, 100));
        assert_eq!(fringe_plan(20000, 1000, budget).unwrap().block.1, 1000);
        for (w, h) in [(20000, 1000), (1000, 20000), (10000, 5000), (8192, 8192)] {
            let plan = fringe_plan(w, h, budget).unwrap();
            assert!(plan.bytes <= (512 << 20) + u64::from(w) * u64::from(h) * 4);
        }
        assert!(fringe_plan(32768, 32768, 256 << 20).is_none());
    }
}

#[cfg(test)]
mod tile_probe {
    use super::{
        edge_tiles, refine_plan, RefinePlan, EDGE_REFINE_MAX_TILES, EDGE_REFINE_MAX_TILES_CPU,
        INPUT_SIZE, TILE_OVERLAP,
    };
    use image::GenericImageView;

    #[test]
    #[ignore = "diagnostic: run with SM_TILE_PROBE set to a cut PNG (alpha = the edge map)"]
    fn report_tiles_needed() {
        let list = match std::env::var("SM_TILE_PROBE") {
            Ok(value) => value,
            Err(_) => return,
        };
        let mut lines: Vec<String> = Vec::new();
        for path in list.split('|') {
            let path = path.trim();
            if path.is_empty() {
                continue;
            }
            let img = match image::open(path) {
                Ok(img) => img,
                Err(err) => {
                    lines.push(format!("{path}: cannot open ({err})"));
                    continue;
                }
            };
            let (w, h) = img.dimensions();
            let small = img
                .resize_exact(INPUT_SIZE as u32, INPUT_SIZE as u32, image::imageops::FilterType::Triangle)
                .to_rgba8();
            let mut coarse = vec![0f32; INPUT_SIZE * INPUT_SIZE];
            for (index, pixel) in small.pixels().enumerate() {
                coarse[index] = pixel.0[3] as f32 / 255.0;
            }
            let picked = edge_tiles(&coarse, w, h, INPUT_SIZE as u32, TILE_OVERLAP);
            lines.push(format!(
                "{w}x{h}  tiles_needed={}  cap={EDGE_REFINE_MAX_TILES}  capped={}",
                picked.len(),
                picked.len() > EDGE_REFINE_MAX_TILES
            ));
            lines.push(format!("  file={path}"));
        }
        let _ = std::fs::write(std::env::temp_dir().join("sm_tile_probe.txt"), lines.join("\n"));
    }

    fn flat_edge(value: f32) -> Vec<f32> {
        vec![value; INPUT_SIZE * INPUT_SIZE]
    }

    #[test]
    fn scale_plan_keeps_native_when_it_fits_the_cap() {
        let picked = match refine_plan(&flat_edge(0.5), 5888, 4416, EDGE_REFINE_MAX_TILES) {
            RefinePlan::Scaled(scale, picked) => {
                assert_eq!(scale, 1, "native scale must win while it fits");
                picked
            }
            _ => panic!("expected a native-scale plan"),
        };
        assert_eq!(picked.len(), 48);
        assert!(picked.iter().any(|(x, y, _)| *x == 0 && *y == 0));
        assert!(picked.iter().any(|(x, y, _)| *x == 4864 && *y == 3392));
    }

    #[test]
    fn scale_plan_steps_down_for_tight_caps() {
        let coarse = flat_edge(0.5);
        for (cap, expected) in [(12usize, 2u32), (4usize, 4u32)] {
            match refine_plan(&coarse, 5888, 4416, cap) {
                RefinePlan::Scaled(scale, picked) => {
                    assert_eq!(scale, expected);
                    assert!(picked.len() <= cap);
                }
                _ => panic!("expected a scaled plan for cap {cap}"),
            }
        }
    }

    #[test]
    fn scale_plan_separates_empty_from_capped() {
        let blank = flat_edge(0.0);
        assert!(matches!(
            refine_plan(&blank, 5888, 4416, EDGE_REFINE_MAX_TILES),
            RefinePlan::Empty
        ));
        assert!(matches!(
            refine_plan(&flat_edge(0.5), 5888, 4416, 0),
            RefinePlan::Capped
        ));
    }

    #[test]
    fn scale_plan_keeps_single_tile_native() {
        match refine_plan(&flat_edge(0.5), 1024, 1024, EDGE_REFINE_MAX_TILES_CPU) {
            RefinePlan::Scaled(scale, picked) => {
                assert_eq!(scale, 1);
                assert_eq!(picked.len(), 1);
            }
            _ => panic!("expected a single native tile"),
        }
    }
}
