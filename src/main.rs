#![cfg_attr(windows, windows_subsystem = "console")]

#[cfg(target_os = "windows")]
#[repr(C)]
#[allow(dead_code)]
struct WinSystemTime {
    w_year: u16,
    w_month: u16,
    w_day_of_week: u16,
    w_day: u16,
    w_hour: u16,
    w_minute: u16,
    w_second: u16,
    w_milliseconds: u16,
}

#[cfg(target_os = "windows")]
extern "C" {
    fn GetDriveTypeW(lpRootPathName: *const u16) -> u32;
    fn GetLocalTime(lpSystemTime: *mut WinSystemTime);
}

#[cfg(target_os = "windows")]
#[repr(C)]
struct WinFileTime {
    dw_low_date_time: u32,
    dw_high_date_time: u32,
}

#[cfg(target_os = "windows")]
#[repr(C)]
struct ByHandleFileInformation {
    dw_file_attributes: u32,
    ft_creation_time: WinFileTime,
    ft_last_access_time: WinFileTime,
    ft_last_write_time: WinFileTime,
    dw_volume_serial_number: u32,
    n_file_size_high: u32,
    n_file_size_low: u32,
    n_number_of_links: u32,
    n_file_index_high: u32,
    n_file_index_low: u32,
}

#[cfg(target_os = "windows")]
#[link(name = "kernel32")]
extern "system" {
    fn MoveFileExW(
        lpExistingFileName: *const u16,
        lpNewFileName: *const u16,
        dwFlags: u32,
    ) -> i32;
    fn CreateFileW(
        lpFileName: *const u16,
        dwDesiredAccess: u32,
        dwShareMode: u32,
        lpSecurityAttributes: *const std::ffi::c_void,
        dwCreationDisposition: u32,
        dwFlagsAndAttributes: u32,
        hTemplateFile: *mut std::ffi::c_void,
    ) -> *mut std::ffi::c_void;
    fn GetFileInformationByHandle(
        hFile: *mut std::ffi::c_void,
        lpFileInformation: *mut ByHandleFileInformation,
    ) -> i32;
    fn CloseHandle(hObject: *mut std::ffi::c_void) -> i32;
}

#[cfg(target_os = "windows")]
fn is_on_removable_drive(path: &Path) -> bool {
    let path = normalize_path(path);
    let path_str = path.to_string_lossy();
    if path_str.len() < 3
        || path_str.as_bytes().get(1) != Some(&b':')
        || path_str.as_bytes().get(2) != Some(&b'\\')
    {
        return false;
    }
    let drive_letter = path_str.chars().next().unwrap();
    let root = format!("{}:\\", drive_letter);
    let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { GetDriveTypeW(wide.as_ptr()) == 2 }
}

#[cfg(target_os = "windows")]
#[repr(C)]
#[allow(dead_code)]
struct MemoryStatusEx {
    dw_length: u32,
    dw_memory_load: u32,
    ull_total_phys: u64,
    ull_avail_phys: u64,
    ull_total_page_file: u64,
    ull_avail_page_file: u64,
    ull_total_virtual: u64,
    ull_avail_virtual: u64,
    ull_avail_extended_virtual: u64,
}

#[cfg(target_os = "windows")]
extern "C" {
    fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
}

fn ram_override_bytes() -> Option<u64> {
    ram_override_from(std::env::var("SEAMAESTRO_RAM_MB").ok())
}

fn ram_override_from(value: Option<String>) -> Option<u64> {
    let text = value?;
    let mb: u64 = text.trim().parse().ok()?;
    if mb == 0 {
        return None;
    }
    Some(mb * 1024 * 1024)
}

#[cfg(target_os = "windows")]
fn windows_memory() -> Option<MemoryStatusEx> {
    let mut st: MemoryStatusEx = unsafe { std::mem::zeroed() };
    st.dw_length = std::mem::size_of::<MemoryStatusEx>() as u32;
    (unsafe { GlobalMemoryStatusEx(&mut st) } != 0).then_some(st)
}

#[cfg(any(windows, test))]
fn available_headroom(total: u64, free: u64, commit: u64) -> u64 {
    const MIB: u64 = 1 << 20;
    // Keep room for Windows. These are currently available bytes, so do not
    // subtract the application's outstanding reservations a second time.
    free.saturating_sub((total / 16).clamp(128 * MIB, 512 * MIB))
        .min(commit.saturating_sub(128 * MIB))
}

fn live_headroom() -> u64 {
    #[cfg(test)]
    if let Some(simulated) = TEST_HEADROOM.with(|h| h.get()) {
        return simulated;
    }
    #[cfg(windows)]
    if let Some(st) = windows_memory() {
        return available_headroom(st.ull_total_phys, st.ull_avail_phys, st.ull_avail_page_file);
    }
    // No live reading: retain all limits from the process budget.
    u64::MAX
}

#[cfg(test)]
thread_local! {
    static TEST_HEADROOM: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

// Poll only at safe work boundaries. Never suspend an active native call
// or wait indefinitely with an image, cache entry or session held.
fn check_running_memory() -> Result<()> {
    wait_for_memory(|| live_headroom() > 0)
}

fn wait_for_memory(mut ready: impl FnMut() -> bool) -> Result<()> {
    for _ in 0..30 {
        if ready() { return Ok(()); }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    anyhow::ensure!(ready(), "{}", msg().err_memory_pressure);
    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) fn usable_ram() -> u64 {
    if let Some(overridden) = ram_override_bytes() {
        return overridden;
    }
    windows_memory().map_or(8 * 1024 * 1024 * 1024, |st| st.ull_avail_phys)
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn usable_ram() -> u64 {
    if let Some(overridden) = ram_override_bytes() {
        return overridden;
    }
    16 * 1024 * 1024 * 1024
}

#[cfg(not(target_os = "windows"))]
fn is_on_removable_drive(_path: &Path) -> bool {
    false
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn path_key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn path_key(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[cfg(windows)]
fn strip_verbatim_prefix(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{}", rest))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p
    }
}

#[cfg(not(windows))]
fn strip_verbatim_prefix(p: PathBuf) -> PathBuf {
    p
}

fn normalize_path(p: &Path) -> PathBuf {
    static CWD: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else if let Some(cwd) = CWD.get_or_init(|| std::env::current_dir().ok()) {
        cwd.join(p)
    } else {
        p.to_path_buf()
    };
    let mut folded = PathBuf::new();
    for component in joined.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                // POSIX resolves the preceding symlink before "..", including
                // when the output filename does not exist yet. Win32 folds
                // these segments lexically before resolving junctions.
                #[cfg(unix)]
                if let Ok(real) = fs::canonicalize(&folded) {
                    folded = real;
                }
                folded.pop();
            }
            other => folded.push(other.as_os_str()),
        }
    }
    let mut tail = Vec::new();
    let mut cur = folded.as_path();
    loop {
        if let Ok(canon) = fs::canonicalize(fs_path(cur)) {
            let mut out = strip_verbatim_prefix(canon);
            for part in tail.into_iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (cur.file_name(), cur.parent()) {
            (Some(name), Some(parent)) => {
                tail.push(name.to_os_string());
                cur = parent;
            }
            _ => return strip_verbatim_prefix(folded),
        }
    }
}

fn normalized_path_key(p: &Path) -> String {
    path_key(&normalize_path(p))
}

fn same_path(a: &Path, b: &Path) -> bool {
    if path_key(a) == path_key(b) {
        return true;
    }
    normalized_path_key(a) == normalized_path_key(b)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileId {
    volume: u64,
    index_high: u64,
    index_low: u64,
}

#[cfg(target_os = "windows")]
fn file_identity(path: &Path) -> std::io::Result<FileId> {
    use std::os::windows::ffi::OsStrExt;
    struct WinHandle(*mut std::ffi::c_void);
    impl Drop for WinHandle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    const FILE_SHARE_ALL: u32 = 0x0000_0001 | 0x0000_0002 | 0x0000_0004;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let invalid_handle = (-1isize) as *mut std::ffi::c_void;

    let path_fs = fs_path(path);
    let wide: Vec<u16> = path_fs
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_ALL,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if raw == invalid_handle || raw.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let handle = WinHandle(raw);
    let mut info: ByHandleFileInformation = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(handle.0, &mut info) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if info.dw_volume_serial_number == 0
        && info.n_file_index_high == 0
        && info.n_file_index_low == 0
    {
        return Err(std::io::Error::other(
            "filesystem did not return a valid file identifier",
        ));
    }
    Ok(FileId {
        volume: u64::from(info.dw_volume_serial_number),
        index_high: u64::from(info.n_file_index_high),
        index_low: u64::from(info.n_file_index_low),
    })
}

#[cfg(not(target_os = "windows"))]
fn file_identity(path: &Path) -> std::io::Result<FileId> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(fs_path(path))?;
    Ok(FileId {
        volume: meta.dev(),
        index_high: 0,
        index_low: meta.ino(),
    })
}

#[cfg(windows)]
fn fs_path(p: &Path) -> PathBuf {
    let raw = p.as_os_str().to_string_lossy().into_owned();
    if raw.starts_with(r"\\?\") {
        return p.to_path_buf();
    }
    let abs = match std::path::absolute(p) {
        Ok(a) => a,
        Err(_) => return p.to_path_buf(),
    };
    let norm = abs.to_string_lossy().into_owned().replace('/', "\\");
    if norm.len() < 248 {
        return p.to_path_buf();
    }
    let out = if let Some(stripped) = norm.strip_prefix("\\\\") {
        format!(r"\\?\UNC\{}", stripped)
    } else {
        format!(r"\\?\{}", norm)
    };
    PathBuf::from(out)
}

#[cfg(not(windows))]
fn fs_path(p: &Path) -> PathBuf {
    p.to_path_buf()
}

fn output_location(path: &Path) -> String {
    normalize_path(path).display().to_string()
}

mod desktop;
mod console;
mod console_text;

mod lang;
mod animation;
mod metadata;
mod encode;
mod decode;
mod jpeg_dct;
mod quarter_turn;
mod rename;
mod max_size;
mod help;
mod util;
mod pdf;
mod svg_pdf;
mod scan;
mod crop;
mod trim;
mod bgcolor;
#[cfg(feature = "bg")]
mod cut;
#[cfg(feature = "bg")]
mod ort_runtime;

use clap::{CommandFactory, FromArgMatches, Parser};
use std::env;
use std::fs;
use std::io::IsTerminal;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::process;
use std::io::Write;
use std::collections::{HashMap, HashSet};
use anyhow::{Context, Result};
use image::imageops::FilterType;
use fast_image_resize::{IntoImageView, ResizeOptions, Resizer};
use rayon::prelude::*;
use unicode_width::UnicodeWidthStr;
use indicatif::{ProgressBar, ProgressStyle};
use encode::{encode_to_vec, set_avif_threads};
use decode::{
    decode_image, is_avif, is_heif, is_raw_bytes, looks_like_svg, mem_budget, parse_svg_for_render,
    probe_dims, raster_need, JxlPrepared, MemBudget, MemPermit, PermitUpgrade,
};
use rename::try_apply_single;
use help::{boxed, pad_right, print_help_table};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

static LANG: RwLock<lang::Lang> = RwLock::new(lang::Lang::En);

fn set_lang(l: lang::Lang) {
    *LANG.write().unwrap() = l;
}

pub(crate) fn msg() -> &'static lang::Messages {
    lang::messages(*LANG.read().unwrap())
}

fn detect_cli_lang(args: &[String]) -> Option<lang::Lang> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--" {
            break;
        }
        if args[i] == "--lang" {
            if let Some(v) = args.get(i + 1) {
                return lang::Lang::from_code(v);
            }
        } else if let Some(v) = args[i].strip_prefix("--lang=") {
            return lang::Lang::from_code(v);
        }
        i += 1;
    }
    None
}

fn should_use_cli(args: &[String]) -> bool {
    for a in args.iter().skip(1) {
        if a == "--" {
            return true;
        }
        if a.starts_with("--") || a == "-h" || a == "-V" {
            return true;
        }
    }
    false
}

// Bare paths still use Explorer/preset handling. Reject unsupported switches
// before an adjacent value can become an input file. Respect the -- boundary.
fn check_short_options(args: &[String]) -> Result<()> {
    for a in args.iter().skip(1).take_while(|s| *s != "--") {
        if !a.starts_with('-') || a.starts_with("--") || matches!(a.as_str(), "-h" | "-V" | "-") {
            continue;
        }
        if !matches!(a.as_str(), "-q" | "-s" | "-f" | "-o") && fs_path(Path::new(a)).exists() {
            continue;
        }
        let option = match a.as_bytes().get(1) {
            Some(b'q') => "--quality",
            Some(b'o') => "--output",
            Some(b's') => "--size",
            Some(b'f') => "--format",
            _ => "--help",
        };
        anyhow::bail!("⚠ {a} → {option}");
    }
    Ok(())
}

fn cli_command() -> clap::Command {
    let lang = *LANG.read().unwrap();
    let cmd = Cli::command().override_help(help::manual(lang, cfg!(feature = "bg"), false));
    #[cfg(not(feature = "bg"))]
    let cmd = cmd
            .mut_arg("cut", |a| a.hide(true))
            .mut_arg("ep", |a| a.hide(true))
            .mut_arg("threads", |a| a.hide(true))
            .mut_arg("de_fringe", |a| a.hide(true))
            .mut_arg("soft", |a| a.hide(true))
            .mut_arg("hard", |a| a.hide(true))
            .mut_arg("nocut", |a| a.hide(true))
            .mut_arg("tile", |a| a.hide(true))
            .mut_arg("no_refine", |a| a.hide(true));
    cmd
}

static SHANTY_IDX: AtomicUsize = AtomicUsize::new(0);
fn next_shanty() -> &'static str {
    let i = SHANTY_IDX.fetch_add(1, Ordering::Relaxed);
    let s = msg().shanties;
    s[i % s.len()]
}

static HAD_ERRORS: AtomicBool = AtomicBool::new(false);
static PARTIAL_OUTPUTS: Mutex<std::collections::BTreeMap<PathBuf, std::collections::BTreeSet<String>>> =
    Mutex::new(std::collections::BTreeMap::new());

fn note_partial_output(path: &Path, warning: String) {
    HAD_ERRORS.store(true, Ordering::Relaxed);
    PARTIAL_OUTPUTS.lock().unwrap_or_else(|e| e.into_inner())
        .entry(path.to_owned()).or_default().insert(warning);
}

fn note_skipped_stage(path: Option<&Path>, reason: &str) {
    let path = path.unwrap_or(Path::new("-"));
    note_partial_output(path, format!("{} — {reason}\n    {}", path.display(), msg().note_mem_skip));
}

// Keep the reason in the same progress message, including the final --max pass.
fn file_remark(path: &Path, pct: f64, config: &Config) -> String {
    if (config.crop || config.scan || config.cut || config.format == ImageFormat::Pdf) && HAD_ERRORS.load(Ordering::Relaxed) {
        let partial = PARTIAL_OUTPUTS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(warnings) = partial.get(path) {
            return warnings.iter().map(|w| format!("\n  ⚠ {w}")).collect();
        }
    }
    let m = msg();
    let remark = if pct < 20.0 { m.remark_great }
        else if pct < 50.0 { m.remark_good }
        else if pct < 80.0 { m.remark_ok }
        else if pct < 100.0 { m.remark_bail }
        else { m.remark_gain };
    remark.to_string()
}

fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_string()
    }
}

fn run_safely<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(p) => Err(anyhow::anyhow!("{}", panic_message(p))),
    }
}

// ── CLI ───────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum EpChoice {
    #[clap(name = "auto")] Auto,
    #[clap(name = "cpu")] Cpu,
    #[clap(name = "dml")] Dml,
}

#[derive(Parser)]
#[command(
    name = "SeaMaestro",
    version
)]
struct Cli {
    #[arg(long)]
    video: bool,
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=30))]
    fps: Option<u8>,
    #[arg(long, value_name = "FACTOR")]
    speed: Option<String>,
    #[arg(long, value_name = "TIME")]
    start: Option<String>,
    #[arg(long, value_name = "TIME|all")]
    duration: Option<String>,
    #[arg(long)]
    animate: bool,
    #[arg(long, value_name = "MS", value_parser = clap::value_parser!(u32).range(1..=655350))]
    delay: Option<u32>,
    #[arg(long = "loop", value_name = "N")]
    plays: Option<u16>,
    #[arg(long, alias = "extract-frames")]
    frames: bool,
    #[arg(long, help_heading = "RESIZE")]
    size: Option<String>,
    #[arg(long, value_name = "SIZE", help_heading = "RESIZE")]
    max: Option<String>,
    #[arg(long, default_value_t = 300, help_heading = "PRINT",
          help = "DPI written into the file when a print size in cm/mm is used: w20cm, w200mm, h10cm (default 300)")]
    dpi: u32,
    #[arg(long, default_value_t = 85, value_parser = clap::value_parser!(u8).range(1..=100), help_heading = "RESIZE")]
    quality: u8,
    #[arg(long, value_enum, ignore_case = true, help_heading = "RESIZE")]
    format: Option<ImageFormat>,
    #[arg(long, help_heading = "RESIZE")]
    bw: bool,
    #[arg(long, help_heading = "RESIZE")]
    lossless: bool,
    #[arg(long, help_heading = "RESIZE")]
    baseline: bool,
    #[arg(long, hide = true)]
    progressive: bool,
    #[arg(long, help_heading = "RESIZE")]
    sharpen: bool,
    #[arg(long, help_heading = "RESIZE")]
    scan: bool,
    #[arg(long, help_heading = "RESIZE")]
    crop: bool,
    #[arg(
        long,
        num_args = 0..=1,
        default_missing_value = "2%",
        require_equals = true,
        value_name = "MARGIN",
        help_heading = "RESIZE"
    )]
    trim: Option<String>,
    #[arg(long = "nopause", alias = "no-pause", help_heading = "MISC")]
    no_pause: bool,
    #[arg(long = "norefine", alias = "no-refine", help_heading = "CUT")]
    no_refine: bool,
    #[arg(long = "name", help_heading = "MISC")]
    name: bool,
    #[arg(long = "profile", hide = true, help_heading = "MISC")]
    profile: bool,
    #[arg(long, help_heading = "MISC")]
    output: Option<String>,
    #[arg(long, help_heading = "MISC")]
    shanty: bool,
    #[arg(long = "exif", alias = "keep-exif", help_heading = "MISC")]
    keep_exif: bool,
    #[arg(long, help_heading = "MISC")]
    merge: bool,
    #[arg(long, help_heading = "CUT")]
    cut: bool,
    #[arg(long, value_enum, default_value_t = EpChoice::Auto, help_heading = "CUT")]
    ep: EpChoice,
    #[arg(long, default_value_t = 0, help_heading = "CUT")]
    threads: usize,
    #[arg(long = "plain", alias = "no-de-fringe", action = clap::ArgAction::SetFalse, help_heading = "CUT")]
    de_fringe: bool,
    #[arg(long = "soft", alias = "raw-alpha", conflicts_with = "hard", help_heading = "CUT")]
    soft: bool,
    #[arg(long = "hard", alias = "alpha-levels", help_heading = "CUT")]
    hard: bool,
    #[arg(long = "nocut", help_heading = "CUT")]
    nocut: bool,
    #[arg(long, help_heading = "CUT")]
    tile: bool,
    #[arg(long, value_name = "COLOR", help_heading = "CUT")]
    bg: Option<String>,
    #[arg(long, value_name = "DIR", help_heading = "MISC")]
    preview: Option<String>,
    #[arg(long, help = "Language code: en, ru, uk, de, es, fr, el, fil", help_heading = "MISC")]
    lang: Option<String>,
    #[arg(help_heading = "INPUT")]
    files: Vec<String>,
}

// ── Config ────────────────────────────────────────────────────

#[derive(Clone)]
#[allow(dead_code)]
pub(crate) struct Config {
    motion: animation::Options,
    pub(crate) lang: lang::Lang,
    target_size: Option<Size>,
    pub(crate) quality: u8,
    pub(crate) quality_explicit: bool,
    pub(crate) max_bytes: Option<u64>,
    pub(crate) format: ImageFormat,
    grayscale: bool,
    pub(crate) lossless: bool,
    pub(crate) baseline: bool,
    pub(crate) progressive: bool,
    sharpen: bool,
    scan: bool,
    crop: bool,
    pub(crate) trim: Option<trim::TrimMargin>,
    pub(crate) trim_pad_scale: Option<f64>,
    no_pause: bool,
    output: Option<String>,
    shanty: bool,
    keep_exif: bool,
    merge: bool,
    missing_pages: std::sync::Arc<HashMap<String, usize>>,
    output_is_dir: bool,
    menu_job: bool,
    pub(crate) cut: bool,
    #[cfg(feature = "bg")]
    cut_progress: Option<(ProgressBar, usize)>,
    pub(crate) ep: u8,
    pub(crate) threads: usize,
    pub(crate) de_fringe: bool,
    pub(crate) raw_alpha: bool,
    pub(crate) tile: bool,
    pub(crate) no_refine: bool,
    pub(crate) keep_names: bool,
    pub(crate) profile: bool,
    pub(crate) bg_color: Option<String>,
    pub(crate) preview_dir: Option<String>,
    pub(crate) dpi: u32,
    pub(crate) print_w_cm: Option<f64>,
    pub(crate) print_h_cm: Option<f64>,
}

impl Config {
    fn allows_explicit_replace(&self) -> bool {
        !self.menu_job && self.output.is_some() && !self.output_is_dir
    }

    fn explicit_output_file(&self) -> Option<&Path> {
        if self.allows_explicit_replace() {
            self.output.as_deref().map(Path::new)
        } else {
            None
        }
    }

    fn output_dir(&self) -> Option<&Path> {
        if self.output_is_dir {
            self.output.as_deref().map(Path::new)
        } else {
            None
        }
    }
}

#[derive(Clone)]
pub(crate) enum Size {
    Width(u32),
    Height(u32),
    LongEdge(u32),
    MaxLongEdge(u32),
    Dimensions(u32, u32),
    Percent(f64),
}

fn cm_to_px(cm: f64, dpi: u32) -> u32 {
    let px = (cm / 2.54 * dpi as f64).round();
    if px.is_finite() && px >= 1.0 {
        px as u32
    } else {
        1
    }
}

pub(crate) fn resolve_print(config: &mut Config) -> Result<()> {
    if config.print_w_cm.is_none() && config.print_h_cm.is_none() {
        return Ok(());
    }
    let dpi = config.dpi.max(1);
    let size = match (config.print_w_cm, config.print_h_cm) {
        (Some(w), Some(h)) => Size::Dimensions(cm_to_px(w, dpi), cm_to_px(h, dpi)),
        (Some(w), None) => Size::Width(cm_to_px(w, dpi)),
        (None, Some(h)) => Size::Height(cm_to_px(h, dpi)),
        (None, None) => return Ok(()),
    };
    config.target_size = Some(size);
    Ok(())
}

fn is_size_token(part: &str) -> bool {
    let t = part.to_lowercase();
    if let Some(rest) = t.strip_prefix('w').or_else(|| t.strip_prefix('h')) {
        if let Some(num) = rest.strip_suffix("cm").or_else(|| rest.strip_suffix("mm")) {
            return !num.is_empty() && num.chars().all(|c| c.is_ascii_digit() || c == '.');
        }
        return rest.parse::<u32>().map(|v| v > 0).unwrap_or(false);
    }
    if let Some(rest) = t.strip_prefix('l') {
        return rest.parse::<u32>().map(|v| v > 0).unwrap_or(false);
    }
    if let Some((w, h)) = t.split_once('x') {
        return w.parse::<u32>().is_ok() && h.parse::<u32>().is_ok();
    }
    if let Some(num) = t
        .strip_suffix("pct")
        .or_else(|| t.strip_suffix('p'))
        .or_else(|| t.strip_suffix('%'))
    {
        return num.parse::<f64>().map(|v| v > 0.0 && v <= 200.0).unwrap_or(false);
    }
    t.parse::<u32>().map(|v| v > 0).unwrap_or(false)
}

fn expand_size_part(part: &str) -> Option<Vec<String>> {
    if is_size_token(part) {
        return Some(vec![part.to_string()]);
    }
    let mut rest = part;
    let mut out = Vec::new();
    while !rest.is_empty() {
        let (token, next) = rename::try_match_at_start(rest)?;
        if !is_size_token(token) {
            return None;
        }
        out.push(token.to_string());
        rest = next;
    }
    if out.len() > 1 {
        Some(out)
    } else {
        None
    }
}

fn apply_size_spec(config: &mut Config, spec: &str) -> Result<bool> {
    let mut scratch = config.clone();
    scratch.target_size = None;
    scratch.print_w_cm = None;
    scratch.print_h_cm = None;
    let mut parts: Vec<String> = Vec::new();
    for part in spec.split(['_', ',', ';', ' ']).filter(|p| !p.is_empty()) {
        match expand_size_part(part) {
            Some(mut expanded) => parts.append(&mut expanded),
            None => return Ok(false),
        }
    }
    if parts.is_empty() {
        return Ok(false);
    }
    let mut applied = false;
    for part in parts {
        let lower = part.to_lowercase();
        let is_print_unit = lower.ends_with("cm") || lower.ends_with("mm");
        if lower.starts_with('w') && is_print_unit && scratch.print_w_cm.is_some() {
            return Ok(false);
        }
        if lower.starts_with('h') && is_print_unit && scratch.print_h_cm.is_some() {
            return Ok(false);
        }
        let before = scratch.target_size.clone();
        if !try_apply_single(&mut scratch, &part) {
            return Ok(false);
        }
        let part_is_w = lower.starts_with('w');
        let part_is_h = lower.starts_with('h');
        if before.is_some() && scratch.target_size.is_some() {
            let paired = match (&before, &scratch.target_size) {
                (Some(Size::Width(_)), Some(Size::Dimensions(_, _))) => part_is_h,
                (Some(Size::Height(_)), Some(Size::Dimensions(_, _))) => part_is_w,
                _ => false,
            };
            if !paired {
                if scratch.print_w_cm.is_some() || scratch.print_h_cm.is_some() {
                    anyhow::bail!("{}", msg().err_print_with_size);
                }
                return Ok(false);
            }
        }
        applied = true;
    }
    if applied
        && (scratch.print_w_cm.is_some() || scratch.print_h_cm.is_some())
        && scratch.target_size.is_some()
    {
        anyhow::bail!("{}", msg().err_print_with_size);
    }
    if applied {
        *config = scratch;
    }
    Ok(applied)
}

#[derive(Debug, Clone, Copy, PartialEq, clap::ValueEnum)]
pub(crate) enum ImageFormat {
    #[clap(name = "webp")] WebP,
    #[clap(name = "jpeg", alias = "jpg")] Jpeg,
    #[clap(name = "avif")] Avif,
    #[clap(name = "png", alias = "apng")] Png,
    #[clap(name = "ico")] Ico,
    #[clap(name = "tiff", alias = "tif")] Tiff,
    #[clap(name = "qoi")] Qoi,
    #[clap(name = "bmp")] Bmp,
    #[clap(name = "gif")] Gif,
    #[clap(name = "jxl")] Jxl,
    #[clap(name = "pdf")] Pdf,
}

impl ImageFormat {
    fn extension(&self) -> &str {
        match self {
            ImageFormat::WebP => "webp",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Avif => "avif",
            ImageFormat::Png => "png",
            ImageFormat::Ico => "ico",
            ImageFormat::Tiff => "tiff",
            ImageFormat::Qoi => "qoi",
            ImageFormat::Bmp => "bmp",
            ImageFormat::Gif => "gif",
            ImageFormat::Jxl => "jxl",
            ImageFormat::Pdf => "pdf",
        }
    }
    fn from_str(s: &str) -> Option<Self> {
        match s {
            "webp" => Some(ImageFormat::WebP),
            "jpeg" | "jpg" => Some(ImageFormat::Jpeg),
            "avif" => Some(ImageFormat::Avif),
            "png" | "apng" => Some(ImageFormat::Png),
            "ico" => Some(ImageFormat::Ico),
            "tiff" | "tif" => Some(ImageFormat::Tiff),
            "qoi" => Some(ImageFormat::Qoi),
            "bmp" => Some(ImageFormat::Bmp),
            "gif" => Some(ImageFormat::Gif),
            "jxl" => Some(ImageFormat::Jxl),
            "pdf" => Some(ImageFormat::Pdf),
            _ => None,
        }
    }
    fn is_lossless(&self) -> bool {
        matches!(self, ImageFormat::Png | ImageFormat::Ico | ImageFormat::Qoi | ImageFormat::Bmp | ImageFormat::Gif | ImageFormat::Tiff)
    }
    fn carries_alpha(&self) -> bool {
        !matches!(self, ImageFormat::Jpeg | ImageFormat::Pdf)
    }
    fn preserves_16bit(&self) -> bool {
        matches!(self, ImageFormat::Png | ImageFormat::Tiff)
    }
}

// ── InputEntry ────────────────────────────────────────────────

#[derive(Clone)]
struct InputEntry {
    file: PathBuf,
    root: PathBuf,
    direct_file: bool,
}

impl InputEntry {
    // Merge and animation group by immediate parent, not the selected tree root.
    fn album_key(&self) -> String {
        normalized_path_key(self.file.parent().unwrap_or(Path::new(".")))
    }
}

// ── main / run ────────────────────────────────────────────────

fn main() -> std::process::ExitCode {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(s) = info.payload().downcast_ref::<&str>() {
            if *s == "jpeg_fatal_error" {
                return;
            }
        }
        if let Some(s) = info.payload().downcast_ref::<String>() {
            let _ = writeln!(std::io::stderr(), "SeaMaestro internal error: {s}");
            return;
        }
        default_hook(info);
    }));

    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let _ = rayon::ThreadPoolBuilder::new().num_threads(cpus).build_global();
    match run() {
        Ok(config) => {
            report_partial_outputs();
            if !config.no_pause && !animation::video::cancelled() && std::io::stdin().is_terminal() {
                pause();
            }
            if HAD_ERRORS.load(Ordering::Relaxed) {
                std::process::ExitCode::FAILURE
            } else {
                std::process::ExitCode::SUCCESS
            }
        }
        Err(e) => {
            eprintln!("  {} {:#}", msg().mayday_captain, e);
            if !pause_is_disabled() && !animation::video::cancelled() && std::io::stdin().is_terminal() {
                pause();
            }
            std::process::ExitCode::FAILURE
        }
    }
}

fn report_partial_outputs() {
    let mut partial = PARTIAL_OUTPUTS.lock().unwrap_or_else(|e| e.into_inner());
    if !partial.is_empty() {
        eprintln!("  ⚠ {} · {}", msg().partial_operations, partial.values().map(|set| set.len()).sum::<usize>());
        for warning in partial.values().flatten() {
            eprintln!("  ⚠ {warning}");
        }
    }
    partial.clear();
}

fn pause_is_disabled() -> bool {
    if Config::from_exe_name().map(|c| c.no_pause).unwrap_or(false) {
        return true;
    }
    pause_flag_in_args(env::args())
}

fn pause_flag_in_args<I: Iterator<Item = String>>(args: I) -> bool {
    args.filter(|arg| arg.starts_with('-')).any(|arg| {
        let arg = arg.trim_start_matches('-');
        arg == "nopause" || arg == "no-pause" || arg == "nopause=true" || arg == "no-pause=true"
    })
}

fn pause() {
    eprintln!("\n  {}", msg().press_enter);
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
}

fn normalize_oneline_args(args: Vec<String>) -> Vec<String> {
    normalize_oneline_args_with_exists(args, |p| fs_path(Path::new(p)).exists())
}

fn normalize_oneline_args_with_exists(
    args: Vec<String>,
    mut path_exists: impl FnMut(&str) -> bool,
) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0usize;
    let mut after_sep = false;
    while i < args.len() {
        let a = &args[i];
        if after_sep {
            out.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" {
            after_sep = true;
            out.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--trim" {
            if let Some(next) = args.get(i + 1) {
                if !path_exists(next) && trim::is_cli_trim_value(next) {
                    out.push(format!("--trim={}", next));
                    i += 2;
                    continue;
                }
            }
            out.push(a.clone());
            i += 1;
            continue;
        }
        if let Some(body) = a.strip_prefix("--") {
            if !body.is_empty() && !body.contains('=') {
                let mut matched = None;
                for key in ["bg", "ep", "threads", "max", "trim", "delay", "loop", "fps", "speed"] {
                    if let Some(rest) = body.strip_prefix(key) {
                        if !rest.is_empty() {
                            matched = Some(format!("--{}={}", key, rest));
                            break;
                        }
                    }
                }
                if let Some(rewritten) = matched {
                    out.push(rewritten);
                    i += 1;
                    continue;
                }
            }
        }
        out.push(a.clone());
        i += 1;
    }
    out
}

pub(crate) fn config_default() -> Config {
    Config {
        motion: animation::Options::default(),
        lang: lang::Lang::En,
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
        raw_alpha: rename::SOFT_ALPHA_DEFAULT,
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

fn validate_cut_provider(config: &Config) -> Result<()> {
    if config.motion.provider_named && (!config.cut || !cfg!(feature = "bg")) {
        anyhow::bail!("{}", msg().err_ep_requires_cut);
    }
    Ok(())
}

fn validate_jpeg_mode(config: &Config) -> Result<()> {
    if !config.baseline {
        return Ok(());
    }
    let m = msg();
    if config.progressive {
        anyhow::bail!("{}", m.err_jpeg_mode.replacen("{}", "--progressive", 1));
    }
    if config.lossless {
        anyhow::bail!("{}", m.err_jpeg_mode.replacen("{}", "--lossless", 1));
    }
    if !matches!(config.format, ImageFormat::Jpeg | ImageFormat::Pdf) {
        let fmt = if config.motion.apng { "APNG".into() } else { config.format.extension().to_uppercase() };
        anyhow::bail!("{}", m.err_baseline_format.replacen("{}", &fmt, 1));
    }
    Ok(())
}

pub(crate) fn validate_max_config(config: &Config) -> Result<()> {
    if config.max_bytes.is_none() {
        return Ok(());
    }
    if config.cut {
        anyhow::bail!("{}", msg().err_max_with_cut);
    }
    if config.print_w_cm.is_some() || config.print_h_cm.is_some() {
        anyhow::bail!("{}", msg().err_max_with_print);
    }
    let is_pdf = config.merge || config.format == ImageFormat::Pdf;
    if is_pdf && (config.lossless || (config.quality_explicit && config.quality == 100)) {
        anyhow::bail!("{}", msg().err_max_pdf_lossless);
    }
    Ok(())
}

fn apply_cli_flags(config: &mut Config, cli: &Cli, matches: &clap::ArgMatches) -> Result<bool> {
    let vs = |name: &str| {
        matches.value_source(name) == Some(clap::parser::ValueSource::CommandLine)
    };

    config.motion.video.arguments(cli)?;
    config.motion.animate |= cli.animate;
    config.motion.frames |= cli.frames;
    config.motion.delay = cli.delay.or(config.motion.delay);
    config.motion.plays = cli.plays.or(config.motion.plays);
    config.motion.explicit_cut |= cli.cut;
    config.motion.cut_options |= ["soft","hard","de_fringe","ep","threads","tile","no_refine"].into_iter().any(vs);
    if vs("dpi") {
        config.motion.dpi = true;
        if cli.dpi < 1 || cli.dpi > 10_000 {
            anyhow::bail!("{}", msg().err_dpi_range.replacen("{}", &cli.dpi.to_string(), 1));
        }
        config.dpi = cli.dpi;
    }
    resolve_print(config)?;

    if vs("quality") {
        config.quality = cli.quality;
        config.quality_explicit = true;
    }
    if vs("max") {
        if let Some(ref raw) = cli.max {
            config.max_bytes = Some(max_size::parse_max_size(raw)?);
        }
    }
    if vs("bw") {
        config.grayscale = cli.bw;
    }
    if vs("lossless") {
        config.lossless = cli.lossless;
    }
    if vs("baseline") {
        config.baseline = cli.baseline;
    }
    if vs("progressive") {
        config.progressive = cli.progressive;
    }
    if vs("sharpen") {
        config.sharpen = cli.sharpen;
    }
    if vs("scan") {
        config.scan = cli.scan;
    }
    if vs("crop") {
        config.crop = cli.crop;
    }
    if vs("trim") {
        if let Some(ref raw) = cli.trim {
            config.trim = Some(trim::parse_trim_margin(raw)?);
        }
    }
    if vs("no_pause") {
        config.no_pause = cli.no_pause;
    }
    if vs("shanty") {
        config.shanty = cli.shanty;
    }
    if vs("keep_exif") {
        config.keep_exif = cli.keep_exif;
    }
    if vs("merge") {
        config.merge = cli.merge;
    }
    if vs("output") {
        config.output = cli.output.clone();
    }
    if vs("preview") {
        config.preview_dir = cli.preview.clone();
    }
    if vs("cut") || vs("nocut") {
        config.cut = cli.cut && !cli.nocut;
        if cli.nocut {
            config.motion.explicit_cut = false;
        }
    }
    if vs("tile") {
        config.tile = cli.tile;
    }
    if vs("de_fringe") {
        config.de_fringe = cli.de_fringe;
    }
    if vs("hard") {
        config.raw_alpha = false;
    } else if vs("soft") {
        config.raw_alpha = true;
    }
    if vs("no_refine") {
        config.no_refine = cli.no_refine;
    }
    if vs("name") {
        config.keep_names = cli.name;
    }
    if vs("profile") {
        config.profile = cli.profile;
    }
    if vs("bg") {
        config.bg_color = cli.bg.clone();
    }
    if vs("ep") {
        config.motion.provider_named = true;
        config.ep = match cli.ep {
            EpChoice::Cpu => 1,
            EpChoice::Dml => 2,
            EpChoice::Auto => 0,
        };
    }
    if vs("threads") {
        config.threads = cli.threads;
    }
    let format_set = vs("format");
    if format_set {
        config.motion.named = true;
        config.motion.apng = matches.get_raw("format").and_then(|mut it| it.next())
            .is_some_and(|s| s.eq_ignore_ascii_case("apng"));
        if let Some(f) = cli.format {
            config.format = f;
        }
    }
    Ok(format_set)
}

fn print_drop_help(exe_path: &Path) {
    if !desktop::packaged() {
        let exe_name = exe_path.file_name().unwrap_or_default().to_string_lossy();
        eprintln!("  {}", msg().drop_onto.replacen("{}", &exe_name, 1));
    }
    print_help_table();
    eprintln!();
}

fn run() -> Result<Config> {
    HAD_ERRORS.store(false, Ordering::Relaxed);
    let args = normalize_oneline_args(env::args().collect());

    let detected = detect_cli_lang(&args).unwrap_or_else(|| {
        let stem = env::current_exe()
            .ok()
            .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let preferred = lang::preference().unwrap_or_default();
        let by_stem = lang::Lang::detect(&stem);
        if matches!(by_stem, lang::Lang::En) {
            Config::from_stem_with_language(&stem, preferred)
                .map(|c| c.lang)
                .unwrap_or_else(|_| rename::lang_from_glued_stem(&stem).unwrap_or(preferred))
        } else {
            by_stem
        }
    });
    set_lang(detected);

    check_short_options(&args)?;
    let use_cli = should_use_cli(&args) || (args.len() == 1 && desktop::redirected_input());

    if use_cli {
        let matches = cli_command().get_matches_from(&args);
        let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
        let detected = cli.lang.as_deref().and_then(lang::Lang::from_code).unwrap_or(detected);
        set_lang(detected);
        let mut config = match env::current_exe()
            .ok()
            .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        {
            Some(stem) => Config::from_stem(&stem)?,
            None => config_default(),
        };
        config.lang = detected;

        let format_set = apply_cli_flags(&mut config, &cli, &matches)?;
        if !format_set {
            rename::apply_cut_format_default(&mut config);
        }
        let unknown = rename::ignored_tokens();
        if !unknown.is_empty() {
            eprintln!("  {}", msg().note_unknown_tokens.replacen("{}", &unknown.join(", "), 1));
        }
        if let Some(ref s) = cli.size {
            config.target_size = None;
            config.print_w_cm = None;
            config.print_h_cm = None;
            if s == "42" {
                eprintln!("  {}", msg().the_answer);
                config.target_size = Some(Size::LongEdge(42));
            } else if s == "666" {
                eprintln!("  {}", msg().kraken);
                config.target_size = Some(Size::LongEdge(666));
            } else if s == "0" {
                config.target_size = None;
            } else if let Ok(w) = s.parse::<u32>() {
                config.target_size = Some(Size::LongEdge(w));
            } else if !apply_size_spec(&mut config, s)? {
                eprintln!("  {}", msg().invalid_size.replacen("{}", s, 1));
                process::exit(1);
            }
        }
        resolve_print(&mut config)?;
        validate_cut_provider(&config)?;
        animation::resolve_merge(&mut config)?;
        if config.merge || config.motion.named || config.progressive || config.lossless {
            validate_jpeg_mode(&config)?;
        }
        if config.cut && !config.format.carries_alpha() && config.bg_color.is_none() {
            config.bg_color = Some("white".to_string());
            eprintln!("  {}", msg().note_drop_bg_white);
        }
        validate_max_config(&config)?;

        let mut collected = collect_input_files(&cli.files, &mut config)?;
        if config.motion.video.enabled && cli.files.is_empty() {
            // A bare EXE still requires --video. Only a video preset can
            // promise conversion when the user drops a file on the EXE.
            animation::video::show_help(&mut config, None);
            return Ok(config);
        }
        if collected.error_count != 0 {
            HAD_ERRORS.store(true, Ordering::Relaxed);
        }
        let mut stdin_buf: Option<Vec<u8>> = None;
        let mut stdin_permit: Option<MemPermit<'static>> = None;
        if collected.supplied_count == 0
            && collected.entries.is_empty()
            && !std::io::stdin().is_terminal() {
                let budget = mem_budget();
                let mut permit = MemPermit { budget, need: 0 };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 64 * 1024];
                let mut total: u64 = 0;
                loop {
                    let n = std::io::stdin().read(&mut chunk)?;
                    if n == 0 {
                        break;
                    }
                    total += n as u64;
                    if total > MAX_INPUT_SIZE {
                        anyhow::bail!("{}", msg().err_too_large.replacen("{}", "<stdin>", 1));
                    }
                    if !budget.try_acquire(n as u64) {
                        anyhow::bail!(
                            "{}",
                            msg().err_mem_file_too_large
                                .replacen("{}", &(total / (1024 * 1024)).to_string(), 1)
                                .replacen("{}", &(crate::decode::budget_total() / (1024 * 1024)).to_string(), 1)
                        );
                    }
                    permit.need += n as u64;
                    buf.extend_from_slice(&chunk[..n]);
                }
                if !buf.is_empty() {
                    stdin_permit = Some(permit);
                    stdin_buf = Some(buf);
                }
            }
        if let Some(data) = &stdin_buf {
            animation::check_stdin(&config, data)?;
        }
        if collected.supplied_count > 0 {
            if animation::dispatch(&mut collected, &mut config)? {
                return Ok(config);
            }
            resolve_invocation_output(&mut config, &collected)?;
            if let Some(path) = config.explicit_output_file() {
                validate_file_format(&config, path)?;
            }
        }
        validate_jpeg_mode(&config)?;
        if collected.entries.is_empty() && stdin_buf.is_none() {
            eprintln!("  {}", msg().no_input_files);
            eprintln!("  {}\n", msg().drop_hint);
            HAD_ERRORS.store(true, Ordering::Relaxed);
            return Ok(config);
        }
        if config.max_bytes.is_some() && stdin_buf.is_some() {
            anyhow::bail!("{}", msg().err_max_with_stdin);
        }
        if stdin_buf.is_some() {
            if let Some(raw_out) = config.output.as_deref() {
                validate_stdin_output_target(raw_out)?;
                validate_file_format(&config, Path::new(raw_out))?;
            }
        }
        #[cfg(not(feature = "bg"))]
        if config.cut {
            eprintln!("  {}\n", msg().err_cut_unsupported);
            HAD_ERRORS.store(true, Ordering::Relaxed);
            return Ok(config);
        }
        if let Some(text) = cut_format_error(&config) {
            eprintln!("  {}\n", text);
            HAD_ERRORS.store(true, Ordering::Relaxed);
            return Ok(config);
        }
        if let Some(note) = cut_order_note(&config) {
            eprintln!("  {}\n", note);
        }
        banner(&config);
        if let Some(buf) = stdin_buf {
            #[cfg(feature = "bg")]
            if config.cut {
                cut::init_ort()?;
            }
            let held = stdin_permit.as_ref();
            if config.output.is_none() {
                run_safely(|| process_and_write_stdout(&buf, &config, held))?;
            } else {
                let out = PathBuf::from(config.output.as_deref().unwrap());
                if let Some(parent) = out.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(fs_path(parent))
                            .with_context(|| msg().err_mkdir.replacen("{}", &parent.display().to_string(), 1))?;
                    }
                }
                let bytes = run_safely(|| process_bytes(&buf, &config, held))?;
                atomic_write(&out, &bytes)?;
            }
        } else {
            process_all(collected.entries, &config, collected.error_count);
        }
        return Ok(config);
    }

    // ── Exe rename / symlink mode ─────────────────────────────

    let exe_path = env::current_exe()?;
    let stem = exe_path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();

    if !stem.contains("SeaMaestro") {
        #[cfg(target_os = "windows")] {
            eprintln!("{}", boxed(msg().rename_windows));
        }
        #[cfg(not(target_os = "windows"))] {
            eprintln!("{}", boxed(msg().rename_linux));
        }
        return Ok(config_default());
    }

    let parsed = Config::from_stem_with_language(&stem, detected);
    if args.len() == 1 && !parsed.as_ref().is_ok_and(|c| c.no_pause)
        && std::io::stdin().is_terminal() && std::io::stdout().is_terminal() && std::io::stderr().is_terminal()
    {
        return console::start(detected, &stem, parsed.ok());
    }
    let mut config = parsed?;
    rename::apply_cut_format_default(&mut config);
    set_lang(config.lang);
    validate_cut_provider(&config)?;
    animation::resolve_merge(&mut config)?;
    validate_max_config(&config)?;
    let collected = collect_input_files(&args[1..], &mut config)?;
    run_files(config, collected, (args.len() == 1).then_some(exe_path.as_path()))
}

fn run_files(mut config: Config, mut collected: CollectedInputs, help: Option<&Path>) -> Result<Config> {
    if collected.error_count != 0 {
        HAD_ERRORS.store(true, Ordering::Relaxed);
    }
    let unknown = rename::ignored_tokens();
    if !unknown.is_empty() {
        eprintln!("  {}", msg().note_unknown_tokens.replacen("{}", &unknown.join(", "), 1));
    }
    if config.motion.video.enabled && help.is_some() {
        animation::video::show_help(&mut config, help);
        return Ok(config);
    }
    if (config.motion.video.enabled || !collected.entries.is_empty()) && animation::dispatch(&mut collected, &mut config)? {
        return Ok(config);
    }
    validate_jpeg_mode(&config)?;
    if config.cut && !config.format.carries_alpha() && config.bg_color.is_none() {
        config.bg_color = Some("white".to_string());
        eprintln!("  {}", msg().note_drop_bg_white);
    }
    #[cfg(not(feature = "bg"))]
    if config.cut {
        eprintln!("  {}\n", msg().err_cut_unsupported);
        HAD_ERRORS.store(true, Ordering::Relaxed);
        return Ok(config);
    }
    if let Some(text) = cut_format_error(&config) {
        eprintln!("  {}\n", text);
        HAD_ERRORS.store(true, Ordering::Relaxed);
        return Ok(config);
    }
    if let Some(note) = cut_order_note(&config) {
        eprintln!("  {}\n", note);
    }
    banner(&config);

    if let Some(path) = help {
        print_drop_help(path);
        return Ok(config);
    }

    if collected.entries.is_empty() {
        eprintln!("  {}", msg().no_valid_files);
        HAD_ERRORS.store(true, Ordering::Relaxed);
        return Ok(config);
    }

    process_all(collected.entries, &config, collected.error_count);
    Ok(config)
}

// ── collect_input_files & invocation output resolution ───────

struct CollectedInputs {
    entries: Vec<InputEntry>,
    supplied_count: usize,
    any_dir_supplied: bool,
    error_count: usize,
    failed_files: Vec<InputEntry>,
}

impl CollectedInputs {
    fn directory_output(&self) -> bool {
        self.supplied_count > 1 || self.any_dir_supplied || self.entries.len() > 1
    }
}

fn has_trailing_dir_sep(raw: &str) -> bool {
    raw.ends_with('/') || raw.ends_with('\\')
}

fn trim_trailing_dir_seps(raw: &str) -> Option<&str> {
    let trimmed = raw.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return None;
    }
    Some(trimmed)
}

enum DestProbe {
    Absent,
    Dir,
    File,
    Other,
}

fn probe_output_destination(raw: &str) -> Result<DestProbe> {
    if raw.trim().is_empty() {
        anyhow::bail!("{}", msg().err_output_unresolved.replacen("{}", raw, 1));
    }
    let path = Path::new(raw);
    let path_fs = fs_path(path);
    match fs::metadata(&path_fs) {
        Ok(meta) => {
            if meta.is_dir() {
                Ok(DestProbe::Dir)
            } else if meta.is_file() {
                Ok(DestProbe::File)
            } else {
                Ok(DestProbe::Other)
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match fs::symlink_metadata(&path_fs) {
                Ok(_) => Ok(DestProbe::Other),
                Err(se) if se.kind() == std::io::ErrorKind::NotFound => {
                    if has_trailing_dir_sep(raw) {
                        if let Some(trimmed) = trim_trailing_dir_seps(raw) {
                            let t_fs = fs_path(Path::new(trimmed));
                            match fs::metadata(&t_fs) {
                                Ok(meta) if meta.is_file() => return Ok(DestProbe::File),
                                Ok(meta) if meta.is_dir() => return Ok(DestProbe::Dir),
                                Ok(_) => return Ok(DestProbe::Other),
                                Err(te) if te.kind() == std::io::ErrorKind::NotFound => {
                                    if fs::symlink_metadata(&t_fs).is_ok() {
                                        return Ok(DestProbe::Other);
                                    }
                                }
                                Err(te) => {
                                    return Err(te).with_context(|| {
                                        msg().err_output_unresolved.replacen("{}", raw, 1)
                                    });
                                }
                            }
                        }
                    }
                    Ok(DestProbe::Absent)
                }
                Err(se) => Err(se).with_context(|| {
                    msg().err_output_unresolved.replacen("{}", raw, 1)
                }),
            }
        }
        Err(e) => {
            if has_trailing_dir_sep(raw) {
                if let Some(trimmed) = trim_trailing_dir_seps(raw) {
                    if let Ok(meta) = fs::metadata(fs_path(Path::new(trimmed))) {
                        if meta.is_file() {
                            return Ok(DestProbe::File);
                        }
                    }
                }
            }
            Err(e).with_context(|| msg().err_output_unresolved.replacen("{}", raw, 1))
        }
    }
}

fn validate_stdin_output_target(raw: &str) -> Result<()> {
    let trailing_sep = has_trailing_dir_sep(raw);
    match probe_output_destination(raw)? {
        DestProbe::Dir => {
            anyhow::bail!("{}", msg().err_output_is_dir.replacen("{}", raw, 1));
        }
        DestProbe::Absent if trailing_sep => {
            anyhow::bail!("{}", msg().err_output_is_dir.replacen("{}", raw, 1));
        }
        DestProbe::File if trailing_sep => {
            anyhow::bail!("{}", msg().err_output_not_dir.replacen("{}", raw, 1));
        }
        DestProbe::Other => {
            anyhow::bail!("{}", msg().err_output_unresolved.replacen("{}", raw, 1));
        }
        DestProbe::Absent | DestProbe::File => Ok(()),
    }
}

fn check_target_against_originals(
    target: &Path,
    target_exists: bool,
    entries: &[InputEntry],
) -> Result<()> {
    for entry in entries {
        if same_path(target, &entry.file) {
            anyhow::bail!(
                "{}",
                msg().err_overwrite.replacen("{}", &entry.file.display().to_string(), 1)
            );
        }
    }
    if target_exists {
        let target_id = file_identity(target).with_context(|| {
            msg().err_output_unresolved.replacen("{}", &target.display().to_string(), 1)
        })?;
        for entry in entries {
            let entry_id = file_identity(&entry.file).with_context(|| {
                msg().err_output_unresolved.replacen("{}", &entry.file.display().to_string(), 1)
            })?;
            if target_id == entry_id {
                anyhow::bail!(
                    "{}",
                    msg().err_overwrite.replacen("{}", &entry.file.display().to_string(), 1)
                );
            }
        }
    }
    Ok(())
}

// An explicitly named file must describe the bytes we are about to write.
// Extensionless paths and custom extensions are still valid for scripts.
fn validate_file_format(config: &Config, path: &Path) -> Result<()> {
    if let Some(fmt) = path.extension().and_then(|s| s.to_str())
        .and_then(|ext| ImageFormat::from_str(&ext.to_ascii_lowercase()))
    {
        if fmt != config.format {
            if config.baseline && !matches!(fmt, ImageFormat::Jpeg | ImageFormat::Pdf) {
                anyhow::bail!("{}", msg().err_baseline_format.replacen("{}", &fmt.extension().to_uppercase(), 1));
            }
            let ext = path.extension().unwrap_or_default().to_string_lossy();
            anyhow::bail!("{} — {}", path.display(), fill_braces(msg().err_output_format, &[
                ext.to_string(), ext.to_ascii_lowercase(), config.format.extension().into(),
            ]));
        }
    }
    Ok(())
}

fn resolve_invocation_output(config: &mut Config, collected: &CollectedInputs) -> Result<()> {
    config.output_is_dir = false;
    let Some(raw) = config.output.as_deref() else {
        return Ok(());
    };
    let trailing_sep = has_trailing_dir_sep(raw);
    let dir_workflow = collected.directory_output();
    let probe = probe_output_destination(raw)?;

    if config.merge && dir_workflow && !trailing_sep && matches!(probe, DestProbe::Absent)
        && Path::new(raw).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
    {
        anyhow::bail!("{} · --merge --output <DIR> · {raw}", msg().label_merge);
    }
    if dir_workflow || trailing_sep || matches!(probe, DestProbe::Dir) {
        match probe {
            DestProbe::Dir | DestProbe::Absent => {
                config.output_is_dir = true;
                Ok(())
            }
            DestProbe::File => {
                let target = if trailing_sep {
                    trim_trailing_dir_seps(raw)
                        .map(Path::new)
                        .unwrap_or_else(|| Path::new(raw))
                } else {
                    Path::new(raw)
                };
                check_target_against_originals(target, true, &collected.entries)?;
                anyhow::bail!("{}", msg().err_output_not_dir.replacen("{}", raw, 1));
            }
            DestProbe::Other => {
                anyhow::bail!("{}", msg().err_output_unresolved.replacen("{}", raw, 1));
            }
        }
    } else {
        match probe {
            DestProbe::Absent => {
                check_target_against_originals(Path::new(raw), false, &collected.entries)?;
                config.output_is_dir = false;
                Ok(())
            }
            DestProbe::File => {
                check_target_against_originals(Path::new(raw), true, &collected.entries)?;
                config.output_is_dir = false;
                Ok(())
            }
            DestProbe::Dir => unreachable!(),
            DestProbe::Other => {
                anyhow::bail!("{}", msg().err_output_unresolved.replacen("{}", raw, 1));
            }
        }
    }
}

// Keep directory discovery and TIFF/RAW dispatch on the same extension lists.
macro_rules! input_extensions {
    (images: [$($image:literal),*], cameras: [$($camera:literal),*]) => {
        const IMAGE_INPUT_EXTS: &[&str] = &[$($image),*];
        const SUPPORTED_INPUT_EXTS: &[&str] = &[$($image,)* $($camera),*];
    };
}
input_extensions! {
    images: [
        "jpg","jpeg","png","apng","webp","avif","jxl","ico","tiff","tif","qoi","bmp","gif",
        "heic","heif","hif","svg","svgz","tga","pnm","pbm","pgm","ppm","pam","dds","hdr","exr","ff"
    ],
    cameras: [
        "cr2","cr3","crw","nef","nrw","arw","srf","sr2","dng","raf","orf","pef","rw2",
        "mrw","mef","erf","kdc","dcs","dcr","srw","iiq","3fr","mos","x3f","ari"
    ]
}

fn collect_jwalk_entries<I>(
    root: &Path,
    meta_path: &Path,
    raw: &str,
    items: I,
    exts: &[&str],
    result: &mut Vec<InputEntry>,
    error_count: &mut usize,
) -> Option<String>
where
    I: IntoIterator<Item = jwalk::Result<jwalk::DirEntry<((), ())>>>,
{
    let mut root_error = None;
    let rebased = meta_path != root;
    let rebase = |raw_sub: PathBuf| -> PathBuf {
        if rebased {
            raw_sub
                .strip_prefix(meta_path)
                .map(|rel| root.join(rel))
                .unwrap_or(raw_sub)
        } else {
            raw_sub
        }
    };
    let mut report = |err: &jwalk::Error, depth: usize, fallback: Option<PathBuf>| {
        *error_count += 1;
        let path = err.path().map(Path::to_path_buf).or(fallback)
            .map(|p| rebase(p).display().to_string()).unwrap_or_else(|| raw.to_owned());
        let message = format!("{} — {err}", msg().err_input_access.replacen("{}", &path, 1));
        if depth == 0 {
            root_error = Some(message);
        } else {
            eprintln!("  {message}");
        }
    };
    for item in items {
        match item {
            Ok(entry) => {
                if let Some(err) = entry.read_children_error.as_ref() {
                    report(err, entry.depth(), Some(entry.path()));
                }
                if entry.file_type().is_file() {
                    let sub = rebase(entry.path());
                    if let Some(ext) = sub.extension().and_then(|e| e.to_str()) {
                        if exts.contains(&ext.to_lowercase().as_str()) {
                            result.push(InputEntry {
                                file: sub,
                                root: root.to_path_buf(),
                                direct_file: false,
                            });
                        }
                    }
                }
            }
            Err(err) => report(&err, err.depth(), None),
        }
    }
    root_error
}

enum Discovery<'a> {
    Menu,
    Photos(&'a Config),
    Videos,
}

fn collect_input_files(paths: &[String], config: &mut Config) -> Result<CollectedInputs> {
    let video = &config.motion.video;
    video.validate(config, paths)?;
    let extensions = if video.enabled { animation::video::EXTENSIONS } else { SUPPORTED_INPUT_EXTS };
    let mode = if video.enabled { Discovery::Videos } else { Discovery::Photos(config) };
    let inputs = discover(paths, extensions, mode)?;
    account_missing(&inputs, config)?;
    Ok(inputs)
}

fn discover(paths: &[String], extensions: &[&str], mode: Discovery<'_>) -> Result<CollectedInputs> {
    // In the menu a mistyped or inaccessible root must be corrected. A failure
    // below the root still leaves the other discovered files available.
    let interactive = matches!(mode, Discovery::Menu);
    let mut failed_files = Vec::new();
    let mut result = Vec::new();
    let mut any_dir_supplied = false;
    let mut error_count = 0;
    for raw in paths {
        let path = Path::new(raw);
        let meta_path = fs_path(path);
        match fs::metadata(&meta_path) {
            Ok(meta) if meta.is_file() => {
                if let Discovery::Photos(c) = mode {
                    if animation::video::extension(path) {
                        return Err(animation::conflict(c, "--video / SeaMaestro_video.exe"));
                    }
                }
                let root = path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
                result.push(InputEntry { file: path.to_path_buf(), root, direct_file: true });
            }
            Ok(meta) if meta.is_dir() => {
                any_dir_supplied = true;
                let root = path.to_path_buf();
                let root_error = collect_jwalk_entries(
                    &root,
                    &meta_path,
                    raw,
                    jwalk::WalkDir::new(&meta_path).skip_hidden(false),
                    extensions,
                    &mut result,
                    &mut error_count,
                );
                if let Some(message) = root_error {
                    if interactive {
                        anyhow::bail!("{message}");
                    }
                    eprintln!("  {message}");
                }
            }
            Ok(_) => {
                if interactive {
                    anyhow::bail!("{}", msg().err_input_access.replacen("{}", raw, 1));
                }
                error_count += 1;
                eprintln!(
                    "  {}",
                    msg().err_input_access.replacen("{}", raw, 1)
                );
            }
            Err(err) => {
                if interactive {
                    return Err(err).with_context(|| msg().err_input_access.replacen("{}", raw, 1));
                }
                error_count += 1;
                if !has_trailing_dir_sep(raw)
                    && path.extension().and_then(|s| s.to_str())
                        .is_some_and(|ext| extensions.iter().any(|e| ext.eq_ignore_ascii_case(e))) {
                    let parent = path.parent().unwrap_or(Path::new("."));
                    failed_files.push(InputEntry {
                        file: path.to_owned(), root: parent.to_owned(), direct_file: true,
                    });
                }
                eprintln!(
                    "  {} — {}",
                    msg().err_input_access.replacen("{}", raw, 1),
                    err
                );
            }
        }
    }
    Ok(CollectedInputs {
        entries: result,
        supplied_count: paths.len(),
        any_dir_supplied,
        error_count,
        failed_files,
    })
}

fn account_missing(inputs: &CollectedInputs, config: &mut Config) -> Result<()> {
    let error_count = inputs.error_count;
    let failed_files = &inputs.failed_files;
    if config.merge && error_count > 0 {
        anyhow::ensure!(failed_files.len() == error_count, "{}", msg().incomplete_pdf);
        let mut missing = HashMap::new();
        for entry in failed_files {
            *missing.entry(entry.album_key()).or_insert(0usize) += 1;
        }
        config.missing_pages = missing.into();
    }
    Ok(())
}

// ── group_by_root ─────────────────────────────────────────────

fn group_by_root(entries: &[InputEntry]) -> HashMap<PathBuf, Vec<(PathBuf, PathBuf)>> {
    let mut map: HashMap<PathBuf, Vec<(PathBuf, PathBuf)>> = HashMap::new();
    for entry in entries {
        let rel = entry.file.strip_prefix(&entry.root)
            .unwrap_or_else(|_| Path::new(entry.file.file_name().unwrap_or_default()))
            .to_path_buf();
        map.entry(entry.root.clone()).or_default().push((entry.file.clone(), rel));
    }
    map
}

fn find_common_parent<I, P>(paths: I) -> PathBuf
where I: IntoIterator<Item = P>, P: AsRef<Path>
{
    let mut iter = paths.into_iter();
    let first = match iter.next() {
        Some(p) => p.as_ref().to_path_buf(),
        None => return PathBuf::new(),
    };
    let mut common = first.clone();
    for p in iter {
        common = common
            .components()
            .zip(p.as_ref().components())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a)
            .collect();
        if common.as_os_str().is_empty() {
            break;
        }
    }
    if common.as_os_str().is_empty() {
        first
    } else {
        common
    }
}

fn has_word(haystack: &str, needle: &str) -> bool {
    haystack
        .split(|c: char| !c.is_alphabetic())
        .any(|w| w == needle)
}

fn easter_index(fl: &str) -> Option<usize> {
    let idx = if has_word(fl, "titanic") { 0 }
    else if has_word(fl, "treasure") || has_word(fl, "gold") { 1 }
    else if has_word(fl, "kraken") { 2 }
    else if has_word(fl, "parrot") || has_word(fl, "polly") { 3 }
    else if has_word(fl, "davy") || has_word(fl, "jones") { 4 }
    else if has_word(fl, "storm") || has_word(fl, "tempest") { 5 }
    else if has_word(fl, "whale") || has_word(fl, "moby") { 6 }
    else if has_word(fl, "pirate") { 7 }
    else if has_word(fl, "corsair") { 8 }
    else if has_word(fl, "mutiny") { 9 }
    else if has_word(fl, "plank") { 10 }
    else if has_word(fl, "booty") { 11 }
    else if has_word(fl, "loot") { 12 }
    else if has_word(fl, "chest") { 13 }
    else if has_word(fl, "rum") { 14 }
    else if has_word(fl, "grog") { 15 }
    else if has_word(fl, "ship") { 16 }
    else if has_word(fl, "vessel") { 17 }
    else if has_word(fl, "galleon") { 18 }
    else if has_word(fl, "galley") { 19 }
    else if has_word(fl, "fleet") { 20 }
    else if has_word(fl, "sea") { 21 }
    else if has_word(fl, "ocean") { 22 }
    else if has_word(fl, "wave") { 23 }
    else if has_word(fl, "tide") { 24 }
    else if has_word(fl, "reef") { 25 }
    else if has_word(fl, "lagoon") { 26 }
    else if has_word(fl, "atoll") { 27 }
    else if has_word(fl, "island") { 28 }
    else if has_word(fl, "compass") { 29 }
    else if has_word(fl, "map") { 30 }
    else if has_word(fl, "horizon") { 31 }
    else if has_word(fl, "mermaid") { 32 }
    else if has_word(fl, "siren") { 33 }
    else if has_word(fl, "captain") { 34 }
    else if has_word(fl, "crew") { 35 }
    else if has_word(fl, "sailor") { 36 }
    else if has_word(fl, "lookout") { 37 }
    else if has_word(fl, "scurvy") { 38 }
    else if has_word(fl, "bilge") { 39 }
    else if has_word(fl, "barnacle") { 40 }
    else if has_word(fl, "blimey") || has_word(fl, "blime") { 41 }
    else if has_word(fl, "arrr") || has_word(fl, "arr") { 42 }
    else if has_word(fl, "ahoy") { 43 }
    else if has_word(fl, "matey") { 44 }
    else if has_word(fl, "landlubber") { 45 }
    else if has_word(fl, "shiver") { 46 }
    else if has_word(fl, "jolly") || has_word(fl, "roger") { 47 }
    else if has_word(fl, "cutlass") { 48 }
    else if has_word(fl, "cannon") { 49 }
    else if has_word(fl, "anchor") { 50 }
    else if has_word(fl, "harbor") || has_word(fl, "port") { 51 }
    else if has_word(fl, "maroon") { 52 }
    else if has_word(fl, "keel") { 53 }
    else if has_word(fl, "poop") { 54 }
    else if has_word(fl, "arse") || has_word(fl, "ass") { 55 }
    else { return None; };
    Some(idx)
}

#[derive(Debug)]
enum OutputDirProbe {
    Available,
    Occupied,
    Unresolved(std::io::Error),
}

fn is_directory_empty(path: &Path) -> bool {
    fs::read_dir(fs_path(path)).map(|mut d| d.next().is_none()).unwrap_or(false)
}

fn probe_output_dir(path: &Path) -> OutputDirProbe {
    let path_fs = fs_path(path);
    match fs::symlink_metadata(&path_fs) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => OutputDirProbe::Available,
        Err(e) => OutputDirProbe::Unresolved(e),
        Ok(meta) => {
            if meta.is_dir() {
                if is_directory_empty(path) {
                    OutputDirProbe::Available
                } else {
                    OutputDirProbe::Occupied
                }
            } else if meta.file_type().is_symlink() {
                match fs::metadata(&path_fs) {
                    Ok(target) if target.is_dir() => {
                        if is_directory_empty(path) {
                            OutputDirProbe::Available
                        } else {
                            OutputDirProbe::Occupied
                        }
                    }
                    Ok(_) => OutputDirProbe::Occupied,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => OutputDirProbe::Occupied,
                    Err(e) => OutputDirProbe::Unresolved(e),
                }
            } else {
                OutputDirProbe::Occupied
            }
        }
    }
}

fn probe_parent_dir(path: &Path) -> OutputDirProbe {
    let path_fs = fs_path(path);
    match fs::symlink_metadata(&path_fs) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => OutputDirProbe::Available,
        Err(e) => OutputDirProbe::Unresolved(e),
        Ok(meta) => {
            if meta.is_dir() {
                if fs::read_dir(&path_fs).is_ok() {
                    OutputDirProbe::Available
                } else {
                    OutputDirProbe::Occupied
                }
            } else if meta.file_type().is_symlink() {
                match fs::metadata(&path_fs) {
                    Ok(target) if target.is_dir() => {
                        if fs::read_dir(&path_fs).is_ok() {
                            OutputDirProbe::Available
                        } else {
                            OutputDirProbe::Occupied
                        }
                    }
                    Ok(_) => OutputDirProbe::Occupied,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => OutputDirProbe::Occupied,
                    Err(e) => OutputDirProbe::Unresolved(e),
                }
            } else {
                OutputDirProbe::Occupied
            }
        }
    }
}

fn dir_may_have_entries(path: &Path) -> bool {
    !matches!(probe_output_dir(path), OutputDirProbe::Available)
}

#[cfg(target_os = "windows")]
fn local_now() -> (i64, u32, u32, u32, u32, u32) {
    let mut st: WinSystemTime = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    (
        st.w_year as i64,
        st.w_month as u32,
        st.w_day as u32,
        st.w_hour as u32,
        st.w_minute as u32,
        st.w_second as u32,
    )
}

#[cfg(not(target_os = "windows"))]
fn local_now() -> (i64, u32, u32, u32, u32, u32) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as libc::time_t)
        .unwrap_or(0);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    (
        tm.tm_year as i64 + 1900,
        (tm.tm_mon + 1) as u32,
        tm.tm_mday as u32,
        tm.tm_hour as u32,
        tm.tm_min as u32,
        tm.tm_sec as u32,
    )
}

fn unique_output_dir_timestamped_with<F>(
    base: &Path,
    used: &mut HashSet<String>,
    mut probe: F,
) -> Result<PathBuf>
where
    F: FnMut(&Path) -> OutputDirProbe,
{
    let (y, mo, d, h, mi, s) = local_now();
    let stamp = format!("{:04}-{:02}-{:02}_{:02}{:02}{:02}", y, mo, d, h, mi, s);
    let mut candidate = PathBuf::from(format!("{}_{}", base.display(), stamp));
    for guard in 0..=256u32 {
        if !used.contains(&normalized_path_key(&candidate)) {
            match probe(&candidate) {
                OutputDirProbe::Available => {
                    used.insert(normalized_path_key(&candidate));
                    return Ok(candidate);
                }
                OutputDirProbe::Unresolved(err) => {
                    return Err(err).with_context(|| {
                        msg().err_output_unresolved
                            .replacen("{}", &candidate.display().to_string(), 1)
                    });
                }
                OutputDirProbe::Occupied => {}
            }
        }
        if guard == 256 {
            anyhow::bail!(
                "{}",
                msg().err_output_unresolved
                    .replacen("{}", &base.display().to_string(), 1)
            );
        }
        if guard < 100 {
            candidate = PathBuf::from(format!(
                "{}_{}_{}",
                base.display(),
                stamp,
                fastrand::u32(100..999)
            ));
        } else {
            candidate = PathBuf::from(format!(
                "{}_{}_{:08x}{:08x}",
                base.display(),
                stamp,
                fastrand::u32(..),
                guard
            ));
        }
    }
    unreachable!()
}

fn unique_output_dir_reserved_with<F>(
    base: &Path,
    used: &mut HashSet<String>,
    mut probe: F,
) -> Result<PathBuf>
where
    F: FnMut(&Path) -> OutputDirProbe,
{
    if !used.contains(&normalized_path_key(base)) {
        match probe(base) {
            OutputDirProbe::Available => {
                used.insert(normalized_path_key(base));
                return Ok(base.to_path_buf());
            }
            OutputDirProbe::Unresolved(err) => {
                return Err(err).with_context(|| {
                    msg().err_output_unresolved
                        .replacen("{}", &base.display().to_string(), 1)
                });
            }
            OutputDirProbe::Occupied => {}
        }
    }
    unique_output_dir_timestamped_with(base, used, probe)
}

#[cfg(test)]
fn unique_output_dir(base: &Path) -> Result<PathBuf> {
    let mut used = HashSet::new();
    unique_output_dir_reserved(base, &mut used)
}

fn unique_output_dir_reserved(base: &Path, used: &mut HashSet<String>) -> Result<PathBuf> {
    unique_output_dir_reserved_with(base, used, probe_output_dir)
}

fn resolve_usable_parent_dir_with<FP, FC>(
    base: &Path,
    used: &mut HashSet<String>,
    mut probe_parent: FP,
    probe_candidate: FC,
) -> Result<PathBuf>
where
    FP: FnMut(&Path) -> OutputDirProbe,
    FC: FnMut(&Path) -> OutputDirProbe,
{
    if !used.contains(&normalized_path_key(base)) {
        match probe_parent(base) {
            OutputDirProbe::Available => {
                used.insert(normalized_path_key(base));
                return Ok(base.to_path_buf());
            }
            OutputDirProbe::Unresolved(err) => {
                return Err(err).with_context(|| {
                    msg().err_output_unresolved
                        .replacen("{}", &base.display().to_string(), 1)
                });
            }
            OutputDirProbe::Occupied => {}
        }
    }
    unique_output_dir_timestamped_with(base, used, probe_candidate)
}

fn resolve_usable_parent_dir(base: &Path, used: &mut HashSet<String>) -> Result<PathBuf> {
    resolve_usable_parent_dir_with(base, used, probe_parent_dir, probe_output_dir)
}

// ── process_files ─────────────────────────────────────────────

struct Pool {
    key: String,
    entries: Vec<InputEntry>,
}

fn pool_key(path: &Path) -> String {
    match path.components().next() {
        Some(std::path::Component::Prefix(p)) => path_key(Path::new(p.as_os_str())),
        _ => String::new(),
    }
}

fn partition_into_pools(entries: Vec<InputEntry>) -> Vec<Pool> {
    let mut pools: Vec<Pool> = Vec::new();
    for entry in entries {
        let key = pool_key(&entry.root);
        if let Some(pool) = pools.iter_mut().find(|p| p.key == key) {
            pool.entries.push(entry);
        } else {
            pools.push(Pool { key, entries: vec![entry] });
        }
    }
    pools
}

fn out_root_name(config: &Config) -> &'static str {
    if config.cut {
        "SeaMaestroCut"
    } else {
        "SeaMaestroResized"
    }
}

fn out_sub_suffix(config: &Config) -> &'static str {
    if config.cut {
        "_Cut"
    } else {
        "_Resized"
    }
}

#[cfg(feature = "bg")]
pub(crate) const CUT_MAX_FRINGE_SIDE: u32 = 4096;

pub(crate) const CUT_MAX_WORKERS: usize = 2;
const CUT_PROBE_FILES: usize = 8;
const CUT_PROBE_BYTES: u64 = 64 * 1024;
const CUT_NEED_FALLBACK: u64 = 512 * 1024 * 1024;

fn cut_workers_for_budget(budget: u64, per_frame: u64, cpus: usize) -> usize {
    let by_ram = (budget / per_frame.max(1)) as usize;
    by_ram.clamp(1, CUT_MAX_WORKERS).min(cpus.max(1))
}

fn probe_frame_need(path: &Path, config: &Config, probe_bytes: u64) -> Option<u64> {
    use std::io::Read;
    let file = std::fs::File::open(fs_path(path)).ok()?;
    let mut limited = Read::take(file, probe_bytes);
    let mut head = Vec::new();
    limited.read_to_end(&mut head).ok()?;
    let is_svg = crate::decode::looks_like_svg(&head);
    let (w, h) = if is_svg {
        crate::decode::scheduling_svg_dims(&head)?
    } else {
        crate::decode::probe_dims(&head)?
    };
    let (target, _) = svg_target_dims((w, h), config.target_size.as_ref());
    let dims = if is_svg { svg_render_dims((w, h), config).0 } else { (w, h) };
    let cut_dims = cut_stage_dims(dims, target, config);
    Some(compute_need_inner(&head, w, h, dims.0, dims.1, cut_dims, is_svg, config))
}

fn batch_frame_need(entries: &[InputEntry], config: &Config) -> u64 {
    let mut worst = 0u64;
    for entry in entries.iter().take(CUT_PROBE_FILES) {
        if let Some(need) = probe_frame_need(&entry.file, config, CUT_PROBE_BYTES) {
            worst = worst.max(need);
        }
    }
    if worst == 0 { CUT_NEED_FALLBACK } else { worst }
}

fn cut_workers(entries: &[InputEntry], config: &Config, cpus: usize) -> usize {
    if let Ok(text) = std::env::var("SEAMAESTRO_CUT_WORKERS") {
        if let Ok(n) = text.trim().parse::<usize>() {
            if n > 0 {
                return n.min(cpus.max(1)).min(CUT_MAX_WORKERS * 2);
            }
        }
    }
    let budget = crate::decode::budget_total();
    #[cfg(feature = "bg")]
    let budget = budget.min(cut::frame_headroom(config.ep, live_headroom()));
    let workers = cut_workers_for_budget(budget, batch_frame_need(entries, config), cpus);
    #[cfg(feature = "bg")]
    if config.profile {
        eprintln!("  cut_file_workers={} frame_budget_mib={}", workers.min(entries.len()), budget >> 20);
    }
    workers
}

fn jxl_serial_batch(budget: u64, needs: impl Iterator<Item = Option<u64>>) -> bool {
    let mut needs = needs.peekable();
    needs.peek().is_some() && needs.all(|n| n.is_some_and(|n| n > budget / 2))
}

fn cut_stage_need(width: u32, height: u32, config: &Config) -> u64 {
    if !config.cut {
        return 0;
    }
    let pixels = width as u64 * height as u64;
    let base = pixels.saturating_mul(16);
    #[cfg(feature = "bg")]
    if config.de_fringe {
        return base.saturating_add(cut::fringe_need(width, height));
    }
    base
}

fn cut_stage_dims(decode: (u32, u32), target: (u32, u32), config: &Config) -> (u32, u32) {
    let resized_before_cut = config.cut
        && config.trim.is_none()
        && config.target_size.is_some()
        && !config.crop
        && !config.scan
        && !config.tile
        && !config.merge
        && !matches!(config.format, ImageFormat::Pdf)
        && target.0 <= decode.0
        && target.1 <= decode.1
        && (target.0 < decode.0 || target.1 < decode.1);
    if resized_before_cut { target } else { decode }
}

fn cut_order_note(config: &Config) -> Option<&'static str> {
    if config.cut && (config.crop || config.scan) {
        return Some(msg().cut_order_note);
    }
    None
}

fn should_flatten(config: &Config) -> bool {
    if !config.format.carries_alpha() {
        return true;
    }
    match config.bg_color.as_deref() {
        Some(text) => matches!(bgcolor::parse_color(text), Ok(Some(_))),
        None => false,
    }
}

fn cut_format_error(config: &Config) -> Option<String> {
    let text = config.bg_color.as_deref()?;
    let background = match bgcolor::parse_color(text) {
        Ok(value) => value,
        Err(err) => return Some(format!("{err:#}")),
    };
    if config.format.carries_alpha() {
        return None;
    }
    if background.is_none() {
        return Some(msg().err_bg_required.replacen("{}", config.format.extension(), 1));
    }
    None
}

const PREVIEW_LONG_EDGE: u32 = 2000;

fn checkerboard_backdrop(width: u32, height: u32, step: u32) -> image::RgbImage {
    let mut board = image::RgbImage::new(width, height);
    for (x, y, pixel) in board.enumerate_pixels_mut() {
        let cell = ((x / step) + (y / step)) % 2;
        let value = if cell == 0 { 190 } else { 235 };
        *pixel = image::Rgb([value, value, value]);
    }
    board
}

#[cfg(test)]
fn write_preview(img: &image::DynamicImage, config: &Config, stem: &str) -> Result<()> {
    write_preview_avoiding(img, config, stem, None)
}

fn publish_preview_with<F>(
    dir: &Path,
    stem: &str,
    avoid: Option<&HashSet<String>>,
    write: F,
) -> Result<PathBuf>
where
    F: FnOnce(&mut fs::File) -> std::io::Result<()>,
{
    let anchor = dir.join(format!("{}_preview.png", stem));
    let (mut guard, mut file) = create_exclusive_temp_near(&anchor)
        .with_context(|| msg().err_png.replacen("{}", &dir.display().to_string(), 1))?;
    write(&mut file).with_context(|| msg().err_png.replacen("{}", &dir.display().to_string(), 1))?;
    file.flush()
        .with_context(|| msg().err_png.replacen("{}", &dir.display().to_string(), 1))?;
    drop(file);

    let mut counter = 0u32;
    loop {
        let candidate = if counter == 0 {
            dir.join(format!("{}_preview.png", stem))
        } else if counter <= 1000 {
            dir.join(format!("{}_preview_{}.png", stem, counter))
        } else {
            dir.join(format!(
                "{}_preview_{:08x}{:08x}.png",
                stem,
                fastrand::u32(..),
                counter
            ))
        };
        counter = counter.saturating_add(1);
        if avoid.is_some_and(|set| set.contains(&normalized_path_key(&candidate))) {
            continue;
        }
        match rename_no_replace(guard.path(), &candidate) {
            Ok(()) => {
                guard.disarm();
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(e).with_context(|| {
                    msg().err_png.replacen("{}", &candidate.display().to_string(), 1)
                });
            }
        }
    }
}

fn write_preview_avoiding(
    img: &image::DynamicImage,
    config: &Config,
    stem: &str,
    avoid: Option<&HashSet<String>>,
) -> Result<()> {
    let dir = match config.preview_dir.as_deref() {
        Some(text) if !text.is_empty() => PathBuf::from(text),
        _ => return Ok(()),
    };
    let (w, h) = (img.width().max(1), img.height().max(1));
    let scale = (PREVIEW_LONG_EDGE as f64 / w.max(h) as f64).min(1.0);
    let pw = ((w as f64 * scale).round() as u32).max(1);
    let ph = ((h as f64 * scale).round() as u32).max(1);
    let scaled = if pw == w && ph == h {
        img.clone()
    } else {
        img.resize_exact(pw, ph, FilterType::Lanczos3)
    };
    let background = match config.bg_color.as_deref() {
        Some(text) => bgcolor::parse_color(text)?,
        None => None,
    };
    let composed: image::DynamicImage = match background {
        Some(rgb) => bgcolor::flatten_to_color(&scaled, rgb),
        None => {
            if scaled.color().has_alpha() {
                let rgba = scaled.to_rgba8();
                let mut board = checkerboard_backdrop(pw, ph, 16);
                for (x, y, pixel) in rgba.enumerate_pixels() {
                    let a = pixel.0[3] as u32;
                    let dst = board.get_pixel_mut(x, y);
                    for channel in 0..3 {
                        dst.0[channel] =
                            ((pixel.0[channel] as u32 * a + dst.0[channel] as u32 * (255 - a)) / 255) as u8;
                    }
                }
                image::DynamicImage::ImageRgb8(board)
            } else {
                image::DynamicImage::ImageRgb8(scaled.to_rgb8())
            }
        }
    };
    fs::create_dir_all(fs_path(&dir))
        .with_context(|| msg().err_mkdir.replacen("{}", &dir.display().to_string(), 1))?;

    let mut png_bytes: Vec<u8> = Vec::new();
    composed
        .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .with_context(|| msg().err_png.replacen("{}", &dir.display().to_string(), 1))?;

    let path = publish_preview_with(&dir, stem, avoid, |file| file.write_all(&png_bytes))?;
    eprintln!("  preview  {}", path.display());
    Ok(())
}

#[cfg(feature = "bg")]
fn cut_frame_config(config: &Config, pb: &Option<ProgressBar>, index: usize) -> Option<Config> {
    let bar = pb.as_ref().filter(|_| config.cut)?;
    let mut frame = config.clone();
    frame.cut_progress = Some((bar.clone(), index + 1));
    Some(frame)
}

enum Voyage {
    Files(usize),
    Saved(String),
}

// Only compare complete sources and their successfully written results.
fn voyage_summary(result: Voyage, elapsed: std::time::Duration, errors: usize, cargo: Option<(u64, u64)>) {
    let m = msg();
    let time = format_elapsed(elapsed);
    let heading = match result {
        Voyage::Files(total) => m.voyage_complete.replacen("{}", &total.to_string(), 1).replacen("{}", &time, 1),
        Voyage::Saved(result) => console_text::voyage_result(*LANG.read().unwrap(), &result, &time),
    };
    eprintln!("\n  ═══════════════════════════════════════════════");
    eprintln!("  {heading}");
    if errors > 0 {
        eprintln!("  {}", m.voyage_errors.replacen("{}", &errors.to_string(), 1));
    }
    let Some((in_total, out_total)) = cargo else { return };
    if in_total == 0 && out_total == 0 { return; }
    let (diff_str, pct_total, arrow) = if in_total > out_total {
        let pct = (in_total as f64 - out_total as f64) / in_total as f64 * 100.0;
        (m.cargo_discharged.replacen("{}", &human_size(in_total - out_total), 1), pct, "-")
    } else if out_total > in_total {
        let pct = (out_total as f64 - in_total as f64) / in_total as f64 * 100.0;
        (m.cargo_took_on.replacen("{}", &human_size(out_total - in_total), 1), pct, "+")
    } else {
        (String::new(), 0.0, "=")
    };

    if in_total == out_total {
        eprintln!("  {}", m.cargo_line_nochange
            .replacen("{}", &human_size(in_total), 1)
            .replacen("{}", &human_size(out_total), 1));
    } else {
        eprintln!("  {}", m.cargo_line
            .replacen("{}", &human_size(in_total), 1)
            .replacen("{}", &human_size(out_total), 1)
            .replacen("{}", &diff_str, 1)
            .replacen("{}", arrow, 1)
            .replacen("{:.0}", &format!("{:.0}", pct_total), 1));
    }
}

fn finish_voyage(is_cut: bool, success: bool, smaller: bool) {
    if !success || HAD_ERRORS.load(Ordering::Relaxed) { return; }
    if is_cut {
        eprintln!("  {}", msg().cut_done);
    } else {
        eprintln!("  {}", random_funny_message(smaller));
    }
}

fn make_progress_bar(total: usize, is_cut: bool) -> Option<ProgressBar> {
    if !std::io::stderr().is_terminal() {
        return None;
    }
    let pb = ProgressBar::new(total as u64);
    // Some consoles expose a TTY but suppress progress drawing (TERM=dumb).
    // A hidden bar discards println too, so use the normal stderr path.
    if pb.is_hidden() { return None; }
    // A file count cannot predict model startup or how many regions need refinement.
    let template = if is_cut {
        if total > 1 {
            pb.set_prefix(msg().cut_processed);
            "{spinner:.green} [{elapsed}] {msg} · {prefix} {pos}/{len}"
        } else {
            "{spinner:.green} [{elapsed}] {msg}"
        }
    } else {
        "{spinner:.green} [{elapsed}] {msg} {wide_bar:.cyan/blue} {pos}/{len} ({percent}%) {eta}"
    };
    pb.set_style(
        ProgressStyle::with_template(template)
            .unwrap()
            .progress_chars("█▓▒░ "),
    );
    pb.enable_steady_tick(std::time::Duration::from_millis(100));
    pb.set_message(if is_cut { msg().progress_cutting } else { msg().progress_resizing });
    Some(pb)
}

fn process_all(entries: Vec<InputEntry>, config: &Config, mut input_errors: usize) {
    #[cfg(all(feature = "bg", target_os = "windows"))]
    if config.cut {
        if let Err(err) = cut::init_ort() {
            eprintln!("  {} {err:#}", msg().mayday_captain);
            HAD_ERRORS.store(true, Ordering::Relaxed);
            return;
        }
    }
    let total = entries.len();
    let pools = partition_into_pools(entries);
    if let Some(max_bytes) = config.max_bytes {
        if pools.len() > 1 {
            if config.merge && total > 1 {
                let all_entries: Vec<InputEntry> =
                    pools.into_iter().flat_map(|p| p.entries).collect();
                process_merge_with_max(&all_entries, config, max_bytes);
                return;
            }
            let start = std::time::Instant::now();
            let (final_tasks, output_bases) = match plan_multi_pool_tasks(&pools, config) {
                Ok(planned) => planned,
                Err(err) => {
                    eprintln!("  {} {:#}", msg().mayday_captain, err);
                    HAD_ERRORS.store(true, Ordering::Relaxed);
                    return;
                }
            };
            let total = final_tasks.len();
            if total == 0 {
                captain_log(0);
                return;
            }
            let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
            set_avif_threads(total, cpus);
            captain_log(total);
            process_files_with_max(&final_tasks, &output_bases, config, max_bytes, cpus, input_errors, start);
            return;
        }
    }
    let mut shared_used_paths: HashSet<String> = HashSet::new();
    let mut shared_used_out_dirs: HashSet<String> = HashSet::new();
    for pool in &pools {
        process_files_with_shared(
            &pool.entries,
            config,
            std::mem::take(&mut input_errors),
            &mut shared_used_paths,
            &mut shared_used_out_dirs,
        );
    }
}

/// Fill `{}` placeholders left to right. Unlike a chain of `str::replacen`, substituted text is never
/// scanned again, so a file name containing `{}` cannot shift the fields that follow it.
fn fill_braces(template: &str, args: &[String]) -> String {
    let mut out = String::with_capacity(template.len() + 64);
    let mut rest = template;
    let mut next = 0;
    while let Some(pos) = rest.find("{}") {
        out.push_str(&rest[..pos]);
        match args.get(next) {
            Some(v) => {
                out.push_str(v);
                next += 1;
            }
            None => out.push_str("{}"),
        }
        rest = &rest[pos + 2..];
    }
    out.push_str(rest);
    out
}

type PlannedTasks = (Vec<(PathBuf, PathBuf)>, PathBuf);
type PlannedMultiPoolTasks = (Vec<(PathBuf, PathBuf)>, Vec<PathBuf>);

#[cfg(test)]
fn plan_pool_tasks(
    entries: &[InputEntry],
    config: &Config,
    used_paths: &mut HashSet<String>,
) -> Result<PlannedTasks> {
    let mut used_out_dirs = HashSet::new();
    plan_pool_tasks_with_dirs(entries, config, used_paths, &mut used_out_dirs)
}

fn plan_pool_tasks_with_dirs(
    entries: &[InputEntry],
    config: &Config,
    used_paths: &mut HashSet<String>,
    used_out_dirs: &mut HashSet<String>,
) -> Result<PlannedTasks> {
    plan_pool_tasks_inner(
        entries,
        config,
        used_paths,
        used_out_dirs,
        is_on_removable_drive,
        desktop::removable_dir,
    )
}

fn plan_pool_tasks_inner<F, A>(
    entries: &[InputEntry],
    config: &Config,
    used_paths: &mut HashSet<String>,
    used_out_dirs: &mut HashSet<String>,
    is_removable: F,
    default_removable_anchor: A,
) -> Result<PlannedTasks>
where
    F: Fn(&Path) -> bool,
    A: FnOnce() -> Result<PathBuf>,
{
    let total = entries.len();
    let grouped = group_by_root(entries);
    let single_file_mode = total == 1 && entries[0].direct_file && !config.motion.batch;
    let multi_root = grouped.len() > 1;
    let relocate_anchor: Option<&Path> = config.output_dir();

    let any_removable = grouped.keys().any(|r| is_removable(r));
    let removable_anchor = if any_removable {
        Some(match relocate_anchor.or_else(|| config.explicit_output_file().and_then(Path::parent)) {
            Some(p) => p.to_owned(),
            None => default_removable_anchor()?,
        })
    } else { None };
    let mut removable_loose_dir: Option<PathBuf> = None;
    let mut removable_parent_base: Option<PathBuf> = None;
    if any_removable && !single_file_mode {
        let anchor = removable_anchor.as_deref().unwrap();
        let base_root = anchor.join(out_root_name(config));
        let mut has_loose = false;
        let mut has_folder = false;
        for root in grouped.keys() {
            let is_loose = entries
                .iter()
                .filter(|e| &e.root == root)
                .all(|e| e.direct_file);
            if is_loose {
                has_loose = true;
            } else {
                has_folder = true;
            }
        }
        if has_loose && has_folder {
            let base_already_used = used_out_dirs.contains(&normalized_path_key(&base_root));
            let shared_loose = unique_output_dir_reserved(&base_root, used_out_dirs)?;
            removable_parent_base = if shared_loose == base_root {
                Some(shared_loose.clone())
            } else if !base_already_used {
                match probe_parent_dir(&base_root) {
                    OutputDirProbe::Available => {
                        used_out_dirs.insert(normalized_path_key(&base_root));
                        Some(base_root)
                    }
                    OutputDirProbe::Occupied => Some(shared_loose.clone()),
                    OutputDirProbe::Unresolved(err) => {
                        return Err(err).with_context(|| {
                            msg().err_output_unresolved
                                .replacen("{}", &base_root.display().to_string(), 1)
                        });
                    }
                }
            } else {
                Some(shared_loose.clone())
            };
            removable_loose_dir = Some(shared_loose);
        } else if has_loose {
            removable_loose_dir = Some(unique_output_dir_reserved(&base_root, used_out_dirs)?);
        } else if has_folder {
            removable_parent_base = Some(resolve_usable_parent_dir(&base_root, used_out_dirs)?);
        }
    }

    let unified_base: Option<PathBuf> = if multi_root && !any_removable {
        let base_anchor = relocate_anchor.map(Path::to_path_buf).unwrap_or_else(|| {
            let roots: Vec<&PathBuf> = grouped.keys().collect();
            find_common_parent(roots)
        });
        Some(resolve_usable_parent_dir(
            &base_anchor.join(out_root_name(config)),
            used_out_dirs,
        )?)
    } else {
        None
    };

    // 1. Флаг: перетащили несколько файлов россыпью (Сценарий 2)
    let loose_files = !single_file_mode
        && !any_removable
        && grouped.len() == 1
        && entries.iter().all(|e| e.direct_file);

    // 2. Флаг: перетащили одну плоскую папку (Сценарий 3)
    let flat_single_folder = !single_file_mode
        && !any_removable
        && !loose_files
        && grouped.len() == 1
        && {
            let (_, files) = grouped.iter().next().unwrap();
            !files.iter().any(|(_, rel)| rel.components().count() > 1)
        };

    let mut tasks: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new();
    for (root, files) in &grouped {
        let out_dir = if any_removable {
            let anchor = removable_anchor.as_deref().unwrap();
            if single_file_mode {
                if config.explicit_output_file().is_some() {
                    root.clone()
                } else {
                    unique_output_dir_reserved(
                        &anchor.join(out_root_name(config)),
                        used_out_dirs,
                    )?
                }
            } else {
                let is_loose = entries.iter().filter(|e| &e.root == root).all(|e| e.direct_file);
                if is_loose {
                    removable_loose_dir.clone().unwrap()
                } else {
                    let root_name = root.file_name()
                        .unwrap_or_else(|| std::ffi::OsStr::new("unknown"))
                        .to_string_lossy();
                    let base = removable_parent_base.as_ref().unwrap();
                    unique_output_dir_reserved(
                        &base.join(format!("{}{}", root_name, out_sub_suffix(config))),
                        used_out_dirs,
                    )?
                }
            }
        } else if single_file_mode {
            relocate_anchor
                .map(Path::to_path_buf)
                .unwrap_or_else(|| root.clone())
        } else if loose_files {
            let anchor = relocate_anchor.unwrap_or(root);
            unique_output_dir_reserved(&anchor.join(out_root_name(config)), used_out_dirs)?
        } else if flat_single_folder {
            let parent = relocate_anchor.unwrap_or_else(|| root.parent().unwrap_or(root));
            unique_output_dir_reserved(&parent.join(out_root_name(config)), used_out_dirs)?
        } else if let Some(ref base) = unified_base {
            let root_name = root.file_name()
                .unwrap_or_else(|| std::ffi::OsStr::new("unknown"))
                .to_string_lossy();
            unique_output_dir_reserved(
                &base.join(format!("{}{}", root_name, out_sub_suffix(config))),
                used_out_dirs,
            )?
        } else {
            let parent = relocate_anchor.unwrap_or_else(|| root.parent().unwrap_or(root));
            let root_name = root.file_name()
                .unwrap_or_else(|| std::ffi::OsStr::new("unknown"))
                .to_string_lossy();
            let base = resolve_usable_parent_dir(
                &parent.join(out_root_name(config)),
                used_out_dirs,
            )?;
            unique_output_dir_reserved(
                &base.join(format!("{}{}", root_name, out_sub_suffix(config))),
                used_out_dirs,
            )?
        };

        for (file, rel) in files {
            tasks.push((file.clone(), out_dir.clone(), rel.clone()));
        }
    }

    let output_base: PathBuf = if let Some(out) = config.explicit_output_file() {
        out.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."))
    } else if any_removable {
        if multi_root {
            removable_parent_base
                .or(removable_loose_dir)
                .or_else(|| tasks.first().map(|(_, d, _)| d.clone()))
                .unwrap_or_default()
        } else {
            tasks.first().map(|(_, d, _)| d.clone()).unwrap_or_default()
        }
    } else if !multi_root {
        tasks.first().map(|(_, d, _)| d.clone()).unwrap_or_default()
    } else {
        unified_base.unwrap_or_default()
    };

    // Protect every input file in this batch so e.g. `--output <dir> --name` on
    // `a.png` + `a.jpg` -> JPEG can never overwrite a sibling source file.
    for entry in entries {
        used_paths.insert(normalized_path_key(&entry.file));
    }

    let mut disk_check_cache: HashMap<String, bool> = HashMap::new();
    let mut final_tasks: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(tasks.len());
    for (input, output_dir, rel) in &tasks {
        let base = compute_output_path(input, config, output_dir, Some(rel));
        let parent = base
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(output_dir);
        let check_disk = *disk_check_cache
            .entry(normalized_path_key(parent))
            .or_insert_with(|| dir_may_have_entries(parent));
        let path_collision = used_paths.contains(&normalized_path_key(&base))
            || (check_disk && fs_path(&base).exists())
            || same_path(&base, input);

        let final_path = if !config.allows_explicit_replace() && path_collision {
            let stem = input.file_stem().unwrap_or_default().to_string_lossy();
            let ext = config.format.extension();
            let suffix = if config.keep_names { String::new() } else { build_suffix(config) };
            let mut counter = 1u32;
            loop {
                let candidate = parent.join(format!("{}_{}{}.{}", stem, counter, suffix, ext));
                if !used_paths.contains(&normalized_path_key(&candidate))
                    && (!check_disk || !fs_path(&candidate).exists())
                    && !same_path(&candidate, input)
                {
                    break candidate;
                }
                counter += 1;
            }
        } else {
            base
        };
        used_paths.insert(normalized_path_key(&final_path));
        final_tasks.push((input.clone(), final_path));
    }

    Ok((final_tasks, output_base))
}

fn plan_multi_pool_tasks(
    pools: &[Pool],
    config: &Config,
) -> Result<PlannedMultiPoolTasks> {
    let mut used_paths: HashSet<String> = HashSet::new();
    let mut used_out_dirs: HashSet<String> = HashSet::new();
    for pool in pools {
        for entry in &pool.entries {
            used_paths.insert(normalized_path_key(&entry.file));
        }
    }
    let mut all_tasks: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut output_bases: Vec<PathBuf> = Vec::new();
    let mut seen_bases: HashSet<String> = HashSet::new();
    for pool in pools {
        if pool.entries.is_empty() {
            continue;
        }
        let (mut pool_tasks, base) =
            plan_pool_tasks_with_dirs(&pool.entries, config, &mut used_paths, &mut used_out_dirs)?;
        all_tasks.append(&mut pool_tasks);
        if !base.as_os_str().is_empty() && seen_bases.insert(normalized_path_key(&base)) {
            output_bases.push(base);
        }
    }
    Ok((all_tasks, output_bases))
}

fn process_files_with_shared(
    entries: &[InputEntry],
    config: &Config,
    input_errors: usize,
    shared_used_paths: &mut HashSet<String>,
    shared_used_out_dirs: &mut HashSet<String>,
) {
    let total = entries.len();
    if total == 0 { captain_log(0); return; }
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let max_workers = if config.cut {
        cut_workers(entries, config, cpus)
    } else if config.format == ImageFormat::Jxl && total > 1 && cpus > 1
        && !config.merge && config.max_bytes.is_none()
        && jxl_serial_batch(crate::decode::budget_total(), entries.iter().take(CUT_PROBE_FILES)
            .map(|entry| probe_frame_need(&entry.file, config, 128 * 1024)))
    {
        1
    } else {
        cpus
    };
    if config.profile && config.format == ImageFormat::Jxl {
        eprintln!("  jxl_file_workers={} codec_threads={}", max_workers.min(total),
            encode::codec_threads_for(total, max_workers));
    }
    set_avif_threads(total, max_workers);

    if config.merge && (total > 1 || !config.missing_pages.is_empty()) {
        process_merge_with_dirs(entries, config, shared_used_out_dirs);
        return;
    }

    let start = std::time::Instant::now();
    let (final_tasks, output_base) = match plan_pool_tasks_with_dirs(
        entries,
        config,
        shared_used_paths,
        shared_used_out_dirs,
    ) {
        Ok(planned) => planned,
        Err(err) => {
            eprintln!("  {} {:#}", msg().mayday_captain, err);
            HAD_ERRORS.store(true, Ordering::Relaxed);
            return;
        }
    };

    captain_log(total);
    let m = msg();
    if let Some(max_bytes) = config.max_bytes {
        process_files_with_max(&final_tasks, &[output_base], config, max_bytes, max_workers, input_errors, start);
        return;
    }
    let pb = make_progress_bar(total, config.cut);

    let (failed, in_total, out_total) = run_planned_files(&final_tasks, config, max_workers, pb, 0);
    let errors = input_errors + failed;
    voyage_summary(Voyage::Files(total), start.elapsed(), errors, Some((in_total, out_total)));
    eprintln!("  {}", m.output_label.replacen("{}", &output_location(&output_base), 1));
    finish_voyage(config.cut, errors == 0, out_total < in_total);
    if errors > 0 {
        HAD_ERRORS.store(true, Ordering::Relaxed);
    }
}

// Mixed batches share this worker loop, but report a single combined result.
fn run_planned_files(
    final_tasks: &[(PathBuf, PathBuf)],
    config: &Config,
    max_workers: usize,
    pb: Option<ProgressBar>,
    completed: usize,
) -> (usize, u64, u64) {
    let m = msg();
    let total = completed + final_tasks.len();
    let progress = Mutex::new(completed);
    let stat_in = Arc::new(AtomicU64::new(0));
    let stat_out = Arc::new(AtomicU64::new(0));
    let preview_avoid: Option<HashSet<String>> = config
        .preview_dir
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|_| {
            let mut set = HashSet::with_capacity(final_tasks.len() * 2);
            for (input, out) in final_tasks {
                set.insert(normalized_path_key(input));
                set.insert(normalized_path_key(out));
            }
            set
        });

    let task_idx = AtomicUsize::new(0);
    let (tx, rx) = std::sync::mpsc::channel();
    let task_idx = &task_idx;
    let preview_avoid = preview_avoid.as_ref();
    let progress = &progress;
    let stat_in = &stat_in;
    let stat_out = &stat_out;
    let pb = &pb;

    std::thread::scope(|s| {
        for _ in 0..max_workers {
            let tx = tx.clone();
            s.spawn(move || {
                loop {
                    let idx = task_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= final_tasks.len() { break; }
                    let (input, final_path) = &final_tasks[idx];

                    #[cfg(feature = "bg")]
                    let frame = cut_frame_config(config, pb, idx);
                    #[cfg(feature = "bg")]
                    let config = frame.as_ref().unwrap_or(config);
                    let result = run_safely(|| process_image(input, config, final_path, preview_avoid));

                    let (in_meta, out_meta) = match &result {
                        Ok((out_path, _)) => (
                            fs::metadata(fs_path(input)).ok(),
                            fs::metadata(fs_path(out_path)).ok(),
                        ),
                        Err(_) => (None, None),
                    };
                    let in_size = in_meta.as_ref().map(|m| m.len()).unwrap_or(1);
                    let out_size = out_meta.as_ref().map(|m| m.len()).unwrap_or(1);

                    // Assign the number and print all lines for one file together.
                    // File work, metadata reads and the result channel stay outside this lock.
                    let mut printed = progress.lock().unwrap_or_else(|e| e.into_inner());
                    *printed += 1;
                    let current = *printed;
                    if let Some(pb) = pb { pb.inc(1); }
                    let formatted = match &result {
                        Ok((out_path, _)) => {
                            let pct = (out_size as f64 / in_size as f64) * 100.0;
                            let change_pct = ((in_size as f64 - out_size as f64) / in_size as f64 * 100.0).abs();
                            let diff_str = if out_size < in_size {
                                (if config.cut { "-{}, -{:.0}%" } else { m.diff_down })
                                    .replacen("{}", &human_size(in_size.saturating_sub(out_size)), 1)
                                    .replacen("{:.0}", &format!("{:.0}", change_pct), 1)
                            } else {
                                (if config.cut { "+{}, +{:.0}%" } else { m.diff_up })
                                    .replacen("{}", &human_size(out_size.saturating_sub(in_size)), 1)
                                    .replacen("{:.0}", &format!("{:.0}", change_pct), 1)
                            };
                            fill_braces(
                                m.file_line,
                                &[
                                    current.to_string(),
                                    total.to_string(),
                                    short_name(&input.file_name().unwrap_or_default().to_string_lossy(), 28).to_string(),
                                    short_name(&out_path.file_name().unwrap_or_default().to_string_lossy(), 28).to_string(),
                                    human_size(in_size).to_string(),
                                    human_size(out_size).to_string(),
                                    diff_str.to_string(),
                                    file_remark(input, pct, config),
                                ],
                            )
                        }
                        Err(_) => m.file_error
                            .replacen("{}", &current.to_string(), 1)
                            .replacen("{}", &total.to_string(), 1)
                            .replacen("{}", &short_name(&input.file_name().unwrap_or_default().to_string_lossy(), 28), 1),
                    };

                    match pb {
                        Some(pb) => pb.println(formatted),
                        None => eprintln!("{}", formatted),
                    }

                    if let Ok((_, Some(note))) = &result {
                        let text = msg().note_upscale
                            .replacen("{}", &note.w0.to_string(), 1)
                            .replacen("{}", &note.h0.to_string(), 1)
                            .replacen("{}", &note.tw.to_string(), 1)
                            .replacen("{}", &note.th.to_string(), 1);
                        let line = format!(
                            "  {}  {}",
                            input.file_name().unwrap_or_default().to_string_lossy(),
                            text
                        );
                        match pb {
                            Some(pb) => pb.println(line),
                            None => eprintln!("{}", line),
                        }
                    }

                    if let Err(e) = &result {
                        let detail = format!("  MAYDAY! {} — {}", input.file_name().unwrap_or_default().to_string_lossy(), e);
                        match pb {
                            Some(pb) => pb.println(detail),
                            None => eprintln!("{}", detail),
                        }
                    }

                    if config.shanty {
                        let shanty = format!("  {}", next_shanty());
                        match pb {
                            Some(pb) => pb.println(shanty),
                            None => eprintln!("{}", shanty),
                        }
                    }

                    drop(printed);

                    if let (Some(in_meta), Some(out_meta)) = (&in_meta, &out_meta) {
                        stat_in.fetch_add(in_meta.len(), Ordering::Relaxed);
                        stat_out.fetch_add(out_meta.len(), Ordering::Relaxed);
                    }

                    let out_tuple = (input.clone(), result.map(|(p, _)| p).map_err(|e| format!("{}", e)), current);
                    let _ = tx.send((idx, out_tuple));
                }
            });
        }
        drop(tx);
    });

    let mut results: Vec<_> = rx.into_iter().collect();
    results.sort_by_key(|(i, _)| *i); 

    if let Some(pb) = pb {
        pb.finish_and_clear();
    }

    let in_total = stat_in.load(Ordering::Relaxed);
    let out_total = stat_out.load(Ordering::Relaxed);
    let mut errors = 0;

    for (_, (input, result, _)) in &results {
        let fl = input.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        if let Some(idx) = easter_index(&fl) {
            eprintln!("  {}", m.easter[idx]);
        }
        if result.is_err() {
            errors += 1;
        }
    }

    (errors, in_total, out_total)
}

// ── --max engine ──────────────────────────────────────────────

#[derive(Clone)]
struct StagedEntry {
    input_path: PathBuf,
    final_path: PathBuf,
    staged_path: PathBuf,
    in_bytes: u64,
    out_bytes: u64,
    out_w: u32,
    out_h: u32,
    current_quality: u8,
    can_adjust_quality: bool,
    can_resize: bool,
    is_vector_pdf: bool,
    upscale_note: Option<UpscaleNote>,
    applied_cap: Option<u32>,
    trim_pad_scale: Option<f64>,
}

impl StagedEntry {
    fn long_side(&self) -> u32 {
        self.out_w.max(self.out_h)
    }
}

#[derive(Clone)]
enum TaskOutcome {
    Ok(StagedEntry),
    Err(String),
}

#[derive(Clone)]
struct CandidateSet {
    entries: Vec<TaskOutcome>,
    out_total: u64,
    applied_quality: Option<u8>,
    applied_cap: Option<u32>,
    reencode_failed: HashSet<usize>,
}

impl CandidateSet {
    fn reencode_errors(&self) -> usize {
        self.reencode_failed.len()
    }
}

struct MaxEngineResult {
    entries: Vec<TaskOutcome>,
    ok_count: usize,
    error_count: usize,
    reencode_errors: usize,
    in_total: u64,
    out_total: u64,
    max_bytes: u64,
    limit_met: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    passes: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    stage4_cache_hits: usize,
    applied_quality: Option<u8>,
    applied_cap: Option<u32>,
}

trait MemEvictor: Sync {
    fn cache_gen(&self) -> u64;
    fn evict_one(&self) -> bool;
}

fn acquire_budget_with_evict(
    budget: &MemBudget,
    need: u64,
    evictor: Option<&dyn MemEvictor>,
) -> bool {
    match evictor {
        Some(ev) => budget.acquire_with_evict(need, || ev.cache_gen(), || ev.evict_one()),
        None => budget.acquire(need),
    }
}

fn upgrade_permit_with_evict<'a>(
    budget: &'a MemBudget,
    held: MemPermit<'a>,
    full_need: u64,
    on_release: impl FnOnce(),
    evictor: Option<&dyn MemEvictor>,
) -> PermitUpgrade<'a> {
    match evictor {
        Some(ev) => budget.upgrade_permit_with_evict(
            held,
            full_need,
            on_release,
            || ev.cache_gen(),
            || ev.evict_one(),
        ),
        None => budget.upgrade_permit_with_evict(held, full_need, on_release, || 0, || false),
    }
}

fn stage4_cache_enabled(config: &Config) -> bool {
    max_size::quality_adjustment_allowed(config, false)
        && max_size::quality_floor(config.format).is_some_and(|floor| config.quality > floor)
}

// ImageBuffer may retain spare capacity. Include it in the cache reservation.
fn raster_storage(img: &image::DynamicImage) -> u64 {
    use image::DynamicImage::*;
    fn bytes<T>(v: &Vec<T>) -> u64 {
        v.capacity().saturating_mul(std::mem::size_of::<T>()) as u64
    }
    match img {
        ImageLuma8(b) => bytes(b.as_raw()),
        ImageLumaA8(b) => bytes(b.as_raw()),
        ImageRgb8(b) => bytes(b.as_raw()),
        ImageRgba8(b) => bytes(b.as_raw()),
        ImageLuma16(b) => bytes(b.as_raw()),
        ImageLumaA16(b) => bytes(b.as_raw()),
        ImageRgb16(b) => bytes(b.as_raw()),
        ImageRgba16(b) => bytes(b.as_raw()),
        ImageRgb32F(b) => bytes(b.as_raw()),
        ImageRgba32F(b) => bytes(b.as_raw()),
        _ => u64::MAX,
    }
}

fn cached_decoded_weight(
    img: &image::DynamicImage,
    icc: Option<&[u8]>,
    exif: Option<&[u8]>,
) -> u64 {
    raster_need(img.width(), img.height())
        .saturating_add(icc.map_or(0, |v| v.len() as u64))
        .saturating_add(exif.map_or(0, |v| v.len() as u64))
}

struct CachedDecoded<'a> {
    img: image::DynamicImage,
    icc: Option<Vec<u8>>,
    exif: Option<Vec<u8>>,
    #[allow(dead_code)]
    permit: MemPermit<'a>,
    weight: u64,
}

struct Stage4CacheInner<'a, K> {
    entries: HashMap<K, Arc<CachedDecoded<'a>>>,
    used_bytes: u64,
}

// The two Max stages never own separate quotas. A run caches either the
// encoder input for quality search, or the unscaled raster for size search.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CachePoint {
    Encoder,
    BeforeResize,
}

struct Stage4Cache<'a, K> {
    point: CachePoint,
    budget: &'a MemBudget,
    quota: u64,
    inner: Mutex<Stage4CacheInner<'a, K>>,
    gen: AtomicU64,
    #[cfg_attr(not(test), allow(dead_code))]
    hits: AtomicUsize,
}

struct CacheBorrow<'a, 'b, K> {
    entry: Option<Arc<CachedDecoded<'a>>>,
    cache: &'b Stage4Cache<'a, K>,
}

impl<'a, K> CacheBorrow<'a, '_, K> {
    fn decoded(&self) -> &CachedDecoded<'a> {
        self.entry.as_ref().unwrap()
    }
}

impl<K> Drop for CacheBorrow<'_, '_, K> {
    fn drop(&mut self) {
        self.entry.take();
        self.cache.gen.fetch_add(1, Ordering::SeqCst);
        self.cache.budget.notify_waiters();
    }
}

impl<'a, K: Eq + std::hash::Hash + Clone> Stage4Cache<'a, K> {
    fn new(budget: &'a MemBudget) -> Self {
        Self::new_with_quota(budget, budget.total() / 4)
    }

    fn new_with_quota(budget: &'a MemBudget, quota: u64) -> Self {
        Self {
            budget,
            point: CachePoint::Encoder,
            quota: quota.min(budget.total()),
            inner: Mutex::new(Stage4CacheInner {
                entries: HashMap::new(),
                used_bytes: 0,
            }),
            gen: AtomicU64::new(0),
            hits: AtomicUsize::new(0),
        }
    }

    fn try_insert_parts(
        &self,
        key: K,
        img: image::DynamicImage,
        icc: Option<Vec<u8>>,
        exif: Option<Vec<u8>>,
        existing_permit: Option<MemPermit<'a>>,
    ) -> bool {
        let storage = raster_storage(&img)
            .saturating_add(icc.as_ref().map_or(0, |b| b.capacity() as u64))
            .saturating_add(exif.as_ref().map_or(0, |b| b.capacity() as u64));
        let weight = match self.point {
            CachePoint::Encoder => storage.max(cached_decoded_weight(&img, icc.as_deref(), exif.as_deref())),
            CachePoint::BeforeResize => storage,
        };
        if weight == 0 || weight > self.quota {
            drop(existing_permit);
            return false;
        }
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.used_bytes.saturating_add(weight) > self.quota {
                drop(inner);
                drop(existing_permit);
                return false;
            }
            inner.used_bytes = inner.used_bytes.saturating_add(weight);
        }

        let final_permit = match existing_permit {
            Some(mut permit) => {
                if permit.need >= weight {
                    permit.shrink_to(weight);
                    permit
                } else {
                    let delta = weight - permit.need;
                    if self.budget.try_acquire(delta) {
                        permit.need = weight;
                        permit
                    } else {
                        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                        inner.used_bytes = inner.used_bytes.saturating_sub(weight);
                        drop(inner);
                        drop(permit);
                        return false;
                    }
                }
            }
            None => {
                if self.budget.try_acquire(weight) {
                    MemPermit {
                        budget: self.budget,
                        need: weight,
                    }
                } else {
                    let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    inner.used_bytes = inner.used_bytes.saturating_sub(weight);
                    return false;
                }
            }
        };

        let replaced = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let old = inner.entries.insert(
                key,
                Arc::new(CachedDecoded {
                    img,
                    icc,
                    exif,
                    permit: final_permit,
                    weight,
                }),
            );
            if let Some(ref prev) = old {
                inner.used_bytes = inner.used_bytes.saturating_sub(prev.weight);
            }
            old
        };
        drop(replaced);
        self.gen.fetch_add(1, Ordering::SeqCst);
        self.budget.notify_waiters();
        true
    }

    fn dims(&self, key: &K) -> Option<(u32, u32)> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .entries
            .get(key)
            .map(|e| (e.img.width(), e.img.height()))
    }

    fn get_borrow(&self, key: &K) -> Option<CacheBorrow<'a, '_, K>> {
        let entry = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.entries.get(key).cloned()
        }?;
        self.hits.fetch_add(1, Ordering::Relaxed);
        Some(CacheBorrow {
            entry: Some(entry),
            cache: self,
        })
    }

    fn trim_for_headroom(&self, required_headroom: u64) {
        let max_allowed = self
            .budget
            .total()
            .saturating_sub(required_headroom)
            .min(self.quota);
        let mut evicted: Vec<Arc<CachedDecoded<'a>>> = Vec::new();
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            while inner.used_bytes > max_allowed {
                let victim = inner
                    .entries
                    .iter()
                    .filter(|(_, arc)| Arc::strong_count(arc) == 1)
                    .max_by_key(|(_, arc)| arc.weight)
                    .map(|(k, _)| k.clone());
                let Some(key) = victim else {
                    break;
                };
                if let Some(arc) = inner.entries.remove(&key) {
                    inner.used_bytes = inner.used_bytes.saturating_sub(arc.weight);
                    evicted.push(arc);
                }
            }
        }
        drop(evicted);
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn hits(&self) -> usize {
        self.hits.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).entries.len()
    }

    #[cfg(test)]
    fn used_bytes(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .used_bytes
    }
}

impl<K: Eq + std::hash::Hash + Clone> Stage4Cache<'static, K> {
    fn try_insert_decoded(&self, key: K, mut decoded: Decoded) -> bool {
        let permit = decoded.permit.take();
        self.try_insert_parts(key, decoded.img, decoded.icc, decoded.exif, permit)
    }
}

impl<K: Eq + std::hash::Hash + Clone + Send + Sync> MemEvictor for Stage4Cache<'_, K> {
    fn cache_gen(&self) -> u64 {
        self.gen.load(Ordering::SeqCst)
    }

    fn evict_one(&self) -> bool {
        let removed = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let victim = inner
                .entries
                .iter()
                .filter(|(_, arc)| Arc::strong_count(arc) == 1)
                .max_by_key(|(_, arc)| arc.weight)
                .map(|(k, _)| k.clone());
            match victim {
                Some(key) => {
                    if let Some(arc) = inner.entries.remove(&key) {
                        inner.used_bytes = inner.used_bytes.saturating_sub(arc.weight);
                        Some(arc)
                    } else {
                        None
                    }
                }
                None => None,
            }
        };
        if let Some(arc) = removed {
            drop(arc);
            true
        } else {
            false
        }
    }
}

fn size_allows_upscale(base: Option<&Size>) -> bool {
    match base {
        Some(Size::Width(_) | Size::Height(_) | Size::LongEdge(_) | Size::Dimensions(_, _)) => true,
        Some(Size::Percent(p)) => *p > 1.0,
        Some(Size::MaxLongEdge(_)) | None => false,
    }
}

fn capped_target_size(base: Option<&Size>, cap_long_side: u32) -> Option<Size> {
    match base {
        Some(Size::Dimensions(tw, th)) => {
            let (w, h) = max_size::cap_dimensions(*tw, *th, cap_long_side);
            Some(Size::Dimensions(w, h))
        }
        _ if size_allows_upscale(base) => Some(Size::LongEdge(cap_long_side)),
        _ => Some(Size::MaxLongEdge(cap_long_side)),
    }
}

fn stage5_trim_pad_scale(base_long: u32, cap: u32) -> Option<f64> {
    if base_long > 0 {
        Some((cap as f64 / base_long as f64).min(1.0))
    } else {
        None
    }
}

fn is_cross_device_err(err: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        err.raw_os_error() == Some(17) // ERROR_NOT_SAME_DEVICE
    }
    #[cfg(not(windows))]
    {
        err.raw_os_error() == Some(libc::EXDEV)
    }
}

#[cfg(target_os = "windows")]
fn rename_no_replace(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let src_fs = fs_path(src);
    let dst_fs = fs_path(dst);
    let src_wide: Vec<u16> = src_fs.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let dst_wide: Vec<u16> = dst_fs.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let ok = unsafe { MoveFileExW(src_wide.as_ptr(), dst_wide.as_ptr(), 0) };
    if ok != 0 {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    if matches!(err.raw_os_error(), Some(80 | 183)) {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, err));
    }
    Err(err)
}

#[cfg(not(target_os = "windows"))]
fn rename_no_replace(src: &Path, dst: &Path) -> std::io::Result<()> {
    let src_fs = fs_path(src);
    let dst_fs = fs_path(dst);
    match fs::hard_link(&src_fs, &dst_fs) {
        Ok(()) => {
            let _ = fs::remove_file(&src_fs);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::EOPNOTSUPP | libc::ENOTSUP | libc::ENOSYS | libc::EPERM | libc::EACCES)
            ) =>
        {
            match fs::OpenOptions::new().write(true).create_new(true).open(&dst_fs) {
                Ok(mut dst_file) => {
                    let copy_res = fs::File::open(&src_fs)
                        .and_then(|mut src_file| std::io::copy(&mut src_file, &mut dst_file));
                    drop(dst_file);
                    match copy_res {
                        Ok(_) => {
                            let _ = fs::remove_file(&src_fs);
                            Ok(())
                        }
                        Err(io_err) => {
                            let _ = fs::remove_file(&dst_fs);
                            Err(io_err)
                        }
                    }
                }
                Err(create_err) => Err(create_err),
            }
        }
        Err(e) => Err(e),
    }
}

fn next_collision_path(base: &Path, attempt: u32) -> PathBuf {
    let stem = base.file_stem().unwrap_or_default().to_string_lossy();
    let ext = base.extension().and_then(|e| e.to_str());
    let suffix = if attempt <= 1000 {
        format!("_{attempt}")
    } else {
        format!("_{:08x}{:08x}", fastrand::u32(..), attempt)
    };
    let ext_len = ext.map_or(0, |e| if e.is_empty() { 0 } else { e.len() + 1 });
    let max_stem_chars = 250usize.saturating_sub(suffix.len() + ext_len).max(1);
    let stem_fit: String = if stem.chars().count() > max_stem_chars {
        stem.chars().take(max_stem_chars).collect()
    } else {
        stem.into_owned()
    };
    let file_name = match ext {
        Some(e) if !e.is_empty() => format!("{stem_fit}{suffix}.{e}"),
        _ => format!("{stem_fit}{suffix}"),
    };
    base.with_file_name(file_name)
}

fn publish_temp_no_replace(tmp: &Path, preferred: &Path, start_attempt: u32) -> Result<PathBuf> {
    let mut attempt = start_attempt;
    loop {
        let candidate = if attempt == 0 {
            preferred.to_path_buf()
        } else {
            next_collision_path(preferred, attempt)
        };
        match rename_no_replace(tmp, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                attempt = attempt.saturating_add(1);
                continue;
            }
            Err(err) => return Err(err.into()),
        }
    }
}

fn finalize_staged_file(staged: &Path, final_path: &Path, allow_replace: bool) -> Result<PathBuf> {
    ensure_dir(final_path)?;
    let src = fs_path(staged);
    if allow_replace {
        let dst = fs_path(final_path);
        return match fs::rename(&src, &dst) {
            Ok(()) => Ok(final_path.to_path_buf()),
            Err(err) if is_cross_device_err(&err) => {
                let mut guard = copy_file_to_exclusive_temp(&src, final_path)?;
                fs::rename(guard.path(), &dst)?;
                guard.disarm();
                let _ = fs::remove_file(&src);
                Ok(final_path.to_path_buf())
            }
            Err(err) => Err(err.into()),
        };
    }

    let mut attempt = 0u32;
    loop {
        let candidate = if attempt == 0 {
            final_path.to_path_buf()
        } else {
            next_collision_path(final_path, attempt)
        };
        match rename_no_replace(&src, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                attempt = attempt.saturating_add(1);
                continue;
            }
            Err(err) if is_cross_device_err(&err) => {
                let mut guard = copy_file_to_exclusive_temp(&src, &candidate)?;
                let published = publish_temp_no_replace(guard.path(), final_path, attempt)?;
                guard.disarm();
                let _ = fs::remove_file(&src);
                return Ok(published);
            }
            Err(err) => return Err(err.into()),
        }
    }
}

#[cfg(test)]
fn process_image_staged(
    input: &Path,
    final_path: &Path,
    staged_path: &Path,
    config: &Config,
    applied_cap: Option<u32>,
) -> Result<StagedEntry> {
    process_image_staged_with_cache(input, final_path, staged_path, config, applied_cap, None, None)
}

#[allow(clippy::too_many_arguments)]
fn process_image_staged_with_cache(
    input: &Path,
    final_path: &Path,
    staged_path: &Path,
    config: &Config,
    applied_cap: Option<u32>,
    cache_insert: Option<(&Stage4Cache<'static, usize>, usize)>,
    evictor: Option<&dyn MemEvictor>,
) -> Result<StagedEntry> {
    if same_path(final_path, input) {
        anyhow::bail!("{}", msg().err_overwrite.replacen("{}", &input.display().to_string(), 1));
    }
    if fs_path(final_path).is_dir() {
        anyhow::bail!("{}", msg().err_output_is_dir.replacen("{}", &final_path.display().to_string(), 1));
    }
    let in_bytes = fs::metadata(fs_path(input)).map(|m| m.len()).unwrap_or(0);
    let (raw, file_permit) = read_input_with_evict(input, evictor)?;

    let vector = (config.format == ImageFormat::Pdf).then_some(config);
    let PreparedInput { raw, permit: file_permit, svg, page } =
        prepare_input(input, raw, file_permit, vector, evictor)?;
    let svg_render = svg.as_ref().map(|s| parsed_svg_dims(s, config));
    if let (Some(page), Some(((tw, th), true))) = (page, svg_render) {
        ensure_dir(staged_path)?;
        let bytes = crate::pdf::page_pdf(page)?;
        let out_bytes = bytes.len() as u64;
        write_exclusive_file(&fs_path(staged_path), &bytes)?;
        return Ok(StagedEntry {
            input_path: input.to_path_buf(),
            final_path: final_path.to_path_buf(),
            staged_path: staged_path.to_path_buf(),
            in_bytes,
            out_bytes,
            out_w: tw,
            out_h: th,
            current_quality: config.quality,
            can_adjust_quality: false,
            can_resize: false,
            is_vector_pdf: true,
            upscale_note: None,
            applied_cap: None,
            trim_pad_scale: None,
        });
    }

    // SVG raster dimensions and JPEG scaled IDCT depend on the requested cap.
    let cache_insert = cache_insert.filter(|(c, _)| {
        c.point == CachePoint::Encoder || (svg.is_none() && !can_scale_jpeg(&raw))
    });
    let mut source = None;
    let retain = cache_insert.is_some_and(|(c, _)| c.point == CachePoint::BeforeResize);
    let (mut decoded, upscale) = run_pipeline_retaining_source(
        raw, config, input, svg, svg_render, file_permit, evictor,
        retain.then_some(&mut source),
    )?;
    let out_w = decoded.img.width();
    let out_h = decoded.img.height();
    let exif = if config.keep_exif { decoded.exif.as_deref() } else { None };
    let bytes = encode_to_vec(&decoded.img, config, decoded.icc.as_deref(), exif)?;
    if let Some((cache, key)) = cache_insert {
        if let Some((img, permit)) = source {
            cache.try_insert_parts(key, img, decoded.icc.take(), decoded.exif.take(), Some(permit));
            drop(decoded);
        } else if !retain || config.target_size.is_none() {
            cache.try_insert_decoded(key, decoded);
        } else {
            drop(decoded);
        }
    } else {
        decoded.release_permit();
        drop(decoded);
    }
    let out_bytes = bytes.len() as u64;
    ensure_dir(staged_path)?;
    write_exclusive_file(&fs_path(staged_path), &bytes)?;

    Ok(StagedEntry {
        input_path: input.to_path_buf(),
        final_path: final_path.to_path_buf(),
        staged_path: staged_path.to_path_buf(),
        in_bytes,
        out_bytes,
        out_w,
        out_h,
        current_quality: config.quality,
        can_adjust_quality: max_size::quality_adjustment_allowed(config, false),
        can_resize: true,
        is_vector_pdf: false,
        upscale_note: upscale,
        applied_cap,
        trim_pad_scale: config.trim_pad_scale,
    })
}

fn encode_staged_from_cache(
    prev: &StagedEntry,
    staged_path: &Path,
    file_cfg: &Config,
    cache: &Stage4Cache<'static, usize>,
    task_idx: usize,
    applied_cap: Option<u32>,
) -> Result<Option<StagedEntry>> {
    if (cache.point == CachePoint::BeforeResize) != applied_cap.is_some() {
        return Ok(None);
    }
    let Some((w, h)) = cache.dims(&task_idx) else {
        return Ok(None);
    };
    let target = if applied_cap.is_some() {
        let Some(size @ (Size::LongEdge(_) | Size::MaxLongEdge(_))) = &file_cfg.target_size else {
            return Ok(None);
        };
        planned_dims(size, w, h)
    } else {
        (w, h)
    };
    let encode_need = encode_need_for(target.0, target.1, file_cfg.format);
    let budget = mem_budget();
    if applied_cap.is_some() {
        // A cache miss, including memory pressure, must be safe to retry from disk.
        if !budget.try_acquire(encode_need) { return Ok(None); }
    } else if !budget.acquire_with_evict(encode_need, || cache.cache_gen(), || cache.evict_one()) {
        return Err(mem_too_large_err(encode_need, budget.total()));
    }
    let mut encode_permit = MemPermit {
        budget,
        need: encode_need,
    };
    let Some(borrow) = cache.get_borrow(&task_idx) else {
        drop(encode_permit);
        return Ok(None);
    };
    let cached = borrow.decoded();
    let (out_w, out_h) = target;
    let resized = if target != (w, h) {
        if check_running_memory().is_err() {
            return Ok(None);
        }
        let mut guard = StageBudget {
            input: Some(&prev.input_path), retain: None, permit: &mut encode_permit, input_bytes: 0,
            // The resize estimate includes only live pixels, not spare capacity or metadata.
            held_already: cached.img.as_bytes().len() as u64, evictor: Some(cache),
        };
        let bpp = u64::from(cached.img.color().bytes_per_pixel());
        let mut sb = Some(&mut guard);
        if check_resize_target(w, h, out_w, out_h, bpp, cached.img.color().has_alpha(), &mut sb).is_err() {
            return Ok(None);
        }
        let Ok(result) = resize_borrowed(&cached.img, out_w, out_h, ResizeOptions::new(), &mut sb) else {
            return Ok(None);
        };
        Some(result)
    } else {
        None
    };
    let img = resized.as_ref().unwrap_or(&cached.img);
    if applied_cap.is_some() {
        let need = output_encode_need(img, file_cfg.format);
        if adjust_permit_for_encode(&mut encode_permit, need, 0, Some(cache)).is_err() {
            return Ok(None);
        }
    }
    if file_cfg.profile && applied_cap.is_some() {
        eprintln!("  max_source_reuse={w}x{h} output={out_w}x{out_h}");
    }
    let exif = if file_cfg.keep_exif {
        cached.exif.as_deref()
    } else {
        None
    };
    let bytes = encode_to_vec(img, file_cfg, cached.icc.as_deref(), exif)?;
    drop(resized);
    drop(borrow);
    drop(encode_permit);
    let out_bytes = bytes.len() as u64;
    ensure_dir(staged_path)?;
    write_exclusive_file(&fs_path(staged_path), &bytes)?;

    Ok(Some(StagedEntry {
        input_path: prev.input_path.clone(),
        final_path: prev.final_path.clone(),
        staged_path: staged_path.to_path_buf(),
        in_bytes: prev.in_bytes,
        out_bytes,
        out_w,
        out_h,
        current_quality: file_cfg.quality,
        can_adjust_quality: max_size::quality_adjustment_allowed(file_cfg, false),
        can_resize: true,
        is_vector_pdf: false,
        upscale_note: if applied_cap.is_none() {
            prev.upscale_note
        } else {
            (out_w > w || out_h > h).then_some(UpscaleNote { w0: w, h0: h, tw: out_w, th: out_h })
        },
        applied_cap,
        trim_pad_scale: file_cfg.trim_pad_scale,
    }))
}

fn staged_file_path(staging_dir: &Path, pass_id: usize, task_idx: usize, ext: &str) -> PathBuf {
    staging_dir.join(format!("p{}_{}.{}", pass_id, task_idx, ext))
}

fn sum_staged_bytes(entries: &[TaskOutcome]) -> u64 {
    entries
        .iter()
        .filter_map(|o| match o {
            TaskOutcome::Ok(e) => Some(e.out_bytes),
            TaskOutcome::Err(_) => None,
        })
        .fold(0u64, u64::saturating_add)
}

#[allow(clippy::too_many_arguments)]
fn reencode_subset(
    base: &CandidateSet,
    pass_id: usize,
    staging_dir: &Path,
    ext: &str,
    plan: &[(usize, Config, Option<u32>)],
    max_workers: usize,
    pb: &Option<ProgressBar>,
    stage4_cache: Option<&Stage4Cache<'static, usize>>,
) -> CandidateSet {
    if plan.is_empty() {
        return base.clone();
    }
    if let Some(cache) = stage4_cache {
        let max_encode_need = plan
            .iter()
            .filter(|(_, _, cap)| cap.is_none())
            .filter_map(|(task_idx, fc, _)| {
                cache
                    .dims(task_idx)
                    .map(|(w, h)| encode_need_for(w, h, fc.format))
            })
            .max()
            .unwrap_or(0);
        cache.trim_for_headroom(max_encode_need);
    }
    set_avif_threads(plan.len(), max_workers);
    if let Some(ref pb) = pb {
        pb.set_length(plan.len() as u64);
        pb.set_position(0);
    }
    let next_idx = AtomicUsize::new(0);
    let (tx, rx) = std::sync::mpsc::channel();
    let next_idx = &next_idx;
    let workers = max_workers.min(plan.len()).max(1);

    std::thread::scope(|s| {
        for _ in 0..workers {
            let tx = tx.clone();
            s.spawn(move || loop {
                let i = next_idx.fetch_add(1, Ordering::Relaxed);
                if i >= plan.len() {
                    break;
                }
                let (task_idx, ref file_cfg, applied_cap) = plan[i];
                if let TaskOutcome::Ok(ref prev) = base.entries[task_idx] {
                    let staged_path = staged_file_path(staging_dir, pass_id, task_idx, ext);
                    let res = run_safely(|| {
                        if let Some(cache) = stage4_cache {
                            if let Some(entry) = encode_staged_from_cache(
                                prev,
                                &staged_path,
                                file_cfg,
                                cache,
                                task_idx,
                                applied_cap,
                            )? {
                                return Ok(entry);
                            }
                        }
                        process_image_staged_with_cache(
                            &prev.input_path,
                            &prev.final_path,
                            &staged_path,
                            file_cfg,
                            applied_cap,
                            None,
                            stage4_cache.map(|c| c as &dyn MemEvictor),
                        )
                    });
                    if let Some(ref pb) = pb {
                        pb.inc(1);
                    }
                    let _ = tx.send((task_idx, res));
                }
            });
        }
        drop(tx);
    });

    let mut entries = base.entries.clone();
    let mut reencode_failed = base.reencode_failed.clone();
    for (task_idx, res) in rx {
        match res {
            Ok(entry) => {
                entries[task_idx] = TaskOutcome::Ok(entry);
                reencode_failed.remove(&task_idx);
            }
            Err(err) => {
                reencode_failed.insert(task_idx);
                let name = match &base.entries[task_idx] {
                    TaskOutcome::Ok(prev) => prev
                        .input_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    TaskOutcome::Err(_) => format!("#{}", task_idx),
                };
                let warn = format!("  ⚠ {} — {:#}", name, err);
                if let Some(ref pb) = pb {
                    pb.println(warn);
                } else {
                    eprintln!("{}", warn);
                }
            }
        }
    }
    let out_total = sum_staged_bytes(&entries);
    CandidateSet {
        entries,
        out_total,
        applied_quality: base.applied_quality,
        applied_cap: base.applied_cap,
        reencode_failed,
    }
}

fn collect_staged_keep_paths(sets: &[&CandidateSet]) -> Vec<PathBuf> {
    let mut keep = Vec::new();
    for set in sets {
        for outcome in &set.entries {
            if let TaskOutcome::Ok(entry) = outcome {
                keep.push(entry.staged_path.clone());
            }
        }
    }
    keep
}

fn effective_entry_suffix(entry: &StagedEntry, config: &Config) -> String {
    let eff_size = match entry.applied_cap {
        Some(cap) => capped_target_size(config.target_size.as_ref(), cap),
        None => config.target_size.clone(),
    };
    build_suffix_with(config, eff_size.as_ref(), entry.current_quality)
}

fn recompute_max_entry_paths(entries: &mut [TaskOutcome], config: &Config) {
    if config.keep_names || config.allows_explicit_replace() {
        return;
    }
    let base_suffix = build_suffix(config);
    let any_changed = entries.iter().any(|o| match o {
        TaskOutcome::Ok(entry) => effective_entry_suffix(entry, config) != base_suffix,
        TaskOutcome::Err(_) => false,
    });
    if !any_changed {
        return;
    }

    let ext = config.format.extension();
    let mut used_paths: HashSet<String> = HashSet::new();
    for outcome in entries.iter() {
        if let TaskOutcome::Ok(entry) = outcome {
            used_paths.insert(normalized_path_key(&entry.input_path));
        }
    }
    let mut disk_check_cache: HashMap<String, bool> = HashMap::new();

    for outcome in entries.iter_mut() {
        let TaskOutcome::Ok(entry) = outcome else {
            continue;
        };
        let parent = entry
            .final_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let check_disk = *disk_check_cache
            .entry(normalized_path_key(&parent))
            .or_insert_with(|| dir_may_have_entries(&parent));
        let stem = entry
            .input_path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy();
        let suffix = effective_entry_suffix(entry, config);
        let base = parent.join(format!("{}{}.{}", stem, suffix, ext));
        let collides = |p: &Path| {
            used_paths.contains(&normalized_path_key(p))
                || (check_disk && fs_path(p).exists())
                || same_path(p, &entry.input_path)
        };
        let final_path = if collides(&base) {
            let mut counter = 1u32;
            loop {
                let candidate = parent.join(format!("{}_{}{}.{}", stem, counter, suffix, ext));
                if !collides(&candidate) {
                    break candidate;
                }
                counter += 1;
            }
        } else {
            base
        };
        used_paths.insert(normalized_path_key(&final_path));
        entry.final_path = final_path;
    }
}

// Every refinement probes above the best known fitting setting.
// A failed or oversized retry must never displace a complete fitting result.
fn prefer_max_result(bytes: u64, best: u64, limit: u64, errors: usize) -> bool {
    if best <= limit { errors == 0 && bytes <= limit } else { bytes < best }
}

fn run_max_engine(
    final_tasks: &[(PathBuf, PathBuf)],
    staging_dir: &Path,
    config: &Config,
    max_bytes: u64,
    max_workers: usize,
    pb: &Option<ProgressBar>,
) -> MaxEngineResult {
    let ext = config.format.extension();
    let total = final_tasks.len();

    let stage4_cache: Option<Stage4Cache<'static, usize>> = if stage4_cache_enabled(config) {
        Some(Stage4Cache::new(mem_budget()))
    } else {
        None
    };

    // A change of geometry must start before the first resize. Keep this
    // limited to a final proportional resize independent of the earlier stages.
    let source_cache = (stage4_cache.is_none() && !config.crop && !config.scan && !config.cut
        && config.trim.is_none() && !config.sharpen
        && !matches!(config.target_size, Some(Size::Dimensions(..))))
        .then(|| Stage4Cache { point: CachePoint::BeforeResize, ..Stage4Cache::new(mem_budget()) });

    // ── Stage 1 (Pass 0): normal parallel pass into staging ────
    set_avif_threads(total, max_workers);
    if let Some(ref pb) = pb {
        pb.set_length(total as u64);
        pb.set_position(0);
    }
    let task_idx = AtomicUsize::new(0);
    let (tx, rx) = std::sync::mpsc::channel();
    let task_idx = &task_idx;
    let first_cache = stage4_cache.as_ref().or(source_cache.as_ref());
    let workers = max_workers.min(total).max(1);

    std::thread::scope(|s| {
        for _ in 0..workers {
            let tx = tx.clone();
            s.spawn(move || loop {
                let idx = task_idx.fetch_add(1, Ordering::Relaxed);
                if idx >= total {
                    break;
                }
                let (input, final_path) = &final_tasks[idx];
                let staged_path = staged_file_path(staging_dir, 0, idx, ext);
                let res = run_safely(|| {
                    process_image_staged_with_cache(
                        input,
                        final_path,
                        &staged_path,
                        config,
                        None,
                        first_cache.map(|c| (c, idx)),
                        first_cache.map(|c| c as &dyn MemEvictor),
                    )
                })
                .map_err(|e| format!("{}", e));
                if let Some(ref pb) = pb {
                    pb.inc(1);
                }
                let _ = tx.send((idx, res));
            });
        }
        drop(tx);
    });

    let mut pass0_raw: Vec<(usize, Result<StagedEntry, String>)> = rx.into_iter().collect();
    pass0_raw.sort_by_key(|(idx, _)| *idx);
    let entries0: Vec<TaskOutcome> = pass0_raw
        .into_iter()
        .map(|(_, r)| match r {
            Ok(e) => TaskOutcome::Ok(e),
            Err(err) => TaskOutcome::Err(err),
        })
        .collect();
    let out_total_0 = sum_staged_bytes(&entries0);
    let ok_count_0 = entries0.iter().filter(|o| matches!(o, TaskOutcome::Ok(_))).count();
    let pass0_long_sides: Vec<u32> = entries0
        .iter()
        .map(|o| match o {
            TaskOutcome::Ok(e) => e.long_side(),
            TaskOutcome::Err(_) => 0,
        })
        .collect();

    let mut best = CandidateSet {
        entries: entries0,
        out_total: out_total_0,
        applied_quality: None,
        applied_cap: None,
        reencode_failed: HashSet::new(),
    };
    let mut passes = 1usize;
    if ok_count_0 > 0 && out_total_0 > max_bytes {
        if let Some(floor) = max_size::quality_floor(config.format) {
            let full = best.clone();
            let adjustable = full.entries.iter().filter_map(|o| match o {
                TaskOutcome::Ok(e) if e.can_adjust_quality && e.current_quality > floor => Some(e.out_bytes),
                _ => None,
            }).fold(0u64, u64::saturating_add);
            max_size::search_quality(config.quality, floor, adjustable,
                out_total_0.saturating_sub(adjustable), max_bytes, |quality| {
                let plan: Vec<_> = full.entries.iter().enumerate().filter_map(|(idx, outcome)| {
                    let TaskOutcome::Ok(e) = outcome else { return None };
                    if !e.can_adjust_quality || e.current_quality <= quality { return None; }
                    let mut cfg = config.clone();
                    cfg.quality = quality;
                    Some((idx, cfg, None))
                }).collect();
                if plan.is_empty() { return None; }
                let mut candidate = reencode_subset(
                    &full, passes, staging_dir, ext, &plan, max_workers, pb, stage4_cache.as_ref(),
                );
                passes += 1;
                candidate.applied_quality = Some(quality);
                let bytes = candidate.out_total;
                if prefer_max_result(bytes, best.out_total, max_bytes, candidate.reencode_errors()) {
                    best = candidate;
                }
                max_size::prune_unused_staged_files(staging_dir, &collect_staged_keep_paths(&[&full, &best]));
                Some(bytes)
            });
        }
    }
    let stage4_cache_hits = stage4_cache.as_ref().map_or(0, |c| c.hits());
    drop(stage4_cache);

    // Every cap starts from the same full-resolution candidate. Increasing
    // the cap can restore a previously resized small file without encoding it.
    if ok_count_0 > 0 && best.out_total > max_bytes {
        let full = best.clone();
        let items: Vec<_> = full.entries.iter().filter_map(|o| match o {
            TaskOutcome::Ok(e) => Some(max_size::SizeItem {
                out_bytes: e.out_bytes, long_side: e.long_side(), can_resize: e.can_resize,
            }),
            TaskOutcome::Err(_) => None,
        }).collect();
        max_size::search_caps(&items, max_bytes, |cap| {
            let plan: Vec<_> = full.entries.iter().enumerate().filter_map(|(idx, outcome)| {
                let TaskOutcome::Ok(e) = outcome else { return None };
                if !e.can_resize || e.long_side() <= cap { return None; }
                let mut cfg = config.clone();
                if e.can_adjust_quality { cfg.quality = e.current_quality; }
                cfg.target_size = capped_target_size(config.target_size.as_ref(), cap);
                cfg.trim_pad_scale = stage5_trim_pad_scale(pass0_long_sides[idx].max(e.long_side()), cap);
                Some((idx, cfg, Some(cap)))
            }).collect();
            if plan.is_empty() { return None; }
            let mut candidate = reencode_subset(
                &full, passes, staging_dir, ext, &plan, max_workers, pb, source_cache.as_ref(),
            );
            passes += 1;
            candidate.applied_cap = Some(cap);
            let bytes = candidate.out_total;
            if prefer_max_result(bytes, best.out_total, max_bytes, candidate.reencode_errors()) {
                best = candidate;
            }
            max_size::prune_unused_staged_files(staging_dir, &collect_staged_keep_paths(&[&full, &best]));
            Some(bytes)
        });
    }

    drop(source_cache);
    max_size::prune_unused_staged_files(staging_dir, &collect_staged_keep_paths(&[&best]));
    recompute_max_entry_paths(&mut best.entries, config);
    let reencode_errors = best.reencode_errors();

    // ── Finalization: move winning staged files into place ─────
    let mut final_entries = Vec::with_capacity(best.entries.len());
    let mut ok_count = 0usize;
    let mut error_count = 0usize;
    let mut in_total = 0u64;
    let mut out_total = 0u64;

    let allow_replace = config.allows_explicit_replace();
    for outcome in best.entries {
        match outcome {
            TaskOutcome::Ok(mut entry) => {
                match finalize_staged_file(&entry.staged_path, &entry.final_path, allow_replace) {
                    Ok(published) => {
                        entry.final_path = published;
                        ok_count += 1;
                        in_total = in_total.saturating_add(entry.in_bytes);
                        out_total = out_total.saturating_add(entry.out_bytes);
                        final_entries.push(TaskOutcome::Ok(entry));
                    }
                    Err(err) => {
                        error_count += 1;
                        final_entries.push(TaskOutcome::Err(format!("{}", err)));
                    }
                }
            }
            TaskOutcome::Err(err) => {
                error_count += 1;
                final_entries.push(TaskOutcome::Err(err));
            }
        }
    }

    let limit_met = ok_count > 0 && out_total <= max_bytes;
    let applied_quality = published_quality(best.applied_quality, final_entries.iter().filter_map(|item| {
        match item {
            TaskOutcome::Ok(e) if e.can_adjust_quality => Some(e.current_quality),
            _ => None,
        }
    }));
    MaxEngineResult {
        entries: final_entries,
        ok_count,
        error_count,
        reencode_errors,
        in_total,
        out_total,
        max_bytes,
        limit_met,
        passes,
        stage4_cache_hits,
        applied_quality,
        applied_cap: best.applied_cap,
    }
}

fn write_final_preview(
    entry: &StagedEntry,
    config: &Config,
    preview_avoid: Option<&HashSet<String>>,
) -> Result<()> {
    if entry.is_vector_pdf {
        return Ok(());
    }
    let stem = entry
        .input_path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    if config.format == ImageFormat::Pdf {
        let mut fc = config.clone();
        if let Some(cap) = entry.applied_cap {
            fc.target_size = capped_target_size(config.target_size.as_ref(), cap);
        }
        fc.trim_pad_scale = entry.trim_pad_scale;
        let (raw, file_permit) = read_input(&entry.input_path)?;
        let PreparedInput { raw, permit: file_permit, svg, .. } =
            prepare_input(&entry.input_path, raw, file_permit, None, None)?;
        let svg_render = svg
            .as_ref()
            .map(|s| parsed_svg_dims(s, &fc));
        let (mut decoded, _) = run_pipeline_owned_with_evict(
            raw,
            &fc,
            &entry.input_path,
            svg,
            svg_render,
            file_permit,
            None,
        )?;
        decoded.release_permit();
        write_preview_avoiding(&decoded.img, config, &stem, preview_avoid)
    } else {
        let (raw, file_permit) = read_input(&entry.final_path)?;
        let img = if let Some((jw, jh)) = JxlPrepared::prepare(&raw).map(|j| j.dims()) {
            let budget = mem_budget();
            let decode_need = raster_need(jw, jh)
                .saturating_mul(8)
                .saturating_add(256 * 1024 * 1024);
            let full_need = decode_need.saturating_add(raw.len() as u64);
            let mut raw_opt = Some(raw);
            let decode_permit = match upgrade_permit_with_evict(
                budget,
                file_permit,
                full_need,
                || {
                    raw_opt = None;
                },
                None,
            ) {
                PermitUpgrade::Kept(p) => p,
                PermitUpgrade::Reacquired(mut p) => {
                    let reread = read_file_into_permit(&entry.final_path, &mut p, None)?;
                    if let Some((rjw, rjh)) = JxlPrepared::prepare(&reread).map(|j| j.dims()) {
                        let r_decode_need = raster_need(rjw, rjh)
                            .saturating_mul(8)
                            .saturating_add(256 * 1024 * 1024);
                        let r_full_need = r_decode_need.saturating_add(reread.len() as u64);
                        if r_full_need > p.need {
                            if r_full_need > budget.total()
                                || !try_grow_permit_with_evict(&mut p, r_full_need, None)
                            {
                                return Err(mem_too_large_err(r_full_need, budget.total()));
                            }
                        } else {
                            p.shrink_to(r_full_need);
                        }
                    } else if reread.len() as u64 > p.need {
                        let need = reread.len() as u64;
                        if need > budget.total() || !try_grow_permit_with_evict(&mut p, need, None) {
                            return Err(mem_too_large_err(need, budget.total()));
                        }
                    }
                    raw_opt = Some(reread);
                    p
                }
                PermitUpgrade::TooLarge => {
                    return Err(mem_too_large_err(full_need, budget.total()));
                }
            };
            let raw_ref = raw_opt.as_deref().unwrap();
            let jxl = JxlPrepared::prepare(raw_ref)
                .ok_or_else(|| anyhow::anyhow!("{}", msg().err_decode.replacen("{}", "JPEG XL", 1)))?;
            let (img, _, _) = jxl.decode(false)?;
            drop(raw_opt);
            drop(decode_permit);
            img
        } else {
            let (img, _, _) = decode_image(&raw, Some(&entry.final_path), None, None, false)?;
            drop(raw);
            drop(file_permit);
            img
        };
        write_preview_avoiding(&img, config, &stem, preview_avoid)
    }
}

fn quality_span(mut values: impl Iterator<Item = u8>) -> Option<(u8, u8)> {
    let q = values.next()?;
    Some(values.fold((q, q), |(lo, hi), v| (lo.min(v), hi.max(v))))
}

fn published_quality(requested: Option<u8>, values: impl Iterator<Item = u8>) -> Option<u8> {
    requested?;
    let (lo, hi) = quality_span(values)?;
    (lo == hi).then_some(lo)
}

fn show_mixed_quality(values: impl Iterator<Item = u8>) {
    if let Some((lo, hi)) = quality_span(values).filter(|(lo, hi)| lo != hi) {
        eprintln!("  {}", msg().max_detail_quality.replacen("{}", &format!("{lo}–{hi}"), 1));
    }
}

fn verified_applied_cap(applied_cap: Option<u32>, max_actual_side: u32) -> Option<u32> {
    applied_cap.filter(|&cap| max_actual_side <= cap)
}

fn format_max_summary_lines(
    m: &lang::Messages,
    out_total: u64,
    max_bytes: u64,
    limit_met: bool,
    applied_quality: Option<u8>,
    applied_cap: Option<u32>,
) -> Vec<String> {
    let limit_dec = max_size::format_max_decimal(max_bytes);
    let actual_dec = max_size::format_max_decimal(out_total);
    let mut details: Vec<String> = Vec::new();
    if let Some(q) = applied_quality {
        details.push(m.max_detail_quality.replacen("{}", &q.to_string(), 1));
    }
    if let Some(cap) = applied_cap {
        details.push(m.max_detail_side.replacen("{}", &cap.to_string(), 1));
    }
    if limit_met {
        let base = fill_braces(m.max_summary_ok, &[limit_dec, actual_dec]);
        let line = if details.is_empty() {
            base
        } else {
            format!("{} ({})", base, details.join(", "))
        };
        vec![line]
    } else {
        let base = fill_braces(m.max_summary_exceeded, &[limit_dec, actual_dec]);
        let over_dec = max_size::format_max_decimal(out_total.saturating_sub(max_bytes));
        let over_str = m.max_over_limit.replacen("{}", &over_dec, 1);
        let line = if details.is_empty() {
            format!("{} ({})", base, over_str)
        } else {
            format!("{} ({}; {})", base, over_str, details.join(", "))
        };
        vec![line, m.warn_max_unreachable.to_string()]
    }
}

fn process_files_with_max(
    final_tasks: &[(PathBuf, PathBuf)],
    output_bases: &[PathBuf],
    config: &Config,
    max_bytes: u64,
    max_workers: usize,
    input_errors: usize,
    start: std::time::Instant,
) {
    let m = msg();
    let total = final_tasks.len();
    let pb = make_progress_bar(total, config.cut);

    let staging_anchor = if let Some(ref out) = config.output {
        if config.output_is_dir {
            PathBuf::from(out)
        } else {
            Path::new(out)
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| PathBuf::from("."))
        }
    } else if let Some(first) = output_bases.iter().find(|p| !p.as_os_str().is_empty()) {
        first.clone()
    } else {
        PathBuf::from(".")
    };

    let staging = match max_size::StagingDir::create_near(&staging_anchor) {
        Ok(dir) => dir,
        Err(err) => {
            if let Some(pb) = pb {
                pb.finish_and_clear();
            }
            eprintln!("  {} {:#}", m.mayday_captain, err);
            HAD_ERRORS.store(true, Ordering::Relaxed);
            return;
        }
    };

    let outcome = run_max_engine(
        final_tasks,
        staging.path(),
        config,
        max_bytes,
        max_workers,
        &pb,
    );
    if config.profile { eprintln!("  max_passes={}", outcome.passes); }

    if let Some(pb) = pb {
        pb.finish_and_clear();
    }
    staging.cleanup();

    let has_preview = config
        .preview_dir
        .as_deref()
        .is_some_and(|s| !s.is_empty());
    let preview_avoid: Option<HashSet<String>> = if has_preview {
        let mut set = HashSet::with_capacity(outcome.entries.len() * 2);
        for (input, planned) in final_tasks {
            set.insert(normalized_path_key(input));
            set.insert(normalized_path_key(planned));
        }
        for item in &outcome.entries {
            if let TaskOutcome::Ok(entry) = item {
                set.insert(normalized_path_key(&entry.final_path));
            }
        }
        Some(set)
    } else {
        None
    };
    let mut errors = outcome.error_count.saturating_add(input_errors);

    // Final per-file log (once) and optional --preview (once).
    for (idx, item) in outcome.entries.iter().enumerate() {
        let current = idx + 1;
        let (input, _) = &final_tasks[idx];
        match item {
            TaskOutcome::Ok(entry) => {
                let in_size = entry.in_bytes.max(1);
                let out_size = entry.out_bytes;
                let pct = (out_size as f64 / in_size as f64) * 100.0;
                let change_pct = ((in_size as f64 - out_size as f64) / in_size as f64 * 100.0).abs();
                let diff_str = if out_size < in_size {
                    m.diff_down
                        .replacen("{}", &human_size(in_size.saturating_sub(out_size)), 1)
                        .replacen("{:.0}", &format!("{:.0}", change_pct), 1)
                } else {
                    m.diff_up
                        .replacen("{}", &human_size(out_size.saturating_sub(in_size)), 1)
                        .replacen("{:.0}", &format!("{:.0}", change_pct), 1)
                };
                let formatted = fill_braces(
                    m.file_line,
                    &[
                        current.to_string(),
                        total.to_string(),
                        short_name(&input.file_name().unwrap_or_default().to_string_lossy(), 28),
                        short_name(
                            &entry.final_path.file_name().unwrap_or_default().to_string_lossy(),
                            28,
                        ),
                        human_size(entry.in_bytes),
                        human_size(out_size),
                        diff_str,
                        file_remark(input, pct, config),
                    ],
                );
                eprintln!("{}", formatted);

                if let Some(note) = entry.upscale_note {
                    let text = m
                        .note_upscale
                        .replacen("{}", &note.w0.to_string(), 1)
                        .replacen("{}", &note.h0.to_string(), 1)
                        .replacen("{}", &note.tw.to_string(), 1)
                        .replacen("{}", &note.th.to_string(), 1);
                    eprintln!(
                        "  {}  {}",
                        input.file_name().unwrap_or_default().to_string_lossy(),
                        text
                    );
                }

                if has_preview {
                    if let Err(err) = run_safely(|| write_final_preview(entry, config, preview_avoid.as_ref())) {
                        eprintln!(
                            "  MAYDAY! {} — {}",
                            input.file_name().unwrap_or_default().to_string_lossy(),
                            err
                        );
                        errors += 1;
                    }
                }
            }
            TaskOutcome::Err(err) => {
                let formatted = m
                    .file_error
                    .replacen("{}", &current.to_string(), 1)
                    .replacen("{}", &total.to_string(), 1)
                    .replacen(
                        "{}",
                        &short_name(&input.file_name().unwrap_or_default().to_string_lossy(), 28),
                        1,
                    );
                eprintln!("{}", formatted);
                eprintln!(
                    "  MAYDAY! {} — {}",
                    input.file_name().unwrap_or_default().to_string_lossy(),
                    err
                );
            }
        }
        if config.shanty {
            eprintln!("  {}", next_shanty());
        }
    }

    for (input, _) in final_tasks {
        let fl = input
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        if let Some(idx) = easter_index(&fl) {
            eprintln!("  {}", m.easter[idx]);
        }
    }

    let in_total = outcome.in_total;
    let out_total = outcome.out_total;

    let total_errors = errors.saturating_add(outcome.reencode_errors);
    voyage_summary(Voyage::Files(total), start.elapsed(), total_errors, Some((in_total, out_total)));

    if outcome.ok_count > 0 {
        show_mixed_quality(outcome.entries.iter().filter_map(|item| match item {
            TaskOutcome::Ok(e) if e.can_adjust_quality => Some(e.current_quality),
            _ => None,
        }));
        let max_actual_side = outcome
            .entries
            .iter()
            .filter_map(|item| match item {
                TaskOutcome::Ok(e) if !e.is_vector_pdf => Some(e.long_side()),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        let summary_cap = verified_applied_cap(outcome.applied_cap, max_actual_side);
        for line in format_max_summary_lines(
            m,
            out_total,
            outcome.max_bytes,
            outcome.limit_met,
            outcome.applied_quality,
            summary_cap,
        ) {
            eprintln!("{}", line);
        }
    }

    let mut printed_bases = HashSet::new();
    for base in output_bases {
        if !base.as_os_str().is_empty() && printed_bases.insert(normalized_path_key(base)) {
            eprintln!(
                "  {}",
                m.output_label.replacen("{}", &output_location(base), 1)
            );
        }
    }
    if printed_bases.is_empty() {
        eprintln!("  {}", m.output_label.replacen("{}", &output_location(Path::new(".")), 1));
    }
    let failed = errors > 0 || outcome.reencode_errors > 0 || !outcome.limit_met;
    finish_voyage(config.cut, !failed, out_total < in_total);
    if failed {
        HAD_ERRORS.store(true, Ordering::Relaxed);
    }
}

// ── build_suffix ──────────────────────────────────────────────

fn is_lossless_mode(config: &Config) -> bool {
    config.lossless
        && matches!(config.format, ImageFormat::WebP | ImageFormat::Jxl | ImageFormat::Pdf)
}

fn build_suffix_with(config: &Config, target_size: Option<&Size>, quality: u8) -> String {
    if config.keep_names {
        return String::new();
    }
    let mut parts = Vec::new();
    if let Some(size) = target_size {
        match size {
            Size::Width(w) => parts.push(format!("w{}", w)),
            Size::LongEdge(n) | Size::MaxLongEdge(n) => parts.push(format!("l{}", n)),
            Size::Height(h) => parts.push(format!("h{}", h)),
            Size::Dimensions(w, h) => parts.push(format!("{}x{}", w, h)),
            Size::Percent(p) => parts.push(format!("p{:.0}", p * 100.0)),
        }
    }
    if config.cut { parts.push("cut".to_string()); }
    if let Some(margin) = config.trim { parts.push(margin.suffix_token()); }
    if !config.format.is_lossless() && !is_lossless_mode(config) {
        parts.push(format!("q{}", quality));
    }
    if config.grayscale { parts.push("bw".to_string()); }
    if config.crop { parts.push("crop".to_string()); }
    if config.scan { parts.push("scan".to_string()); }
    if parts.is_empty() { String::new() } else { format!("_{}", parts.join("_")) }
}

fn build_suffix(config: &Config) -> String {
    build_suffix_with(config, config.target_size.as_ref(), config.quality)
}

// ── compute_output_path ───────────────────────────────────────

fn compute_output_path(
    input: &Path,
    config: &Config,
    output_dir: &Path,
    rel_path: Option<&Path>,
) -> PathBuf {
    let stem = input.file_stem().unwrap_or_default().to_string_lossy();
    let ext = config.format.extension();
    let suffix = if config.keep_names { String::new() } else { build_suffix(config) };
    let out_filename = format!("{}{}.{}", stem, suffix, ext);

    if let Some(out) = config.explicit_output_file() {
        return out.to_path_buf();
    }

    if let Some(rel) = rel_path {
        let rel = rel.to_path_buf();
        let components: Vec<_> = rel.components().collect();
        let mut result_components = Vec::new();
        for (i, comp) in components.iter().enumerate() {
            if i == components.len() - 1 { break; }
            if let std::path::Component::Normal(name) = comp {
                let name_str = name.to_string_lossy();
                if !name_str.is_empty() {
                    result_components.push(format!("{}{}", name_str, out_sub_suffix(config)));
                }
            }
        }
        let modified_base: PathBuf = result_components.iter().collect();
        output_dir.join(modified_base).join(out_filename)
    } else {
        output_dir.join(out_filename)
    }
}

// ── process_image ─────────────────────────────────────────────

// ── Pipeline ───────────────────────────────────────────────────

fn is_jpeg_bytes(raw: &[u8]) -> bool {
    raw.len() >= 3 && raw[0] == 0xFF && raw[1] == 0xD8 && raw[2] == 0xFF
}

#[derive(Clone, Copy)]
struct Preflight {
    svg_percent: Option<f64>,
    target: (u32, u32),
    exact: bool,
    dct_n: Option<u32>,
}

impl Preflight {
    fn decode_dims(&mut self, native: (u32, u32), svg: Option<((u32, u32), bool)>) -> (u32, u32) {
        if let Some((render, exact)) = svg {
            if self.exact && exact { self.target = render; }
            render
        } else {
            self.dct_n.map_or(native, |n| jpeg_dct::scaled_dims(native, n))
        }
    }
}

fn preflight_with_orient(
    is_jpeg: bool,
    config: &Config,
    is_svg: bool,
    native: (u32, u32),
    orient: Option<u32>,
) -> Preflight {
    let logical = if is_svg {
        native
    } else if matches!(orient, Some(5..=8)) {
        (native.1, native.0)
    } else {
        native
    };
    let ((tw, th), exact) = svg_target_dims(logical, config.target_size.as_ref());
    let exact = exact && config.trim.is_none() && !config.crop;
    // The page may occupy only a fraction of a JPEG. Its final scale is
    // unknown until we find the corners on the oriented image.
    let skip_dct = config.crop
        || (matches!(config.target_size, Some(Size::MaxLongEdge(_))) && config.scan)
        || (config.cut && config.trim.is_some())
        || (matches!(config.target_size, Some(Size::Percent(_)))
            && (config.trim.is_some() || config.scan));
    let dct_n = if !is_svg && !skip_dct && is_jpeg && (tw < logical.0 || th < logical.1) {
        let s = (tw as f64 / logical.0 as f64).max(th as f64 / logical.1 as f64);
        let n = (s * 8.0).ceil() as u32;
        if n > 0 && n < 8 { Some(n) } else { None }
    } else {
        None
    };
    let svg_percent = match config.target_size {
        Some(Size::Percent(p)) if is_svg && (config.crop || config.trim.is_some())
            && native.0.max(native.1) > trim::MAX_CANVAS_DIM => {
            Some(p * f64::from(native.0.max(native.1)) / f64::from(trim::MAX_CANVAS_DIM))
        }
        _ => None,
    };
    Preflight { target: (tw, th), exact, dct_n, svg_percent }
}

fn preflight(raw: &[u8], config: &Config, is_svg: bool, native: (u32, u32)) -> Preflight {
    // HEIF (libheif) and AVIF (decode_avif) apply container/EXIF orientation during decode and
    // already report oriented probe dimensions, so preflight must not swap axes a second time.
    let orient = if is_svg || is_heif(raw) || is_avif(raw) {
        None
    } else {
        exif_orientation(raw)
    };
    preflight_with_orient(can_scale_jpeg(raw), config, is_svg, native, orient)
}

fn downscale_depth(img: image::DynamicImage, config: &Config) -> image::DynamicImage {
    if config.format.preserves_16bit() {
        // Integer exports use the normalized 0..1 range. PNG cannot store floats.
        return match img.color() {
            image::ColorType::Rgb32F => image::DynamicImage::ImageRgb16(img.into_rgb16()),
            image::ColorType::Rgba32F => image::DynamicImage::ImageRgba16(img.into_rgba16()),
            _ => img,
        };
    }
    match img.color() {
        image::ColorType::L16 => image::DynamicImage::ImageLuma8(img.to_luma8()),
        image::ColorType::La16 => image::DynamicImage::ImageLumaA8(img.to_luma_alpha8()),
        image::ColorType::Rgb16 | image::ColorType::Rgb32F => image::DynamicImage::ImageRgb8(img.to_rgb8()),
        image::ColorType::Rgba16 | image::ColorType::Rgba32F => image::DynamicImage::ImageRgba8(img.to_rgba8()),
        _ => img,
    }
}

struct Decoded {
    img: image::DynamicImage,
    icc: Option<Vec<u8>>,
    exif: Option<Vec<u8>>,
    permit: Option<MemPermit<'static>>,
}

impl Decoded {
    fn release_permit(&mut self) {
        self.permit.take();
    }
}

fn smart_decode(
    raw: &[u8],
    config: &Config,
    path: Option<&Path>,
    svg: Option<&crate::decode::ParsedSvg>,
    svg_render: Option<((u32, u32), bool)>,
    preflight: &Preflight,
    jxl: Option<JxlPrepared<'_>>,
) -> Result<Decoded> {
    if let Some(n) = preflight.dct_n {
        let (img, icc) = crate::jpeg_dct::decode_scaled_jpeg(raw, n, 8)
            .ok_or_else(|| anyhow::anyhow!("{}", msg().err_decode.replacen("{}", "JPEG", 1)))?;
        let exif = if config.keep_exif { crate::decode::extract_exif(raw) } else { None };
        return Ok(Decoded { img, icc, exif, permit: None });
    }
    if let Some(j) = jxl {
        let (img, icc, exif) = j.decode(config.keep_exif)?;
        return Ok(Decoded { img, icc, exif, permit: None });
    }
    let (img, icc, exif) = crate::decode::decode_image_profiled(
        raw,
        path,
        svg_render.map(|((w, h), _)| (w, h)),
        svg.map(|s| &s.tree),
        config.keep_exif,
        config.profile,
    )?;
    Ok(Decoded { img, icc, exif, permit: None })
}

fn encode_need_for(w: u32, h: u32, format: ImageFormat) -> u64 {
    let target_raster = raster_need(w, h);
    let (out_mult, out_oh): (u64, u64) = match format {
        ImageFormat::Avif => (4, 128),
        ImageFormat::Jxl => (16, 512),
        ImageFormat::WebP | ImageFormat::Png | ImageFormat::Pdf => (3, 64),
        ImageFormat::Tiff => (2, 16),
        _ => (1, 16),
    };
    target_raster.saturating_mul(out_mult).saturating_add(out_oh * 1024 * 1024)
}

fn output_encode_need(img: &image::DynamicImage, format: ImageFormat) -> u64 {
    let (w, h) = (img.width(), img.height());
    let base = encode_need_for(w, h, format);
    if format != ImageFormat::Ico {
        return base;
    }
    let (tw, th) = contain_fit_dims(w, h, 256, 256);
    // Source remains borrowed while writing the small layers. The first
    // resize is a separate peak and includes the source already.
    let storage = (img.as_bytes().len() as u64).saturating_add(16 * 1024 * 1024);
    if w.max(h) <= 256 {
        return storage;
    }
    let color = img.color();
    storage.max(trim::resize_peak_bytes(w, h, tw, th, color.bytes_per_pixel().into(), color.has_alpha()))
}

fn probe_resize_pixel_info(raw: &[u8], is_svg: bool, config: &Config) -> (u64, u64, bool) {
    if is_svg {
        return (4, 4, true);
    }
    if is_jpeg_bytes(raw) {
        return if config.cut { (3, 4, true) } else { (3, 3, false) };
    }
    if raw.len() >= 26 && raw.starts_with(b"\x89PNG\r\n\x1a\n") {
        let bit_depth = raw[24];
        let color_type = raw[25];
        let has_alpha = config.cut || matches!(color_type, 3 | 4 | 6);
        let raw_bpp: u64 = match (bit_depth, color_type) {
            (16, 0) => 2,
            (16, 2) => 6,
            (16, 4) => 4,
            (16, 6) => 8,
            (_, 0) => 1,
            (_, 2) => 3,
            (_, 4) => 2,
            (_, 6) => 4,
            _ => 4,
        };
        let eff_bpp = if config.cut {
            4
        } else if config.format.preserves_16bit() {
            raw_bpp
        } else {
            raw_bpp.min(4)
        };
        return (raw_bpp, eff_bpp, has_alpha);
    }
    (4, 4, true)
}

fn planned_sharpen_peak(w: u32, h: u32, channels: u64, config: &Config) -> u64 {
    let alpha = matches!(channels, 2 | 4);
    let keep_alpha = alpha && !should_flatten(config);
    let channels = if config.grayscale {
        1 + u64::from(keep_alpha)
    } else if alpha && !keep_alpha {
        3
    } else {
        channels
    };
    let scratch = if keep_alpha { 8 } else { 4 };
    u64::from(w).saturating_mul(u64::from(h)).saturating_mul(2 * channels + scratch)
}

fn cover_crop_box(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> (f64, f64, f64, f64) {
    let w0 = src_w.max(1) as f64;
    let h0 = src_h.max(1) as f64;
    let target_ratio = dst_w.max(1) as f64 / dst_h.max(1) as f64;
    if w0 / h0 > target_ratio {
        let cw = h0 * target_ratio;
        ((w0 - cw) / 2.0, 0.0, cw, h0)
    } else {
        let ch = w0 / target_ratio;
        (0.0, (h0 - ch) / 2.0, w0, ch)
    }
}

fn contain_fit_dims(src_w: u32, src_h: u32, box_w: u32, box_h: u32) -> (u32, u32) {
    let sw = src_w.max(1) as f64;
    let sh = src_h.max(1) as f64;
    let bw = box_w.max(1);
    let bh = box_h.max(1);
    let scale = (bw as f64 / sw).min(bh as f64 / sh);
    (
        ((sw * scale).round() as u32).clamp(1, bw),
        ((sh * scale).round() as u32).clamp(1, bh),
    )
}

// The source, an optional RGB(A)8 conversion and the rectified page
// coexist. deskew checks the exact dimensions once the corners are known.
fn crop_reserve(dims: (u32, u32), bpp: u64, alpha: bool, config: &Config, limit: u64) -> u64 {
    if !config.crop { return 0; }
    let (w, h) = config.trim.map_or(dims, |m| trim::worst_case_dims(dims.0, dims.1, m, config.dpi));
    let channels = if alpha || config.cut { 4 } else { 3 };
    let converted = if bpp == channels { 0 } else { channels };
    u64::from(w).saturating_mul(h.into())
        .saturating_mul(bpp + converted + channels).min(limit)
}

fn sharpen_peak(w: u32, h: u32, bpp: u64, alpha: bool, config: &Config) -> u64 {
    if !config.sharpen { return 0; }
    if config.format.preserves_16bit() && !config.cut
        && matches!((bpp, alpha), (2 | 6, false) | (4 | 8, true)) {
        return planned_sharpen_peak(w, h, bpp / 2, config);
    }
    let keep_alpha = (alpha || config.cut) && !should_flatten(config);
    let bytes = if config.grayscale { 1 + u64::from(keep_alpha) }
        else if keep_alpha { 4 } else { bpp.min(3) };
    let scratch = if keep_alpha { 8 } else { 4 };
    u64::from(w).saturating_mul(h.into()).saturating_mul(bytes + scratch)
}

#[allow(clippy::too_many_arguments)]
// Scan runs on the source raster, before --bw and --size. Even an RGBA
// image may be fully opaque, in which case the larger filter is required.
// Only this optional peak is capped. A file that fits without the filter
// gets the budget to itself and is checked again on the actual cropped page.
fn scan_reserve(
    dims: (u32, u32), alpha: bool, wide: bool, config: &Config, limit: u64,
) -> u64 {
    if !config.scan { return 0; }
    let (w, h) = match config.trim {
        Some(margin) => trim::worst_case_dims(dims.0, dims.1, margin, config.dpi),
        None => dims,
    };
    let bytes = if wide && !config.cut && config.format.preserves_16bit() { 2 } else { 1 };
    let channels = if alpha || config.cut { 4 } else { 3 };
    let resident = u64::from(w).saturating_mul(u64::from(h)).saturating_mul(bytes * channels);
    let scratch = crate::scan::scratch_bytes(w, h, bytes, false);
    resident.saturating_add(scratch).min(limit)
}

fn compute_need_inner(raw: &[u8], orig_w: u32, orig_h: u32, decode_w: u32, decode_h: u32, cut_dims: (u32, u32), is_svg: bool, config: &Config) -> u64 {
    let base_dims = (decode_w, decode_h);
    let (tw, th) = if is_svg && !config.crop && config.trim.is_none() {
        base_dims
    } else {
        svg_target_dims((orig_w, orig_h), config.target_size.as_ref()).0
    };
    let decode_raster = raster_need(base_dims.0, base_dims.1);

    let (in_mult, in_oh): (u64, u64) = if is_svg {
        (1, 16)
    } else if crate::decode::is_jxl(raw) {
        // The decoder writes Exif into a single bounded buffer within this reserve.
        (8, crate::decode::JXL_EXIF_LIMIT.div_ceil(1024 * 1024))
    } else if is_heif(raw) || is_avif(raw) {
        (4, 128)
    } else if matches!(jpeg_frame_body(raw), Some((0xC3 | 0xC9 | 0xCA, _))) {
        (8, 16) // Full component and prediction buffers, see special_jpeg_peak.
    } else if is_raw_bytes(raw) {
        (6, 128)
    } else if (raw.len() >= 30 && raw.starts_with(b"RIFF") && &raw[8..12] == b"WEBP")
        || (raw.len() >= 24 && raw.starts_with(b"\x89PNG\r\n\x1a\n"))
    {
        (3, 64)
    } else {
        (1, 16)
    };

    let mut decode_need = decode_raster.saturating_mul(in_mult).saturating_add(in_oh * 1024 * 1024);
    if (decode_w < orig_w || decode_h < orig_h) && is_jpeg_bytes(raw) {
        if let Some((0xc2, sof)) = jpeg_frame_header(raw) {
            let coefficients = u64::from(sof.width.next_multiple_of(32))
                * u64::from(sof.height.next_multiple_of(32)) * 2 * sof.components as u64;
            decode_need = decode_need.saturating_add(coefficients);
        }
    }
    let (raw_bpp, eff_bpp, may_have_alpha) = probe_resize_pixel_info(raw, is_svg, config);
    let downscale_need = if raw_bpp > eff_bpp {
        (base_dims.0 as u64)
            .saturating_mul(base_dims.1 as u64)
            .saturating_mul(raw_bpp.saturating_add(eff_bpp))
    } else {
        0
    };

    let (stage_need, enc_w, enc_h) = if let Some(margin) = config.trim {
        let (trim_w, trim_h) = trim::worst_case_dims(base_dims.0, base_dims.1, margin, config.dpi);
        let (ew, eh) = match config.target_size.as_ref() {
            Some(Size::Dimensions(dw, dh)) => (*dw, *dh),
            Some(size @ Size::Percent(_)) => {
                let (pw, ph) = planned_dims(size, trim_w, trim_h);
                let (sw, sh) = trim::worst_case_dims(tw, th, margin, config.dpi);
                (pw.max(tw).max(sw), ph.max(th).max(sh))
            }
            Some(size) => {
                let (pw, ph) = planned_dims(size, trim_w, trim_h);
                (pw.max(tw), ph.max(th))
            }
            None => (trim_w, trim_h),
        };
        let base_bytes = (base_dims.0 as u64)
            .saturating_mul(base_dims.1 as u64)
            .saturating_mul(eff_bpp);
        let trim_bytes = (trim_w as u64)
            .saturating_mul(trim_h as u64)
            .saturating_mul(eff_bpp);
        let dst_bytes = (ew as u64)
            .saturating_mul(eh as u64)
            .saturating_mul(eff_bpp);
        let resize_est = if config.target_size.is_some() && !config.crop && !config.scan {
            let (rw, rh) = match config.target_size.as_ref() {
                Some(Size::Dimensions(dw, dh)) => contain_fit_dims(base_dims.0, base_dims.1, *dw, *dh),
                _ => (ew, eh),
            };
            if base_dims != (rw, rh) {
                trim::resize_peak_bytes(base_dims.0, base_dims.1, rw, rh, eff_bpp, may_have_alpha)
            } else {
                0
            }
        } else if config.target_size.is_some() && (trim_w, trim_h) != (ew, eh) {
            trim::resize_peak_bytes(trim_w, trim_h, ew, eh, eff_bpp, may_have_alpha)
        } else {
            0
        };
        let t_need = base_bytes
            .saturating_add(trim_bytes)
            .max(dst_bytes.saturating_mul(2))
            .max(resize_est);
        (t_need, ew, eh)
    } else {
        let (rw, rh) = match config.target_size.as_ref() {
            Some(Size::Dimensions(dw, dh)) => (*dw, *dh),
            _ => (tw, th),
        };
        let r_need = match config.target_size.as_ref() {
            Some(Size::Dimensions(dw, dh)) => {
                let (cl, ct, cw, ch) = cover_crop_box(base_dims.0, base_dims.1, *dw, *dh);
                trim::resize_peak_bytes_cropped(
                    base_dims.0,
                    base_dims.1,
                    cl,
                    ct,
                    cw,
                    ch,
                    *dw,
                    *dh,
                    eff_bpp,
                    may_have_alpha,
                )
            }
            Some(_) if base_dims != (rw, rh) => {
                trim::resize_peak_bytes(base_dims.0, base_dims.1, rw, rh, eff_bpp, may_have_alpha)
            }
            _ => 0,
        };
        let (ew, eh) = if is_svg { (tw, th) } else { (rw, rh) };
        (r_need, ew, eh)
    };
    let encode_need = encode_need_for(enc_w, enc_h, config.format);
    let limit = crate::decode::budget_total().saturating_sub(raw.len() as u64);
    let wide = if (config.crop || config.sharpen) && !config.cut && config.format.preserves_16bit() {
        crate::decode::high_depth_channels(raw)
    } else { None };
    let alpha = wide.map_or(may_have_alpha, |n| matches!(n, 2 | 4));
    let bpp = wide.map_or(eff_bpp, |n| n * 2);
    let sharpen_reserve = sharpen_peak(enc_w, enc_h, bpp, alpha, config).min(limit);
    let crop = crop_reserve(base_dims, bpp, alpha, config, limit);
    let scan = if config.scan {
        // Palette PNGs and tRNS can expand to RGBA. Unknown decoders may
        // produce 16-bit pixels even if their header probe only reports size.
        let png = raw.starts_with(b"\x89PNG\r\n\x1a\n");
        let wide = !is_svg && !is_jpeg_bytes(raw) && (!png || raw.get(24) == Some(&16));
        scan_reserve(base_dims, may_have_alpha || png, wide, config,
            crate::decode::budget_total().saturating_sub(raw.len() as u64))
    } else { 0 };
    decode_need
        .max(downscale_need)
        .max(stage_need)
        .max(encode_need)
        .max(sharpen_reserve)
        .saturating_add(cut_stage_need(cut_dims.0, cut_dims.1, config))
        .max(scan)
        .max(crop)
}

#[derive(Clone, Copy, Default)]
struct Capture {
    orientation: Option<u32>,
    focal_35mm: Option<u32>,
}

fn capture(raw: &[u8]) -> Capture {
    let Ok(data) = exif::Reader::new().read_from_container(&mut std::io::Cursor::new(raw)) else {
        return Capture::default();
    };
    let get = |tag| data.get_field(tag, exif::In::PRIMARY).and_then(|v| v.value.get_uint(0));
    Capture {
        orientation: get(exif::Tag::Orientation),
        focal_35mm: get(exif::Tag::FocalLengthIn35mmFilm).filter(|mm| (10..=200).contains(mm)),
    }
}

fn exif_orientation(raw: &[u8]) -> Option<u32> {
    capture(raw).orientation
}

enum Stage {
    DepthDownscale,
    AutoOrient,
    Crop,
    Grayscale,
    Resize,
    Sharpen,
    Scan,
}

fn build_stages(config: &Config) -> Vec<Stage> {
    let mut stages = Vec::new();
    stages.push(Stage::DepthDownscale);
    stages.push(Stage::AutoOrient);
    if config.crop { stages.push(Stage::Crop); }
    if config.scan { stages.push(Stage::Scan); }
    if config.grayscale { stages.push(Stage::Grayscale); }
    if config.target_size.is_some() { stages.push(Stage::Resize); }
    if config.sharpen { stages.push(Stage::Sharpen); }
    stages
}

fn grayscale_stage(img: image::DynamicImage, config: &Config) -> image::DynamicImage {
    if !config.cut || !img.color().has_alpha() {
        return img.grayscale();
    }
    let rgba = img.to_rgba8();
    let mut out = image::RgbaImage::new(rgba.width(), rgba.height());
    for (dst, src) in out.pixels_mut().zip(rgba.pixels()) {
        let luma = (0.299 * src[0] as f32 + 0.587 * src[1] as f32 + 0.114 * src[2] as f32)
            .round()
            .clamp(0.0, 255.0) as u8;
        *dst = image::Rgba([luma, luma, luma, src[3]]);
    }
    image::DynamicImage::ImageRgba8(out)
}

fn try_grow_permit_with_evict(
    permit: &mut MemPermit<'_>,
    new_need: u64,
    evictor: Option<&dyn MemEvictor>,
) -> bool {
    match evictor {
        Some(ev) => permit.try_grow_to_with_evict(new_need, || ev.evict_one()),
        None => permit.try_grow_to_with_evict(new_need, || false),
    }
}

struct StageBudget<'a> {
    retain: Option<&'a mut Option<RetainedSource>>,
    input: Option<&'a Path>,
    permit: &'a mut MemPermit<'static>,
    held_already: u64,
    // Only the borrowed input path keeps the compressed bytes during Scan.
    input_bytes: u64,
    evictor: Option<&'a dyn MemEvictor>,
}

impl StageBudget<'_> {
    fn ensure_peak(&mut self, peak_bytes: u64) -> Result<()> {
        let max_alloc = crate::decode::max_alloc();
        if peak_bytes > max_alloc {
            return Err(mem_too_large_err(peak_bytes, max_alloc));
        }
        let budget_total = self.permit.budget.total();
        if peak_bytes > budget_total {
            return Err(mem_too_large_err(peak_bytes, budget_total));
        }
        let needed_on_permit = peak_bytes.saturating_sub(self.held_already);
        if needed_on_permit > self.permit.need
            && !try_grow_permit_with_evict(self.permit, needed_on_permit, self.evictor)
        {
            return Err(mem_too_large_err(peak_bytes, budget_total));
        }
        Ok(())
    }
}

fn apply_stages(
    mut img: image::DynamicImage,
    stages: &[Stage],
    camera: Capture,
    orient: bool,
    config: &Config,
    preflight: &Preflight,
    stage_budget: &mut StageBudget<'_>,
) -> Result<(image::DynamicImage, Option<UpscaleNote>)> {
    let mut upscale = None;
    for stage in stages {
        check_running_memory()?;
        img = match stage {
            Stage::DepthDownscale => downscale_depth(img, config),
            Stage::AutoOrient => if orient { apply_orient(img, camera.orientation) } else { img },
            Stage::Grayscale => grayscale_stage(img, config),
            Stage::Resize => {
                if preflight.exact && img.width() == preflight.target.0 && img.height() == preflight.target.1 {
                    img
                } else {
                    let (next, note) = apply_stage_resize(
                        img,
                        config.target_size.as_ref().unwrap(),
                        preflight,
                        Some(stage_budget),
                    )?;
                    if upscale.is_none() {
                        upscale = note;
                    }
                    next
                }
            }
            Stage::Sharpen => {
                let weighted = weighted_sharpen(&img);
                let scratch = sharpen_scratch(&img, weighted);
                let available = live_headroom();
                if scratch > available {
                    return Err(mem_too_large_err(scratch, available));
                }
                stage_budget.ensure_peak((img.as_bytes().len() as u64).saturating_add(scratch))?;
                sharpen_par(img, 3, weighted)
            }
            Stage::Crop => crate::crop::deskew(img, camera.focal_35mm, |resident, additional| {
                let peak = resident.saturating_add(additional).saturating_add(stage_budget.input_bytes);
                if additional <= live_headroom() && stage_budget.ensure_peak(peak).is_ok() {
                    return true;
                }
                note_skipped_stage(stage_budget.input, msg().crop_low_memory);
                false
            }),
            Stage::Scan => {
                crate::scan::scan_with_budget(img, |resident, scratch| {
                    // Reuse this worker's permit. Never wait for another permit
                    // while holding a decoded image or a cache reservation.
                    let peak = resident.saturating_add(scratch).saturating_add(stage_budget.input_bytes);
                    if scratch <= live_headroom() && stage_budget.ensure_peak(peak).is_ok() {
                        return true;
                    }
                    note_skipped_stage(stage_budget.input, msg().scan_low_memory);
                    false
                })
            }
        };
        if matches!(stage, Stage::Crop | Stage::Scan) {
            // Cut and trim have already run. Keep the peak of the remaining
            // operations on the actual page, including a pending Sharpen.
            let dims = (img.width(), img.height());
            let target = config.target_size.as_ref().map_or(dims, |s| planned_dims(s, dims.0, dims.1));
            let color = img.color();
            let bpp = u64::from(color.bytes_per_pixel());
            let mut rest = config.clone();
            rest.trim = None;
            rest.cut = false;
            rest.crop = false;
            rest.scan = matches!(stage, Stage::Crop) && config.scan;
            let remaining = post_decode_stage_need(dims, target, bpp, color.has_alpha(), &rest)
                .max(scan_reserve(dims, color.has_alpha(), bpp > 4, &rest, stage_budget.permit.need))
                .max(raster_storage(&img)).saturating_add(stage_budget.input_bytes);
            stage_budget.permit.shrink_to(remaining.saturating_sub(stage_budget.held_already));
        }
    }
    Ok((img, upscale))
}

fn ensure_dir(out: &Path) -> Result<()> {
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(fs_path(parent))
                .with_context(|| msg().err_mkdir.replacen("{}", &parent.display().to_string(), 1))?;
        }
    }
    Ok(())
}

fn can_scale_jpeg(raw: &[u8]) -> bool {
    is_jpeg_bytes(raw) && jpeg_frame_header(raw).is_some_and(|(_, sof)| matches!(sof.components, 1 | 3))
}

fn jpeg_sof_info(raw: &[u8]) -> Option<(u32, u32, bool)> {
    let (marker, sof) = jpeg_frame_header(raw)?;
    (marker == 0xC0 && matches!(sof.components, 1 | 3))
        .then_some((sof.width, sof.height, sof.components == 1))
}

fn jpeg_frame_header(raw: &[u8]) -> Option<(u8, crate::metadata::JpegSofHeader)> {
    let (marker, body) = jpeg_frame_body(raw)?;
    if !matches!(marker, 0xC0..=0xC2) { return None; }
    Some((marker, metadata::parse_jpeg_sof_body(marker, body, None)?))
}

fn jpeg_frame_body(raw: &[u8]) -> Option<(u8, &[u8])> {
    if raw.len() < 4 || raw[0] != 0xFF || raw[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i < raw.len() {
        if raw[i] != 0xFF {
            return None;
        }
        let mut j = i + 1;
        while j < raw.len() && raw[j] == 0xFF {
            j += 1;
        }
        if j >= raw.len() {
            return None;
        }
        let marker = raw[j];
        match marker {
            0xC0..=0xC3 | 0xC9 | 0xCA => {
                if j + 3 > raw.len() {
                    return None;
                }
                let len = u16::from_be_bytes([raw[j + 1], raw[j + 2]]) as usize;
                if len < 2 || j + 1 + len > raw.len() {
                    return None;
                }
                return Some((marker, &raw[j + 3..j + 1 + len]));
            }
            0x00 | 0xC5 | 0xC6 | 0xC7 | 0xCB | 0xCD | 0xCE
            | 0xCF | 0xD0..=0xD9 | 0xDA => return None,
            0x01 => i = j + 1,
            _ => {
                if j + 3 > raw.len() {
                    return None;
                }
                let len = u16::from_be_bytes([raw[j + 1], raw[j + 2]]) as usize;
                if len < 2 || j + 1 + len > raw.len() {
                    return None;
                }
                i = j + 1 + len;
            }
        }
    }
    None
}

fn strip_jpeg_metadata(raw: &[u8]) -> Option<Vec<u8>> {
    crate::metadata::strip_jpeg_metadata(raw, true)
}

fn passthrough_jpeg_pdf(raw: &[u8], config: &Config) -> Option<crate::pdf::PdfPage> {
    if config.target_size.is_some() || config.grayscale || config.sharpen || config.scan || config.crop || config.cut {
        return None;
    }
    if !config.lossless && config.quality != 100 {
        return None;
    }
    if matches!(exif_orientation(raw), Some(2..=8)) {
        return None;
    }
    let (width, height, gray) = jpeg_sof_info(raw)?;
    let data = if config.keep_exif {
        if !crate::metadata::is_complete_jpeg_stream(raw, true) {
            return None;
        }
        raw.to_vec()
    } else {
        strip_jpeg_metadata(raw)?
    };
    let icc = crate::svg_pdf::jpeg_icc(&data)
        .filter(|p| crate::pdf::raster_profile(p, gray).is_some());
    let mut page = crate::pdf::PdfPage::Raster {
        width,
        height,
        page_w: width as f64,
        page_h: height as f64,
        gray,
        dct: true,
        icc,
        data,
    };
    page.apply_print_page(config);
    Some(page)
}

fn additional_need(full: u64, held: Option<u64>) -> u64 {
    match held {
        Some(already_counted) => full.saturating_sub(already_counted),
        None => full,
    }
}

fn post_decode_stage_need(
    decoded_dims: (u32, u32),
    target_dims: (u32, u32),
    bpp: u64,
    has_alpha: bool,
    config: &Config,
) -> u64 {
    let bpp = bpp.max(1);
    let eff_alpha = has_alpha || config.cut;
    let eff_bpp = if config.cut {
        4
    } else if config.format.preserves_16bit() {
        bpp.min(8)
    } else {
        bpp.min(4)
    };
    let downscale_need = if bpp > eff_bpp {
        (decoded_dims.0 as u64)
            .saturating_mul(decoded_dims.1 as u64)
            .saturating_mul(bpp.saturating_add(eff_bpp))
    } else {
        0
    };
    let src_bytes = (decoded_dims.0 as u64)
        .saturating_mul(decoded_dims.1 as u64)
        .saturating_mul(eff_bpp);
    let (stage_need, enc_w, enc_h) = if let Some(margin) = config.trim {
        let (trim_w, trim_h) = trim::worst_case_dims(decoded_dims.0, decoded_dims.1, margin, config.dpi);
        let (ew, eh) = match config.target_size.as_ref() {
            Some(Size::Dimensions(dw, dh)) => (*dw, *dh),
            Some(size @ Size::Percent(_)) => {
                let (pw, ph) = planned_dims(size, trim_w, trim_h);
                let (sw, sh) = trim::worst_case_dims(target_dims.0, target_dims.1, margin, config.dpi);
                (pw.max(target_dims.0).max(sw), ph.max(target_dims.1).max(sh))
            }
            Some(size) => {
                let (pw, ph) = planned_dims(size, trim_w, trim_h);
                (pw.max(target_dims.0), ph.max(target_dims.1))
            }
            None => (trim_w, trim_h),
        };
        let trim_bytes = (trim_w as u64)
            .saturating_mul(trim_h as u64)
            .saturating_mul(eff_bpp);
        let dst_bytes = (ew as u64)
            .saturating_mul(eh as u64)
            .saturating_mul(eff_bpp);
        let resize_est = if config.target_size.is_some() && !config.crop && !config.scan {
            let (rw, rh) = match config.target_size.as_ref() {
                Some(Size::Dimensions(dw, dh)) => contain_fit_dims(decoded_dims.0, decoded_dims.1, *dw, *dh),
                _ => (ew, eh),
            };
            if decoded_dims != (rw, rh) {
                trim::resize_peak_bytes(decoded_dims.0, decoded_dims.1, rw, rh, eff_bpp, eff_alpha)
            } else {
                0
            }
        } else if config.target_size.is_some() && (trim_w, trim_h) != (ew, eh) {
            trim::resize_peak_bytes(trim_w, trim_h, ew, eh, eff_bpp, eff_alpha)
        } else {
            0
        };
        let t_need = src_bytes
            .saturating_add(trim_bytes)
            .max(dst_bytes.saturating_mul(2))
            .max(resize_est);
        (t_need, ew, eh)
    } else {
        let (rw, rh) = match config.target_size.as_ref() {
            Some(Size::Dimensions(dw, dh)) => (*dw, *dh),
            _ => target_dims,
        };
        let r_need = match config.target_size.as_ref() {
            Some(Size::Dimensions(dw, dh)) => {
                let (cl, ct, cw, ch) = cover_crop_box(decoded_dims.0, decoded_dims.1, *dw, *dh);
                trim::resize_peak_bytes_cropped(
                    decoded_dims.0,
                    decoded_dims.1,
                    cl,
                    ct,
                    cw,
                    ch,
                    *dw,
                    *dh,
                    eff_bpp,
                    eff_alpha,
                )
            }
            Some(_) if decoded_dims != (rw, rh) => {
                trim::resize_peak_bytes(decoded_dims.0, decoded_dims.1, rw, rh, eff_bpp, eff_alpha)
            }
            _ => 0,
        };
        (r_need, rw, rh)
    };
    let dst_bytes = (enc_w as u64)
        .saturating_mul(enc_h as u64)
        .saturating_mul(eff_bpp.max(4));
    let encode_need = encode_need_for(enc_w, enc_h, config.format).max(dst_bytes);
    let cut_dims = cut_stage_dims(decoded_dims, target_dims, config);
    encode_need
        .max(downscale_need)
        .max(stage_need)
        .max(sharpen_peak(enc_w, enc_h, eff_bpp, eff_alpha, config)
            .min(crate::decode::budget_total()))
        .saturating_add(cut_stage_need(cut_dims.0, cut_dims.1, config))
}

fn adjust_permit_for_encode(
    permit: &mut MemPermit<'_>,
    full_encode: u64,
    held_already: u64,
    evictor: Option<&dyn MemEvictor>,
) -> Result<()> {
    let budget_total = permit.budget.total();
    check_running_memory()?;
    let encode_only_need = additional_need(full_encode, Some(held_already));
    if encode_only_need > permit.need {
        if full_encode > budget_total
            || !try_grow_permit_with_evict(permit, encode_only_need, evictor)
        {
            return Err(mem_too_large_err(full_encode, budget_total));
        }
    } else {
        permit.shrink_to(encode_only_need);
    }
    Ok(())
}

fn mem_too_large_err(need: u64, total: u64) -> anyhow::Error {
    if need <= total {
        return anyhow::anyhow!("{}", msg().err_memory_pressure);
    }
    anyhow::anyhow!(
        "{}",
        msg().err_mem_too_large
            .replacen("{}", &(need / (1024 * 1024)).to_string(), 1)
            .replacen("{}", &(total / (1024 * 1024)).to_string(), 1)
    )
}

fn finish_pipeline_stages(
    mut decoded: Decoded,
    preflight: &Preflight,
    camera: Capture,
    orient: bool,
    config: &Config,
    decode_secs: std::time::Duration,
    stage_budget: &mut StageBudget<'_>,
) -> Result<(Decoded, Option<UpscaleNote>)> {
    let adjusted;
    let config = if let Some(percent) = preflight.svg_percent {
        adjusted = Config { target_size: Some(Size::Percent(percent)), ..config.clone() };
        &adjusted
    } else {
        config
    };
    let mut upscale = None;
    let mut already_oriented = false;
    check_running_memory()?;
    #[cfg(feature = "bg")]
    if config.cut && orient {
        decoded.img = apply_orient(decoded.img, camera.orientation);
        already_oriented = true;
    }
    #[cfg(feature = "bg")]
    let resize_before_cut = config.cut
        && config.trim.is_none()
        && config.target_size.is_some()
        && !config.crop
        && !config.scan
        && !config.tile
        && !config.merge
        && !matches!(config.format, ImageFormat::Pdf)
        && preflight.target.0 <= decoded.img.width()
        && preflight.target.1 <= decoded.img.height()
        && (preflight.target.0 < decoded.img.width() || preflight.target.1 < decoded.img.height());
    #[cfg(feature = "bg")]
    if resize_before_cut {
        decoded.img = downscale_depth(decoded.img, config);
        let (img, note) = apply_stage_resize(
            decoded.img,
            config.target_size.as_ref().unwrap(),
            preflight,
            Some(stage_budget),
        )?;
        decoded.img = img;
        if upscale.is_none() {
            upscale = note;
        }
    }
    #[cfg(feature = "bg")]
    if config.cut {
        decoded.img = cut::apply_cut(&decoded.img, config, stage_budget.input)?;
    }
    let mut trim_handled_resize = false;
    let mut trim_downscaled_depth = false;
    if let Some(margin) = config.trim {
        if orient && !already_oriented {
            decoded.img = apply_orient(decoded.img, camera.orientation);
            already_oriented = true;
        }
        if let Some(size) = config.target_size.as_ref().filter(|_| !config.crop && !config.scan) {
            let outcome = trim::trim_and_fit_with_guard(
                decoded.img,
                size,
                trim::TrimFitOptions {
                    margin,
                    dpi: config.dpi,
                    pad_scale: config.trim_pad_scale,
                    downscale_to_8bit: !config.format.preserves_16bit(),
                },
                crate::decode::max_alloc(),
                |peak| stage_budget.ensure_peak(peak),
            )?;
            decoded.img = outcome.img;
            trim_handled_resize = outcome.handled_resize;
            trim_downscaled_depth = outcome.handled_resize && !config.format.preserves_16bit();
            if let Some((w0, h0, tw, th)) = outcome.upscale {
                if upscale.is_none() {
                    upscale = Some(UpscaleNote { w0, h0, tw, th });
                }
            }
        } else {
            decoded.img = trim::trim_image_with_guard(
                decoded.img,
                margin,
                config.dpi,
                crate::decode::max_alloc(),
                |peak| stage_budget.ensure_peak(peak),
            )?;
        }
    }
    if should_flatten(config) && decoded.img.color().has_alpha() {
        let rgb = match config.bg_color.as_deref() {
            Some(text) => bgcolor::parse_color(text)?.unwrap_or(bgcolor::WHITE),
            None => bgcolor::WHITE,
        };
        if config.format.preserves_16bit() {
            decoded.img = downscale_depth(decoded.img, config);
            let pixels = u64::from(decoded.img.width()) * u64::from(decoded.img.height());
            stage_budget.ensure_peak((decoded.img.as_bytes().len() as u64).saturating_add(pixels.saturating_mul(6)))?;
            decoded.img = bgcolor::flatten_high_depth(&decoded.img, rgb);
        } else {
            decoded.img = bgcolor::flatten_to_color(&decoded.img, rgb);
        }
    }
    let stages = build_stages(config);
    #[cfg(feature = "bg")]
    let skip_resize = resize_before_cut || trim_handled_resize;
    #[cfg(not(feature = "bg"))]
    let skip_resize = trim_handled_resize;
    #[cfg(feature = "bg")]
    let skip_depth = resize_before_cut || trim_downscaled_depth;
    #[cfg(not(feature = "bg"))]
    let skip_depth = trim_downscaled_depth;
    let stages: Vec<Stage> = if skip_resize || skip_depth {
        stages
            .into_iter()
            .filter(|stage| {
                !(skip_resize && matches!(stage, Stage::Resize))
                    && !(skip_depth && matches!(stage, Stage::DepthDownscale))
            })
            .collect()
    } else {
        stages
    };
    let orient = orient && !already_oriented;
    let t_effects = std::time::Instant::now();
    let (img, note) = apply_stages(
        decoded.img,
        &stages,
        camera,
        orient,
        config,
        preflight,
        stage_budget,
    )?;
    decoded.img = img;
    if upscale.is_none() {
        upscale = note;
    }
    if config.profile {
        eprintln!(
            "  ⏱ decode {:.2} s | effects {:.2} s",
            decode_secs.as_secs_f64(),
            t_effects.elapsed().as_secs_f64()
        );
    }
    Ok((decoded, upscale))
}

fn svg_raster_peak(svg: Option<&decode::ParsedSvg>, dims: (u32, u32)) -> u64 {
    let Some(svg) = svg else { return 0 };
    let embedded = decode::max_raster_image_peak(&svg.tree).unwrap_or(u64::MAX);
    svg.retained.saturating_add(embedded).saturating_add(raster_need(dims.0, dims.1))
}

fn run_pipeline(
    raw: &[u8],
    config: &Config,
    path: Option<&Path>,
    svg: Option<&crate::decode::ParsedSvg>,
    svg_render: Option<((u32, u32), bool)>,
    held: Option<&MemPermit<'_>>,
) -> Result<(Decoded, Option<UpscaleNote>)> {
    let jxl = JxlPrepared::prepare(raw);
    let (native, dims_known) = if let Some(s) = svg {
        ((s.width, s.height), true)
    } else if let Some(j) = &jxl {
        (j.dims(), true)
    } else {
        match probe_dims(raw) {
            Some(dims) => (dims, true),
            None => ((32768, 32768), false),
        }
    };
    let is_svg = svg.is_some();
    let mut pf = preflight(raw, config, is_svg, native);
    let decode_dims = pf.decode_dims(native, svg_render);
    let cut_dims = cut_stage_dims(decode_dims, pf.target, config);
    let full_need = compute_need_inner(
        raw,
        native.0,
        native.1,
        decode_dims.0,
        decode_dims.1,
        cut_dims,
        is_svg,
        config,
    )
    .max(svg_raster_peak(svg, decode_dims))
    .saturating_add(raw.len() as u64);
    let budget = mem_budget();
    let mut permit = if dims_known {
        if full_need > budget.total() {
            return Err(mem_too_large_err(full_need, budget.total()));
        }
        let need = additional_need(full_need, held.map(|p| p.need));
        if !acquire_budget_with_evict(budget, need, None) {
            return Err(mem_too_large_err(full_need, budget.total()));
        }
        MemPermit { budget, need }
    } else {
        MemPermit { budget, need: 0 }
    };

    let t_decode = std::time::Instant::now();
    let decoded = smart_decode(raw, config, path, svg, svg_render, &pf, jxl)?;
    let decode_secs = t_decode.elapsed();
    let orient = !is_svg && !is_heif(raw) && !is_avif(raw);
    let camera = if orient { capture(raw) } else { Capture::default() };
    let raw_orient = camera.orientation;

    let actual = (decoded.img.width(), decoded.img.height());
    let actual_bpp = u64::from(decoded.img.color().bytes_per_pixel()).max(1);
    let actual_alpha = decoded.img.color().has_alpha();
    let logical_actual = if orient && matches!(raw_orient, Some(5..=8)) {
        (actual.1, actual.0)
    } else {
        actual
    };
    if !dims_known {
        pf = preflight_with_orient(can_scale_jpeg(raw), config, is_svg, actual, raw_orient);
        let stage_need = post_decode_stage_need(logical_actual, pf.target, actual_bpp, actual_alpha, config)
            .max(crop_reserve(logical_actual, actual_bpp, actual_alpha, config, budget.total().saturating_sub(raw.len() as u64)));
        let scan = scan_reserve(logical_actual, actual_alpha, actual_bpp > 4, config,
            budget.total().saturating_sub(raw.len() as u64));
        let post_full = stage_need.max(scan).saturating_add(raw.len() as u64);
        if post_full > budget.total() {
            return Err(mem_too_large_err(post_full, budget.total()));
        }
        let need = additional_need(post_full, held.map(|p| p.need));
        if !acquire_budget_with_evict(budget, need, None) {
            return Err(mem_too_large_err(post_full, budget.total()));
        }
        permit.need = need;
    } else {
        if !is_svg && pf.dct_n.is_none() && actual != native {
            pf = preflight_with_orient(can_scale_jpeg(raw), config, false, actual, raw_orient);
        }
        let stage_need = post_decode_stage_need(logical_actual, pf.target, actual_bpp, actual_alpha, config)
            .max(crop_reserve(logical_actual, actual_bpp, actual_alpha, config, budget.total().saturating_sub(raw.len() as u64)));
        let post_full = stage_need.saturating_add(raw.len() as u64);
        let need = additional_need(post_full, held.map(|p| p.need));
        if need > permit.need
            && (post_full > budget.total() || !try_grow_permit_with_evict(&mut permit, need, None))
        {
            return Err(mem_too_large_err(post_full, budget.total()));
        }
    }

    let mut stage_budget = StageBudget {
        retain: None,
        input: path,
        permit: &mut permit,
        held_already: held.map_or(0, |p| p.need),
        input_bytes: raw.len() as u64,
        evictor: None,
    };
    let (mut decoded, upscale) = finish_pipeline_stages(
        decoded,
        &pf,
        camera,
        orient,
        config,
        decode_secs,
        &mut stage_budget,
    )?;
    let encode_need = output_encode_need(&decoded.img, config.format);
    let full_encode = encode_need.saturating_add(raw.len() as u64);
    adjust_permit_for_encode(&mut permit, full_encode, held.map_or(0, |p| p.need), None)?;
    decoded.permit = Some(permit);
    Ok((decoded, upscale))
}

fn run_pipeline_owned_with_evict(
    raw: Vec<u8>,
    config: &Config,
    path: &Path,
    svg: Option<crate::decode::ParsedSvg>,
    svg_render: Option<((u32, u32), bool)>,
    file_permit: MemPermit<'static>,
    evictor: Option<&dyn MemEvictor>,
) -> Result<(Decoded, Option<UpscaleNote>)> {
    run_pipeline_retaining_source(raw, config, path, svg, svg_render, file_permit, evictor, None)
}

type RetainedSource = (image::DynamicImage, MemPermit<'static>);

#[allow(clippy::too_many_arguments)]
fn run_pipeline_retaining_source(
    raw: Vec<u8>,
    config: &Config,
    path: &Path,
    mut svg: Option<crate::decode::ParsedSvg>,
    mut svg_render: Option<((u32, u32), bool)>,
    file_permit: MemPermit<'static>,
    evictor: Option<&dyn MemEvictor>,
    mut retain: Option<&mut Option<RetainedSource>>,
) -> Result<(Decoded, Option<UpscaleNote>)> {
    let jxl_dims = JxlPrepared::prepare(&raw).map(|j| j.dims());
    let (mut native, mut dims_known) = if let Some(s) = &svg {
        ((s.width, s.height), true)
    } else if let Some(dims) = jxl_dims {
        (dims, true)
    } else {
        match probe_dims(&raw) {
            Some(dims) => (dims, true),
            None => ((32768, 32768), false),
        }
    };
    let is_svg = svg.is_some();
    let mut pf = preflight(&raw, config, is_svg, native);
    let decode_dims = pf.decode_dims(native, svg_render);
    let cut_dims = cut_stage_dims(decode_dims, pf.target, config);
    let full_need = compute_need_inner(
        &raw,
        native.0,
        native.1,
        decode_dims.0,
        decode_dims.1,
        cut_dims,
        is_svg,
        config,
    )
    .max(svg_raster_peak(svg.as_ref(), decode_dims))
    .saturating_add(raw.len() as u64);

    let budget = mem_budget();
    let mut raw_opt = Some(raw);
    let mut permit = if dims_known {
        match upgrade_permit_with_evict(
            budget,
            file_permit,
            full_need,
            || {
                svg = None;
                raw_opt = None;
            },
            evictor,
        ) {
            PermitUpgrade::Kept(p) => p,
            PermitUpgrade::Reacquired(mut p) => {
                let reread = read_file_into_permit(path, &mut p, evictor)?;
                let prepared = prepare_input(path, reread, p, None, evictor)?;
                p = prepared.permit;
                let reread = prepared.raw;
                svg = prepared.svg;
                svg_render = svg
                    .as_ref()
                    .map(|s| parsed_svg_dims(s, config));
                let r_jxl_dims = JxlPrepared::prepare(&reread).map(|j| j.dims());
                let (r_native, r_dims_known) = if let Some(s) = &svg {
                    ((s.width, s.height), true)
                } else if let Some(dims) = r_jxl_dims {
                    (dims, true)
                } else {
                    match probe_dims(&reread) {
                        Some(dims) => (dims, true),
                        None => (native, false),
                    }
                };
                pf = preflight(&reread, config, svg.is_some(), r_native);
                native = r_native;
                if !r_dims_known {
                    dims_known = false;
                } else {
                    let r_decode_dims = pf.decode_dims(r_native, svg_render);
                    let r_cut_dims = cut_stage_dims(r_decode_dims, pf.target, config);
                    let r_full_need = compute_need_inner(
                        &reread,
                        r_native.0,
                        r_native.1,
                        r_decode_dims.0,
                        r_decode_dims.1,
                        r_cut_dims,
                        svg.is_some(),
                        config,
                    )
                    .max(svg_raster_peak(svg.as_ref(), r_decode_dims))
                    .saturating_add(reread.len() as u64);
                    if r_full_need > p.need {
                        if r_full_need > budget.total()
                            || !try_grow_permit_with_evict(&mut p, r_full_need, evictor)
                        {
                            return Err(mem_too_large_err(r_full_need, budget.total()));
                        }
                    } else {
                        p.shrink_to(r_full_need);
                    }
                }
                raw_opt = Some(reread);
                p
            }
            PermitUpgrade::TooLarge => {
                return Err(mem_too_large_err(full_need, budget.total()));
            }
        }
    } else {
        file_permit
    };

    let t_decode = std::time::Instant::now();
    let (decoded, orient, camera, was_jpeg, is_svg_now) = {
        let raw_ref = raw_opt.as_deref().unwrap();
        let jxl = JxlPrepared::prepare(raw_ref);
        let decoded = smart_decode(raw_ref, config, Some(path), svg.as_ref(), svg_render, &pf, jxl)?;
        let is_svg_now = svg.is_some();
        let orient = !is_svg_now && !is_heif(raw_ref) && !is_avif(raw_ref);
        let camera = if orient { capture(raw_ref) } else { Capture::default() };
        let was_jpeg = can_scale_jpeg(raw_ref);
        (decoded, orient, camera, was_jpeg, is_svg_now)
    };
    let decode_secs = t_decode.elapsed();

    let raw_orient = camera.orientation;
    // Free input bytes and parsed SVG immediately after decoding.
    drop(svg);
    drop(raw_opt);

    let actual = (decoded.img.width(), decoded.img.height());
    let actual_bpp = u64::from(decoded.img.color().bytes_per_pixel()).max(1);
    let actual_alpha = decoded.img.color().has_alpha();
    let logical_actual = if orient && matches!(raw_orient, Some(5..=8)) {
        (actual.1, actual.0)
    } else {
        actual
    };
    if !dims_known {
        // Release the file-size permit before acquiring post-decode stage memory so
        // waiting cannot form a hold-and-wait deadlock with other workers.
        drop(permit);
        pf = preflight_with_orient(was_jpeg, config, is_svg_now, actual, raw_orient);
        let stage_need = post_decode_stage_need(logical_actual, pf.target, actual_bpp, actual_alpha, config)
            .max(crop_reserve(logical_actual, actual_bpp, actual_alpha, config, budget.total()));
        let stage_need = stage_need.max(scan_reserve(
            logical_actual, actual_alpha, actual_bpp > 4, config, budget.total(),
        ));
        if !acquire_budget_with_evict(budget, stage_need, evictor) {
            return Err(mem_too_large_err(stage_need, budget.total()));
        }
        permit = MemPermit {
            budget,
            need: stage_need,
        };
    } else {
        if !is_svg_now && pf.dct_n.is_none() && actual != native {
            pf = preflight_with_orient(was_jpeg, config, false, actual, raw_orient);
        }
        let stage_need = post_decode_stage_need(logical_actual, pf.target, actual_bpp, actual_alpha, config)
            .max(crop_reserve(logical_actual, actual_bpp, actual_alpha, config, budget.total()));
        if stage_need > permit.need
            && (stage_need > budget.total()
                || !try_grow_permit_with_evict(&mut permit, stage_need, evictor))
        {
            return Err(mem_too_large_err(stage_need, budget.total()));
        }
    }

    let mut stage_budget = StageBudget {
        retain: retain.as_deref_mut(),
        input: Some(path),
        permit: &mut permit,
        held_already: 0,
        input_bytes: 0,
        evictor,
    };
    let (mut decoded, upscale) = finish_pipeline_stages(
        decoded,
        &pf,
        camera,
        orient,
        config,
        decode_secs,
        &mut stage_budget,
    )?;
    let encode_need = output_encode_need(&decoded.img, config.format);
    if let Err(e) = adjust_permit_for_encode(&mut permit, encode_need, 0, evictor) {
        if retain.and_then(Option::take).is_none() { return Err(e); }
        adjust_permit_for_encode(&mut permit, encode_need, 0, evictor)?;
    }
    decoded.permit = Some(permit);
    Ok((decoded, upscale))
}

const MAX_INPUT_SIZE: u64 = 2 * 1024 * 1024 * 1024;

fn read_open_file_into_permit(
    mut file: fs::File,
    path: &Path,
    hint_len: u64,
    permit: &mut MemPermit<'_>,
    evictor: Option<&dyn MemEvictor>,
) -> Result<Vec<u8>> {
    const GROW_CHUNK: u64 = 64 * 1024;
    let budget_total = permit.budget.total();
    let max_allowed = MAX_INPUT_SIZE.min(budget_total);
    let mut buf = Vec::new();
    let reserve_hint =
        usize::try_from(hint_len.min(permit.need).min(64 * 1024 * 1024)).unwrap_or(0);
    let _ = buf.try_reserve(reserve_hint);

    loop {
        let read_limit = permit.need.min(MAX_INPUT_SIZE);
        let remaining = read_limit.saturating_sub(buf.len() as u64);
        if remaining > 0 {
            (&mut file)
                .take(remaining)
                .read_to_end(&mut buf)
                .with_context(|| msg().err_read.replacen("{}", &path.display().to_string(), 1))?;
            if (buf.len() as u64) < read_limit {
                break;
            }
        }
        let mut probe = [0u8; 1];
        let extra = file
            .read(&mut probe)
            .with_context(|| msg().err_read.replacen("{}", &path.display().to_string(), 1))?;
        if extra == 0 {
            break;
        }
        let needed = (buf.len() as u64).saturating_add(1);
        if needed > MAX_INPUT_SIZE {
            anyhow::bail!(
                "{}",
                msg().err_too_large.replacen("{}", &path.display().to_string(), 1)
            );
        }
        if needed > max_allowed {
            return Err(mem_too_large_err(needed, budget_total));
        }
        let chunk_target = needed
            .saturating_add(GROW_CHUNK - 1)
            .min(max_allowed)
            .max(needed);
        if chunk_target > permit.need {
            let grew = try_grow_permit_with_evict(permit, chunk_target, evictor)
                || (chunk_target > needed
                    && try_grow_permit_with_evict(permit, needed, evictor));
            if !grew {
                return Err(mem_too_large_err(needed, budget_total));
            }
        }
        buf.push(probe[0]);
    }
    Ok(buf)
}

fn read_file_into_permit(
    path: &Path,
    permit: &mut MemPermit<'_>,
    evictor: Option<&dyn MemEvictor>,
) -> Result<Vec<u8>> {
    let file = fs::File::open(fs_path(path))
        .with_context(|| msg().err_read.replacen("{}", &path.display().to_string(), 1))?;
    let len = file
        .metadata()
        .with_context(|| msg().err_read.replacen("{}", &path.display().to_string(), 1))?
        .len();
    if len > MAX_INPUT_SIZE {
        anyhow::bail!("{}", msg().err_too_large.replacen("{}", &path.display().to_string(), 1));
    }
    let budget_total = permit.budget.total();
    if len > permit.need
        && (len > budget_total || !try_grow_permit_with_evict(permit, len, evictor))
    {
        return Err(mem_too_large_err(len, budget_total));
    }
    read_open_file_into_permit(file, path, len, permit, evictor)
}

fn read_input(path: &Path) -> Result<(Vec<u8>, MemPermit<'static>)> {
    read_input_with_evict(path, None)
}

fn read_input_with_evict(
    path: &Path,
    evictor: Option<&dyn MemEvictor>,
) -> Result<(Vec<u8>, MemPermit<'static>)> {
    let file = fs::File::open(fs_path(path))
        .with_context(|| msg().err_read.replacen("{}", &path.display().to_string(), 1))?;
    let len = file
        .metadata()
        .with_context(|| msg().err_read.replacen("{}", &path.display().to_string(), 1))?
        .len();
    if len > MAX_INPUT_SIZE {
        anyhow::bail!("{}", msg().err_too_large.replacen("{}", &path.display().to_string(), 1));
    }
    let budget = mem_budget();
    if !acquire_budget_with_evict(budget, len, evictor) {
        if len <= budget.total() { anyhow::bail!("{}", msg().err_memory_pressure); }
        anyhow::bail!(
            "{}",
            msg().err_mem_file_too_large
                .replacen("{}", &(len / (1024 * 1024)).to_string(), 1)
                .replacen("{}", &(crate::decode::budget_total() / (1024 * 1024)).to_string(), 1)
        );
    }
    let mut permit = MemPermit { budget, need: len };
    let raw = read_open_file_into_permit(file, path, len, &mut permit, evictor)?;
    permit.shrink_to(raw.len() as u64);
    Ok((raw, permit))
}

struct PreparedInput {
    raw: Vec<u8>,
    permit: MemPermit<'static>,
    svg: Option<decode::ParsedSvg>,
    page: Option<crate::pdf::PdfPage>,
}

// Resource dimensions become known during usvg resolution, before the
// regular image preflight. Retry only a refused reservation. The failed
// attempt drops its tree and permit, then we drop the bytes before waiting.
fn prepare_input(
    path: &Path, mut raw: Vec<u8>, mut permit: MemPermit<'static>,
    vector: Option<&Config>, evictor: Option<&dyn MemEvictor>,
) -> Result<PreparedInput> {
    let budget = mem_budget();
    loop {
        if !looks_like_svg(&raw) {
            return Ok(PreparedInput { raw, permit, svg: None, page: None });
        }
        let previous = permit.need;
        let parsed = decode::parse_svg_charged(&raw, Some(path), permit, raw.len() as u64)
            .and_then(|(svg, permit)| {
                svg.validate_images()?;
                let live = svg.retained.saturating_add(raw.len() as u64);
                let space = decode::SvgSpace::new(permit, live);
                let page = vector.and_then(|c| {
                    let render = parsed_svg_dims(&svg, c);
                    vector_pdf_page(Some(&svg), Some(render), c, &space)
                });
                let (permit, _) = space.finish()?;
                Ok((svg, permit, page))
            });
        match parsed {
            Ok((svg, permit, page)) => return Ok(PreparedInput { raw, permit, svg: Some(svg), page }),
            Err(err) => {
                let Some(&decode::SvgPressure(peak)) = err.downcast_ref() else { return Err(err) };
                if peak > budget.total() { return Err(mem_too_large_err(peak, budget.total())); }
                // A later resource can require a larger workspace. Ensure bounded
                // progress even if the document changes between reads.
                if peak <= previous { return Err(err); }
                let need = peak.max(previous.saturating_mul(2).min(budget.total()));
                drop(raw);
                if !acquire_budget_with_evict(budget, need, evictor) { return Err(err); }
                permit = MemPermit { budget, need };
                raw = read_file_into_permit(path, &mut permit, evictor)?;
            }
        }
    }
}

fn process_image(
    input: &Path,
    config: &Config,
    final_path: &Path,
    preview_avoid: Option<&HashSet<String>>,
) -> Result<(PathBuf, Option<UpscaleNote>)> {
    let t_total = std::time::Instant::now();
    let (raw, file_permit) = read_input(input)?;
    let t_read = t_total.elapsed();

    let out_path = match config.explicit_output_file() {
        Some(out) => out.to_path_buf(),
        None => final_path.to_path_buf(),
    };
    if same_path(&out_path, input) {
        anyhow::bail!("{}", msg().err_overwrite.replacen("{}", &input.display().to_string(), 1));
    }
    if fs_path(&out_path).is_dir() {
        anyhow::bail!("{}", msg().err_output_is_dir.replacen("{}", &out_path.display().to_string(), 1));
    }

    let vector = (config.format == ImageFormat::Pdf).then_some(config);
    let PreparedInput { raw, permit: file_permit, svg, page } =
        prepare_input(input, raw, file_permit, vector, None)?;
    let svg_render = svg
        .as_ref()
        .map(|s| parsed_svg_dims(s, config));

    let auto_named = !config.allows_explicit_replace();
    if let Some(page) = page {
        ensure_dir(&out_path)?;
        let bytes = crate::pdf::page_pdf(page)?;
        let published = if auto_named {
            atomic_write_no_replace(&out_path, &bytes)?
        } else {
            atomic_write(&out_path, &bytes)?;
            out_path
        };
        if config.profile {
            eprintln!("  ⏱ vector-pdf {:.2} s", t_total.elapsed().as_secs_f64());
        }
        return Ok((published, None));
    }

    let t_pipeline = std::time::Instant::now();
    let (mut decoded, upscale) =
        run_pipeline_owned_with_evict(raw, config, input, svg, svg_render, file_permit, None)?;
    let pipeline_secs = t_pipeline.elapsed();
    ensure_dir(&out_path)?;
    #[cfg(feature = "bg")]
    if config.cut {
        cut::saving(config);
    }
    let t_encode = std::time::Instant::now();
    let published = save_image(
        &decoded.img,
        &out_path,
        config,
        decoded.icc.as_deref(),
        decoded.exif.as_deref(),
        !auto_named,
    )?;
    let encode_secs = t_encode.elapsed();
    decoded.release_permit();
    let t_preview = std::time::Instant::now();
    write_preview_avoiding(
        &decoded.img,
        config,
        &input.file_stem().unwrap_or_default().to_string_lossy(),
        preview_avoid,
    )?;
    if config.profile {
        eprintln!(
            "  ⏱ read {:.2} s | pipeline {:.2} s | encode {:.2} s | preview {:.2} s | total {:.2} s",
            t_read.as_secs_f64(),
            pipeline_secs.as_secs_f64(),
            encode_secs.as_secs_f64(),
            t_preview.elapsed().as_secs_f64(),
            t_total.elapsed().as_secs_f64()
        );
    }
    Ok((published, upscale))
}

fn planned_dims(size: &Size, w: u32, h: u32) -> (u32, u32) {
    let (w, h) = (w.max(1), h.max(1));
    match size {
        Size::Width(tw) => (*tw, ((h as f64 * *tw as f64 / w as f64) as u32).max(1)),
        Size::Height(th) => (((w as f64 * *th as f64 / h as f64) as u32).max(1), *th),
        Size::Dimensions(tw, th) => (*tw, *th),
        Size::LongEdge(n) => {
            if w >= h {
                (*n, ((h as f64 * *n as f64 / w as f64) as u32).max(1))
            } else {
                (((w as f64 * *n as f64 / h as f64) as u32).max(1), *n)
            }
        }
        Size::MaxLongEdge(n) => {
            if *n >= w.max(h) {
                (w, h)
            } else if w >= h {
                (*n, ((h as f64 * *n as f64 / w as f64) as u32).max(1))
            } else {
                (((w as f64 * *n as f64 / h as f64) as u32).max(1), *n)
            }
        }
        Size::Percent(p) => (((w as f64 * p) as u32).max(1), ((h as f64 * p) as u32).max(1)),
    }
}

#[derive(Clone, Copy)]
struct UpscaleNote {
    w0: u32,
    h0: u32,
    tw: u32,
    th: u32,
}

type PdfTaskResult = Result<(crate::pdf::PdfPage, Option<UpscaleNote>), String>;

#[allow(clippy::too_many_arguments)]
fn check_resize_target_cropped(
    src_w: u32,
    src_h: u32,
    crop_left: f64,
    crop_top: f64,
    crop_w: f64,
    crop_h: f64,
    tw: u32,
    th: u32,
    bpp: u64,
    has_alpha: bool,
    stage_budget: &mut Option<&mut StageBudget<'_>>,
) -> Result<()> {
    if tw > trim::MAX_CANVAS_DIM || th > trim::MAX_CANVAS_DIM {
        anyhow::bail!(
            "Target image dimensions {}×{} exceed the {} px limit",
            tw,
            th,
            trim::MAX_CANVAS_DIM
        );
    }
    let max_alloc = crate::decode::max_alloc();
    let dst_bytes = (tw as u64)
        .checked_mul(th as u64)
        .and_then(|px| px.checked_mul(bpp.max(1)))
        .ok_or_else(|| mem_too_large_err(u64::MAX, max_alloc))?;
    let peak = trim::resize_peak_bytes_cropped(
        src_w, src_h, crop_left, crop_top, crop_w, crop_h, tw, th, bpp, has_alpha,
    );
    if let Some(sb) = stage_budget.as_deref_mut() {
        sb.ensure_peak(peak)?;
    } else if dst_bytes > max_alloc || peak > max_alloc {
        return Err(mem_too_large_err(peak, max_alloc));
    }
    Ok(())
}

fn check_resize_target(
    src_w: u32,
    src_h: u32,
    tw: u32,
    th: u32,
    bpp: u64,
    has_alpha: bool,
    stage_budget: &mut Option<&mut StageBudget<'_>>,
) -> Result<()> {
    check_resize_target_cropped(
        src_w,
        src_h,
        0.0,
        0.0,
        src_w as f64,
        src_h as f64,
        tw,
        th,
        bpp,
        has_alpha,
        stage_budget,
    )
}

fn check_fallback_resize_peak(
    src_w: u32,
    src_h: u32,
    tw: u32,
    th: u32,
    bpp: u64,
    stage_budget: &mut Option<&mut StageBudget<'_>>,
) -> Result<()> {
    if tw > trim::MAX_CANVAS_DIM || th > trim::MAX_CANVAS_DIM {
        anyhow::bail!(
            "Target image dimensions {}×{} exceed the {} px limit",
            tw,
            th,
            trim::MAX_CANVAS_DIM
        );
    }
    let max_alloc = crate::decode::max_alloc();
    let bpp = bpp.max(1);
    let src_bytes = (src_w as u64).saturating_mul(src_h as u64).saturating_mul(bpp);
    let dst_bytes = (tw as u64)
        .checked_mul(th as u64)
        .and_then(|px| px.checked_mul(bpp))
        .ok_or_else(|| mem_too_large_err(u64::MAX, max_alloc))?;
    let peak = src_bytes.saturating_add(dst_bytes);
    if let Some(sb) = stage_budget.as_deref_mut() {
        sb.ensure_peak(peak)?;
    } else if dst_bytes > max_alloc || peak > max_alloc {
        return Err(mem_too_large_err(peak, max_alloc));
    }
    Ok(())
}

fn apply_stage_resize(
    img: image::DynamicImage,
    size: &Size,
    preflight: &Preflight,
    mut stage_budget: Option<&mut StageBudget<'_>>,
) -> Result<(image::DynamicImage, Option<UpscaleNote>)> {
    // Scaled JPEG blocks round up. Reuse the oriented source ratio unless
    // a crop/trim changed the geometry or a two-sided cover crop is needed.
    if preflight.dct_n.is_some() && preflight.exact {
        let (tw, th) = preflight.target;
        if img.width() == tw && img.height() == th {
            return Ok((img, None));
        }
        let bpp = u64::from(img.color().bytes_per_pixel()).max(1);
        let has_alpha = img.color().has_alpha();
        check_resize_target(
            img.width(),
            img.height(),
            tw,
            th,
            bpp,
            has_alpha,
            &mut stage_budget,
        )?;
        let out = resize_dynamic(img, tw, th, ResizeOptions::new(), &mut stage_budget)?;
        return Ok((out, None));
    }
    apply_resize(img, size, stage_budget)
}

fn apply_resize(
    img: image::DynamicImage,
    size: &Size,
    mut stage_budget: Option<&mut StageBudget<'_>>,
) -> Result<(image::DynamicImage, Option<UpscaleNote>)> {
    let (w0, h0) = (img.width().max(1), img.height().max(1));
    let (tw, th) = planned_dims(size, w0, h0);
    let note = if tw > w0 || th > h0 {
        Some(UpscaleNote { w0, h0, tw, th })
    } else {
        None
    };
    let is_noop = match size {
        Size::LongEdge(n) => *n == w0.max(h0),
        Size::MaxLongEdge(n) => *n >= w0.max(h0),
        _ => false,
    };
    if is_noop {
        return Ok((img, None));
    }
    let bpp = u64::from(img.color().bytes_per_pixel()).max(1);
    let has_alpha = img.color().has_alpha();
    let out = match size {
        Size::Dimensions(tw, th) => {
            let (left, top, cw, ch) = cover_crop_box(w0, h0, *tw, *th);
            check_resize_target_cropped(
                w0,
                h0,
                left,
                top,
                cw,
                ch,
                *tw,
                *th,
                bpp,
                has_alpha,
                &mut stage_budget,
            )?;
            if img.pixel_type().is_some() {
                let opts = ResizeOptions::new().crop(left, top, cw, ch);
                let mut dst = image::DynamicImage::new(*tw, *th, img.color());
                let mut resizer = Resizer::new();
                if resizer.resize(&img, &mut dst, &opts).is_ok() {
                    return Ok((dst, note));
                }
                drop(resizer);
                drop(dst);
            }
            let ratio = (*tw as f64 / img.width() as f64).max(*th as f64 / img.height() as f64);
            let iw = (img.width() as f64 * ratio).ceil() as u32;
            let ih = (img.height() as f64 * ratio).ceil() as u32;
            check_fallback_resize_peak(w0, h0, iw, ih, bpp, &mut stage_budget)?;
            let tmp = img.resize_exact(iw, ih, FilterType::Lanczos3);
            drop(img);
            check_fallback_resize_peak(iw, ih, *tw, *th, bpp, &mut stage_budget)?;
            let x = (iw.saturating_sub(*tw)) / 2;
            let y = (ih.saturating_sub(*th)) / 2;
            tmp.crop_imm(x, y, *tw, *th)
        }
        _ => {
            check_resize_target(w0, h0, tw, th, bpp, has_alpha, &mut stage_budget)?;
            match size {
                Size::Width(tw) => {
                    let h = ((img.height() as f64 * *tw as f64 / img.width() as f64) as u32).max(1);
                    resize_dynamic(img, *tw, h, ResizeOptions::new(), &mut stage_budget)?
                }
                Size::Height(th) => {
                    let w = ((img.width() as f64 * *th as f64 / img.height() as f64) as u32).max(1);
                    resize_dynamic(img, w, *th, ResizeOptions::new(), &mut stage_budget)?
                }
                Size::Dimensions(..) => unreachable!(),
                Size::LongEdge(n) => {
                    if img.width() >= img.height() {
                        let h = ((img.height() as f64 * *n as f64 / img.width() as f64) as u32).max(1);
                        resize_dynamic(img, *n, h, ResizeOptions::new(), &mut stage_budget)?
                    } else {
                        let w = ((img.width() as f64 * *n as f64 / img.height() as f64) as u32).max(1);
                        resize_dynamic(img, w, *n, ResizeOptions::new(), &mut stage_budget)?
                    }
                }
                Size::MaxLongEdge(n) => {
                    if img.width() >= img.height() {
                        let h = ((img.height() as f64 * *n as f64 / img.width() as f64) as u32).max(1);
                        resize_dynamic(img, *n, h, ResizeOptions::new(), &mut stage_budget)?
                    } else {
                        let w = ((img.width() as f64 * *n as f64 / img.height() as f64) as u32).max(1);
                        resize_dynamic(img, w, *n, ResizeOptions::new(), &mut stage_budget)?
                    }
                }
                Size::Percent(p) => {
                    let w = ((img.width() as f64 * p) as u32).max(1);
                    let h = ((img.height() as f64 * p) as u32).max(1);
                    resize_dynamic(img, w, h, ResizeOptions::new(), &mut stage_budget)?
                }
            }
        }
    };
    Ok((out, note))
}

fn svg_target_dims(native: (u32, u32), size: Option<&Size>) -> ((u32, u32), bool) {
    target_from_extent((native.0 as f64, native.1 as f64), size)
}

// Keep the SVG viewport in user units until the final pixel dimensions
// are known. Rounding 1.5 x 2 to 2 x 2 before scaling changes the aspect.
fn target_from_extent((w, h): (f64, f64), size: Option<&Size>) -> ((u32, u32), bool) {
    let native = (w.ceil() as u32, h.ceil() as u32);
    let pixels = |n: f64| (n as u32).max(1);
    let by_width = |x| ((x, pixels(h * x as f64 / w)), true);
    let by_height = |y| ((pixels(w * y as f64 / h), y), true);
    match size {
        None => (native, true),
        Some(Size::Width(tw)) => by_width(*tw),
        Some(Size::Height(th)) => by_height(*th),
        Some(Size::MaxLongEdge(n)) if *n as f64 >= w.max(h) => (native, true),
        Some(Size::LongEdge(n) | Size::MaxLongEdge(n)) => {
            if *n as f64 == w.max(h) && w.fract() == 0. && h.fract() == 0. {
                (native, true)
            } else if w >= h {
                by_width(*n)
            } else {
                by_height(*n)
            }
        }
        Some(Size::Percent(p)) => ((pixels(w * *p), pixels(h * *p)), true),
        Some(Size::Dimensions(tw, th)) => {
            let ratio = (*tw as f64 / w).max(*th as f64 / h);
            (((w * ratio).ceil() as u32, (h * ratio).ceil() as u32), false)
        }
    }
}

fn clamp_dims_proportional(w: f64, h: f64, max_dim: u32) -> (u32, u32) {
    let max_f = max_dim as f64;
    let long = w.max(h);
    let (cw, ch) = if long.is_finite() && long > max_f {
        let k = max_f / long;
        (w * k, h * k)
    } else {
        (w, h)
    };
    let rw = if cw.is_finite() {
        (cw.round() as u32).clamp(1, max_dim)
    } else {
        max_dim
    };
    let rh = if ch.is_finite() {
        (ch.round() as u32).clamp(1, max_dim)
    } else {
        max_dim
    };
    (rw, rh)
}

fn parsed_svg_dims(svg: &decode::ParsedSvg, config: &Config) -> ((u32, u32), bool) {
    let extent = svg.tree.size();
    render_extent((extent.width() as f64, extent.height() as f64), config)
}

fn svg_render_dims(native: (u32, u32), config: &Config) -> ((u32, u32), bool) {
    render_extent((native.0 as f64, native.1 as f64), config)
}

fn render_extent((nw, nh): (f64, f64), config: &Config) -> ((u32, u32), bool) {
    let ((tw, th), exact) = target_from_extent((nw, nh), config.target_size.as_ref());
    if config.trim.is_none() && !(config.crop && matches!(config.target_size, Some(Size::Percent(_)))) {
        return ((tw, th), exact);
    }
    if matches!(config.target_size, Some(Size::Percent(_))) {
        return (
            clamp_dims_proportional(nw, nh, trim::MAX_CANVAS_DIM),
            false,
        );
    }
    let scale = 1.0f64
        .max(tw as f64 / nw)
        .max(th as f64 / nh);
    let (rw, rh) = clamp_dims_proportional(
        nw * scale,
        nh * scale,
        trim::MAX_CANVAS_DIM,
    );
    ((rw, rh), false)
}

// Both ICO and slideshow output require premultiplied filtering. Borrow the
// source so a large original isn't cloned for the first icon downsample.
fn resize_for_canvas(img: &image::DynamicImage, w: u32, h: u32) -> Result<image::DynamicImage> {
    let mut dst = image::DynamicImage::new(w, h, img.color());
    Resizer::new().resize(img, &mut dst, &ResizeOptions::new().use_alpha(true))?;
    Ok(dst)
}

fn resize_dynamic(
    img: image::DynamicImage,
    w: u32,
    h: u32,
    opts: ResizeOptions,
    stage_budget: &mut Option<&mut StageBudget<'_>>,
) -> Result<image::DynamicImage> {
    let resized = resize_borrowed(&img, w, h, opts, stage_budget)?;
    if let Some(slot) = stage_budget.as_deref_mut().and_then(|s| s.retain.take()) {
        let budget = mem_budget();
        let need = raster_storage(&img);
        if need <= budget.total() / 4 && budget.try_acquire(need) {
            *slot = Some((img, MemPermit { budget, need }));
        }
    }
    Ok(resized)
}

fn resize_borrowed(
    img: &image::DynamicImage,
    w: u32,
    h: u32,
    opts: ResizeOptions,
    stage_budget: &mut Option<&mut StageBudget<'_>>,
) -> Result<image::DynamicImage> {
    let bpp = u64::from(img.color().bytes_per_pixel()).max(1);
    if img.pixel_type().is_none() {
        check_fallback_resize_peak(img.width(), img.height(), w, h, bpp, stage_budget)?;
        return Ok(img.resize_exact(w, h, FilterType::Lanczos3));
    }
    let mut dst = image::DynamicImage::new(w, h, img.color());
    let mut resizer = Resizer::new();
    if resizer.resize(img, &mut dst, &opts).is_ok() {
        Ok(dst)
    } else {
        drop(resizer);
        drop(dst);
        check_fallback_resize_peak(img.width(), img.height(), w, h, bpp, stage_budget)?;
        Ok(img.resize_exact(w, h, FilterType::Lanczos3))
    }
}

fn sharpen_alpha<T>(buf: &mut [T], w: usize, h: usize, channels: usize, threshold: i32, max: u32)
where T: Copy + Into<f32> + TryFrom<u32> + Send + Sync {
    let taps = [0.054488f32, 0.244201, 0.402620, 0.244201, 0.054488];
    let alpha = channels - 1;
    let stride = w * channels;
    let mut tmp = vec![[0.0f32; 2]; w * h];
    let limit = threshold as f32 * (max / 255) as f32;
    for c in 0..alpha {
        tmp.par_chunks_mut(w).enumerate().for_each(|(y,row)| {
            let src = &buf[y*stride..(y+1)*stride];
            for (x,pair) in row.iter_mut().enumerate() {
                let (mut value, mut weight) = (0.0f32, 0.0f32);
                for (i,t) in taps.iter().enumerate() {
                    let pos = (x+i).saturating_sub(2).min(w-1) * channels;
                    let a = src[pos+alpha].into() * t;
                    value += src[pos+c].into() * a;
                    weight += a;
                }
                *pair = [value, weight];
            }
        });
        buf.par_chunks_mut(stride).enumerate().for_each(|(y,row)| {
            for (x,pixel) in row.chunks_exact_mut(channels).enumerate() {
                if pixel[alpha].into() == 0.0 { continue; }
                let (mut value, mut weight) = (0.0f32, 0.0f32);
                for (i,t) in taps.iter().enumerate() {
                    let [v,a] = tmp[(y+i).saturating_sub(2).min(h-1)*w+x];
                    value += v*t;
                    weight += a*t;
                }
                let orig = pixel[c].into();
                let diff = orig - value / weight;
                if diff.abs() >= limit {
                    let sharpened = (orig+diff).clamp(0.0,max as f32).round() as u32;
                    if let Ok(v) = T::try_from(sharpened) { pixel[c] = v; }
                }
            }
        });
    }
}

fn weighted_sharpen(img: &image::DynamicImage) -> bool {
    use image::DynamicImage::*;
    match img {
        ImageRgba8(p) => p.pixels().any(|v| v[3] != u8::MAX),
        ImageLumaA8(p) => p.pixels().any(|v| v[1] != u8::MAX),
        ImageRgba16(p) => p.pixels().any(|v| v[3] != u16::MAX),
        ImageLumaA16(p) => p.pixels().any(|v| v[1] != u16::MAX),
        _ => false,
    }
}

fn sharpen_scratch(img: &image::DynamicImage, weighted: bool) -> u64 {
    u64::from(img.width()) * u64::from(img.height()) * if weighted { 8 } else { 4 }
}

fn sharpen_par(mut img: image::DynamicImage, threshold: i32, weighted: bool) -> image::DynamicImage {
    use image::DynamicImage::*;
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w == 0 || h == 0 { return img; }
    let byte = |v: f32| v as u8;
    let word = |v: f32| v as u16;
    match &mut img {
        ImageRgba8(p) if weighted => sharpen_alpha(p.as_mut(), w, h, 4, threshold, 255),
        ImageLumaA8(p) if weighted => sharpen_alpha(p.as_mut(), w, h, 2, threshold, 255),
        ImageRgba16(p) if weighted => sharpen_alpha(p.as_mut(), w, h, 4, threshold, 65535),
        ImageLumaA16(p) if weighted => sharpen_alpha(p.as_mut(), w, h, 2, threshold, 65535),
        ImageLuma8(p) => unsharp_plane(p.as_mut(), w, h, 1, threshold, 255, byte),
        ImageLumaA8(p) => unsharp_plane(p.as_mut(), w, h, 2, threshold, 255, byte),
        ImageRgb8(p) => unsharp_plane(p.as_mut(), w, h, 3, threshold, 255, byte),
        ImageRgba8(p) => unsharp_plane(p.as_mut(), w, h, 4, threshold, 255, byte),
        ImageLuma16(p) => unsharp_plane(p.as_mut(), w, h, 1, threshold, 65535, word),
        ImageLumaA16(p) => unsharp_plane(p.as_mut(), w, h, 2, threshold, 65535, word),
        ImageRgb16(p) => unsharp_plane(p.as_mut(), w, h, 3, threshold, 65535, word),
        ImageRgba16(p) => unsharp_plane(p.as_mut(), w, h, 4, threshold, 65535, word),
        _ => return img.unsharpen(1.0, threshold),
    }
    img
}

fn unsharp_plane<T: Copy + Into<f32> + Send + Sync>(
    buf: &mut [T], w: usize, h: usize, ch: usize, threshold: i32,
    max: u32, cast: impl Fn(f32) -> T + Sync,
) {
    let limit = threshold as f32 * (max / 255) as f32;
    let taps = [0.054488f32, 0.244201, 0.402620, 0.244201, 0.054488];
    let r = 2isize;
    let stride = w * ch;
    let mut tmp = vec![0f32; w * h];
    let ncolor = if ch == 2 || ch == 4 { ch - 1 } else { ch };
    for c in 0..ncolor {
        let src_plane: &[T] = buf;
        tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let src = &src_plane[y * stride..(y + 1) * stride];
            for (x, item) in row.iter_mut().enumerate().take(w) {
                let mut acc = 0f32;
                for (k, t) in taps.iter().enumerate() {
                    let xx = (x as isize + k as isize - r).clamp(0, (w - 1) as isize) as usize;
                    acc += src[xx * ch + c].into() * t;
                }
                *item = acc;
            }
        });
        buf.par_chunks_mut(stride).enumerate().for_each(|(y, row)| {
            for x in 0..w {
                let mut acc = 0f32;
                for (k, t) in taps.iter().enumerate() {
                    let yy = (y as isize + k as isize - r).clamp(0, (h - 1) as isize) as usize;
                    acc += tmp[yy * w + x] * t;
                }
                let o = row[x * ch + c].into();
                let diff = o - acc;
                let amt = if diff.abs() >= limit { diff } else { 0.0 };
                row[x * ch + c] = cast((o + amt).clamp(0.0, max as f32).round());
            }
        });
    }
}

// ── save_image ────────────────────────────────────────────────

fn save_image(
    img: &image::DynamicImage,
    out: &Path,
    config: &Config,
    icc: Option<&[u8]>,
    exif: Option<&[u8]>,
    allow_replace: bool,
) -> Result<PathBuf> {
    let exif = if config.keep_exif { exif } else { None };
    let bytes = encode_to_vec(img, config, icc, exif)?;
    if allow_replace {
        atomic_write(out, &bytes)?;
        Ok(out.to_path_buf())
    } else {
        atomic_write_no_replace(out, &bytes)
    }
}

/// Owns a newly created temporary file and removes it on Drop unless disarmed.
/// Only constructed after exclusive creation (`create_new(true)`) succeeds.
struct TempFileGuard {
    fs_path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    fn new(fs_path: PathBuf) -> Self {
        Self { fs_path, armed: true }
    }

    fn path(&self) -> &Path {
        &self.fs_path
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.fs_path);
        }
    }
}

fn temp_path(out: &Path) -> PathBuf {
    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    out.with_file_name(format!(".sm_{}_{:08x}_{:x}.tmp", pid, fastrand::u32(..), seq))
}

fn create_exclusive_temp_with<F>(
    mut next_candidate: F,
    max_attempts: usize,
) -> std::io::Result<(TempFileGuard, fs::File)>
where
    F: FnMut(usize) -> PathBuf,
{
    for attempt in 0..max_attempts {
        let candidate = next_candidate(attempt);
        let cand_fs = fs_path(&candidate);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&cand_fs)
        {
            Ok(file) => return Ok((TempFileGuard::new(cand_fs), file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "failed to allocate a unique temporary file after retries",
    ))
}

fn create_exclusive_temp_near(target: &Path) -> std::io::Result<(TempFileGuard, fs::File)> {
    let target_fs = fs_path(target);
    create_exclusive_temp_with(|_| temp_path(&target_fs), 256)
}

fn copy_file_to_exclusive_temp(src_fs: &Path, dst_for_dir: &Path) -> Result<TempFileGuard> {
    let mut src_file = fs::File::open(src_fs)?;
    let (guard, mut dst_file) = create_exclusive_temp_near(dst_for_dir)?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = src_file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        dst_file.write_all(&buf[..n])?;
    }
    dst_file.flush()?;
    drop(dst_file);
    Ok(guard)
}

fn write_exclusive_file(path_fs: &Path, bytes: &[u8]) -> Result<()> {
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path_fs)?;
    let mut guard = TempFileGuard::new(path_fs.to_path_buf());
    let mut file = file;
    file.write_all(bytes)?;
    file.flush()?;
    drop(file);
    guard.disarm();
    Ok(())
}

fn atomic_write(out: &Path, bytes: &[u8]) -> Result<()> {
    atomic_write_file_with(out, |file| Ok(file.write_all(bytes)?))
}

fn atomic_write_no_replace(preferred: &Path, bytes: &[u8]) -> Result<PathBuf> {
    let (mut guard, mut file) = create_exclusive_temp_near(preferred)?;
    file.write_all(bytes)?;
    file.flush()?;
    drop(file);
    let published = publish_temp_no_replace(guard.path(), preferred, 0)?;
    guard.disarm();
    Ok(published)
}

fn atomic_write_file_with<F>(out: &Path, write: F) -> Result<()>
where
    F: FnOnce(&mut fs::File) -> Result<()>,
{
    let out_buf = fs_path(out);
    let (mut guard, mut file) = create_exclusive_temp_near(out)?;
    write(&mut file)?;
    file.flush()?;
    drop(file);
    fs::rename(guard.path(), &out_buf)?;
    guard.disarm();
    Ok(())
}

// ── process_and_write_stdout / encode_to_vec ──────────────────

fn pdf_bg_fill(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    format!(
        "q\n{} {} {} rg\n0 0 {} {} re\nf\nQ\n",
        crate::util::fmt_num(rgb[0] as f32 / 255.0),
        crate::util::fmt_num(rgb[1] as f32 / 255.0),
        crate::util::fmt_num(rgb[2] as f32 / 255.0),
        crate::util::fmt_num(width as f32),
        crate::util::fmt_num(height as f32)
    )
    .into_bytes()
}

fn apply_vector_bg(page: &mut crate::svg_pdf::VectorPage, config: &Config) {
    let Some(text) = config.bg_color.as_deref() else { return };
    let Ok(Some(rgb)) = bgcolor::parse_color(text) else { return };
    let mut prefixed = pdf_bg_fill(page.width, page.height, rgb);
    prefixed.extend_from_slice(&page.content);
    page.content = prefixed;
}

fn vector_pdf_page(
    svg: Option<&crate::decode::ParsedSvg>,
    render: Option<((u32, u32), bool)>,
    config: &Config,
    space: &decode::SvgSpace<'_>,
) -> Option<crate::pdf::PdfPage> {
    if config.sharpen || config.scan || config.crop || config.cut || config.trim.is_some() {
        return None;
    }
    let ((w, h), true) = render? else { return None };
    let mut vector = crate::svg_pdf::build_svg_charged(svg?, w, h, config.grayscale, space)?;
    apply_vector_bg(&mut vector, config);
    let mut page = crate::pdf::PdfPage::Vector(vector);
    page.apply_print_page(config);
    Some(page)
}

fn process_bytes(raw: &[u8], config: &Config, held: Option<&MemPermit<'_>>) -> Result<Vec<u8>> {
    let svg = if looks_like_svg(raw) {
        Some(parse_svg_for_render(raw, None)?)
    } else { None };
    let svg_render = svg
        .as_ref()
        .map(|s| parsed_svg_dims(s, config));

    if config.format == ImageFormat::Pdf {
        let space = decode::SvgSpace::default();
        let page = vector_pdf_page(svg.as_ref(), svg_render, config, &space);
        let (_permit, _) = space.finish()?;
        if let Some(page) = page {
            return crate::pdf::page_pdf(page);
        }
    }
    let (decoded, _) = run_pipeline(raw, config, None, svg.as_ref(), svg_render, held)?;
    let exif = if config.keep_exif { decoded.exif.as_deref() } else { None };
    encode_to_vec(&decoded.img, config, decoded.icc.as_deref(), exif)
}

fn process_and_write_stdout(raw: &[u8], config: &Config, held: Option<&MemPermit<'_>>) -> Result<()> {
    let bytes = process_bytes(raw, config, held)?;
    std::io::stdout().write_all(&bytes)?;
    Ok(())
}

// ── auto_orient ───────────────────────────────────────────────

fn apply_orient(img: image::DynamicImage, orientation: Option<u32>) -> image::DynamicImage {
    match orientation {
        Some(2) => img.fliph(),
        Some(3) => img.rotate180(),
        Some(4) => img.flipv(),
        Some(5) => quarter_turn::rotate(&img.fliph(), false),
        Some(6) => quarter_turn::rotate(&img, true),
        Some(7) => quarter_turn::rotate(&img.fliph(), true),
        Some(8) => quarter_turn::rotate(&img, false),
        _ => img,
    }
}

// ── banner ────────────────────────────────────────────────────

fn banner_quality_value(config: &Config, m: &lang::Messages) -> String {
    if config.max_bytes.is_some() && !config.quality_explicit {
        m.quality_auto.to_string()
    } else {
        format!("{}", config.quality)
    }
}

fn banner(config: &Config) {
    banner_with(config, &[]);
}

fn print_banner_frame(cut: bool, pairs: &[(&str, String)]) {
    let m = msg();
    let title = if cut { m.banner_title_cut } else { m.banner_title };
    let by_line = format!("{} Version: {}", m.banner_by, env!("CARGO_PKG_VERSION"));
    const EMAIL: &str = "🖂  seamaestro@proton.me";
    const URL: &str = "⎇  https://github.com/SeaMaestro/SeaMaestroResize";

    let label_w = pairs
        .iter()
        .map(|(l, _)| crate::help::text_width(l))
        .max()
        .unwrap_or(0)
        .max(13)
        + 1;
    let mut inner = 58usize;
    for s in [title, m.banner_tagline, by_line.as_str(), EMAIL, URL] {
        inner = inner.max(crate::help::text_width(s));
    }
    for (_, v) in pairs {
        inner = inner.max(label_w + crate::help::text_width(v));
    }

    let top = "═".repeat(inner + 4);
    eprintln!("  ╔{}╗", top);
    eprintln!("  ║  {}  ║", pad_right(title, inner));
    eprintln!("  ║  {}  ║", pad_right(m.banner_tagline, inner));
    eprintln!("  ║  {}  ║", pad_right(&by_line, inner));
    eprintln!("  ║  {}  ║", pad_right(EMAIL, inner));
    eprintln!("  ║  {}  ║", pad_right(URL, inner));
    if !pairs.is_empty() {
        eprintln!("  ╠{}╣", "─".repeat(inner + 4));
    }
    for (label, value) in pairs {
        let pad = " ".repeat(label_w.saturating_sub(crate::help::text_width(label)));
        eprintln!("  ║  {}{}{}  ║", label, pad, pad_right(value, inner - label_w));
    }
    eprintln!("  ╚{}╝", top);
}

fn banner_size_value(config: &Config, m: &lang::Messages) -> String {
    let size_str = match &config.target_size {
        Some(Size::Width(w)) => m.size_wide.replacen("{}", &w.to_string(), 1),
        Some(Size::Height(h)) => m.size_tall.replacen("{}", &h.to_string(), 1),
        Some(Size::Dimensions(w, h)) => m.size_crop
            .replacen("{}", &w.to_string(), 1)
            .replacen("{}", &h.to_string(), 1),
        Some(Size::LongEdge(n)) | Some(Size::MaxLongEdge(n)) => m.size_long_edge.replacen("{}", &n.to_string(), 1),
        Some(Size::Percent(p)) => m.size_percent.replacen("{:.0}", &format!("{:.0}", p * 100.0), 1),
        None => m.size_original.to_string(),
    };
    match (config.print_w_cm, config.print_h_cm) {
        (Some(w), Some(h)) => m
            .size_cm_both
            .replacen("{}", &crate::util::fmt_num3(w), 1)
            .replacen("{}", &crate::util::fmt_num3(h), 1)
            .replacen("{}", &config.dpi.to_string(), 1)
            .replacen("{}", &size_str, 1),
        (Some(w), None) => m
            .size_cm_wide
            .replacen("{}", &crate::util::fmt_num3(w), 1)
            .replacen("{}", &config.dpi.to_string(), 1)
            .replacen("{}", &size_str, 1),
        (None, Some(h)) => m
            .size_cm_tall
            .replacen("{}", &crate::util::fmt_num3(h), 1)
            .replacen("{}", &config.dpi.to_string(), 1)
            .replacen("{}", &size_str, 1),
        (None, None) => size_str,
    }
}

fn banner_with(config: &Config, extra: &[(&str, String)]) {
    let m = msg();
    let size_str = banner_size_value(config, m);
    let fmt_str = match config.format {
        ImageFormat::Png if config.motion.apng => "APNG".to_string(),
        ImageFormat::WebP if config.lossless => m.fmt_webp_lossless.to_string(),
        ImageFormat::Jpeg if config.baseline => "JPEG · Baseline".to_string(),
        ImageFormat::Jpeg => "JPEG · Progressive".to_string(),
        ImageFormat::Pdf if config.baseline => "PDF · JPEG Baseline".to_string(),
        ImageFormat::Pdf if !config.lossless => "PDF · JPEG Progressive".to_string(),
        f => f.extension().to_uppercase(),
    };
    let mut pairs: Vec<(&str, String)> = Vec::new();
    pairs.extend_from_slice(extra);
    pairs.push((m.label_size, size_str));
    if config.motion.dpi && config.print_w_cm.is_none() && config.print_h_cm.is_none() {
        pairs.push(("DPI:", config.dpi.to_string()));
    }
    pairs.push((m.label_format, fmt_str));
    if !config.format.is_lossless() && !is_lossless_mode(config) {
        pairs.push((m.label_quality, banner_quality_value(config, m)));
    }
    if let Some(max_bytes) = config.max_bytes {
        pairs.push((m.label_max, max_size::format_max_decimal(max_bytes)));
    }
    if is_lossless_mode(config) {
        pairs.push((m.label_lossless, m.on.to_string()));
    }
    if config.grayscale {
        pairs.push((m.label_grayscale, m.on.to_string()));
    }
    if config.merge {
        pairs.push((m.label_merge, m.on.to_string()));
    }
    if config.cut {
        pairs.push((m.label_cut, m.on.to_string()));
    }
    if config.keep_exif
        && matches!(config.format, ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Jxl | ImageFormat::Avif)
    {
        pairs.push((m.label_exif, m.on.to_string()));
    }
    if config.sharpen {
        pairs.push((m.label_sharpen, m.on.to_string()));
    }
    if config.crop {
        pairs.push((m.label_crop, m.on.to_string()));
    }
    if let Some(margin) = config.trim {
        pairs.push((m.label_trim, margin.format_banner()));
    }
    if config.scan {
        pairs.push((m.label_scan, m.on.to_string()));
    }
    if config.shanty {
        pairs.push((m.label_shanty, m.on.to_string()));
    }
    if config.cut {
        let engine = match config.ep { 1 => "CPU", 2 => "DirectML", _ => m.quality_auto };
        pairs.push((m.label_ep, engine.to_string()));
        if config.threads > 0 {
            pairs.push((m.label_threads, config.threads.to_string()));
        }
    }
    if let Some(bg) = &config.bg_color {
        pairs.push((m.label_bg, bg.clone()));
    }
    if let Some(dir) = &config.preview_dir {
        pairs.push((m.label_preview, dir.clone()));
    }
    if config.keep_names {
        pairs.push((m.label_name, m.on.to_string()));
    }
    if config.profile {
        pairs.push((m.label_profile, m.on.to_string()));
    }
    if config.no_refine {
        pairs.push((m.label_norefine, m.on.to_string()));
    }
    if !config.de_fringe {
        pairs.push((m.label_plain, m.on.to_string()));
    }
    if config.tile {
        pairs.push((m.label_tile, m.on.to_string()));
    }
    if !config.raw_alpha {
        pairs.push((m.label_hard, m.on.to_string()));
    }

    print_banner_frame(config.cut, &pairs);
    if config.shanty { eprintln!("  {}", next_shanty()); }
    if matches!(config.format, ImageFormat::Avif) && !crate::encode::avx2_available() {
        eprintln!("  {}", msg().warn_avif_no_avx2);
    }
    if (config.print_w_cm.is_some() || config.print_h_cm.is_some())
        && matches!(config.format, ImageFormat::Gif | ImageFormat::Ico | ImageFormat::Qoi)
    {
        let name = config.format.extension().to_uppercase();
        eprintln!("  {}", m.note_dpi_not_kept.replacen("{}", &name, 1));
    }
    eprintln!();
}

// ── captain_log ────────────────────────────────────────────────

fn captain_log(total: usize) {
    let m = msg();
    let idx = fastrand::usize(..m.weather.len());
    let icon = lang::WEATHER_ICONS[idx];
    let weather = m.weather[idx];
    let body = match total {
        0 => m.log_body[0].to_string(),
        1 => m.log_body[1].to_string(),
        n @ 2..=10 => m.log_body[2].replacen("{}", &n.to_string(), 1),
        n @ 11..=20 => m.log_body[3].replacen("{}", &n.to_string(), 1),
        n @ 21..=30 => m.log_body[4].replacen("{}", &n.to_string(), 1),
        n @ 31..=40 => m.log_body[5].replacen("{}", &n.to_string(), 1),
        n @ 41..=50 => m.log_body[6].replacen("{}", &n.to_string(), 1),
        n @ 51..=100 => m.log_body[7].replacen("{}", &n.to_string(), 1),
        n @ 101..=200 => m.log_body[8].replacen("{}", &n.to_string(), 1),
        n @ 201..=500 => m.log_body[9].replacen("{}", &n.to_string(), 1),
        n => m.log_body[10].replacen("{}", &n.to_string(), 1),
    };
    let line = m.log_header
        .replacen("{}", &body, 1)
        .replacen("{}", icon, 1)
        .replacen("{}", weather, 1);
    eprintln!("  {}", line);
    eprintln!("  ═══════════════════════════════════════════════");
    eprintln!();
}

// ── human_size ─────────────────────────────────────────────────

fn format_elapsed(d: std::time::Duration) -> String {
    let total = d.as_secs_f64();
    let cyrillic = matches!(*LANG.read().unwrap(), lang::Lang::Ru | lang::Lang::Uk);
    if total < 0.1 {
        let unit = if cyrillic { "мс" } else { "ms" };
        if d.as_millis() == 0 { format!("<1 {unit}") } else { format!("{} {unit}", d.as_millis()) }
    } else if total < 60.0 {
        if cyrillic { format!("{total:.1} с").replace('.', ",") } else { format!("{total:.1}s") }
    } else {
        let secs = d.as_secs();
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        let s = secs % 60;
        if cyrillic {
            let (hr, min) = if *LANG.read().unwrap() == lang::Lang::Uk { ("год", "хв") } else { ("ч", "мин") };
            if h > 0 { format!("{h} {hr} {m} {min} {s} с") } else { format!("{m} {min} {s} с") }
        } else if h > 0 {
            format!("{}h {}m {}s", h, m, s)
        } else {
            format!("{}m {}s", m, s)
        }
    }
}

fn human_size(bytes: u64) -> String {
    if bytes < 1_000 { format!("{} B", bytes) }
    else if bytes < 1_000_000 { format!("{:.1} KB", bytes as f64 / 1_000.0) }
    else if bytes < 1_000_000_000 { format!("{:.1} MB", bytes as f64 / 1_000_000.0) }
    else { format!("{:.2} GB", bytes as f64 / 1_000_000_000.0) }
}

// ── short_name ─────────────────────────────────────────────────

fn short_name(name: &str, max: usize) -> String {
    let w = UnicodeWidthStr::width(name);
    if w <= max { return name.to_string(); }

    let (stem, ext) = match name.rfind('.') {
        Some(dot) => {
            let (s, e) = name.split_at(dot);
            (s, e) // e starts with '.'
        }
        None => (name, ""),
    };

    let ext_w = UnicodeWidthStr::width(ext);
    let ellipsis_w = 3;
    let tail_chars = 5;

    // Fallback if max is too small for anything but begin...
    if max <= ellipsis_w + ext_w + 1 {
        let mut result = String::new();
        let mut cur = 0;
        for ch in name.chars() {
            let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
            if cur + cw + ellipsis_w <= max {
                result.push(ch);
                cur += cw;
            } else { break; }
        }
        return format!("{}...", result);
    }

    // Tail: last 'tail_chars' of stem (if stem long enough)
    let tail_str: String = if stem.chars().count() > tail_chars {
        let skip = stem.chars().count() - tail_chars;
        stem.chars().skip(skip).collect()
    } else {
        stem.to_string()
    };
    let tail_w = UnicodeWidthStr::width(tail_str.as_str());
    let available_for_begin = max.saturating_sub(ellipsis_w + tail_w + ext_w);

    let mut begin = String::new();
    let mut cur_w = 0;
    for ch in stem.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
        if cur_w + cw <= available_for_begin {
            begin.push(ch);
            cur_w += cw;
        } else { break; }
    }

    if stem.chars().count() <= tail_chars {
        return format!("{}...{}", begin, ext);
    }

    format!("{}...{}{}", begin, tail_str, ext)
}

// ── random_funny_message ───────────────────────────────────────

fn random_funny_message(smaller: bool) -> &'static str {
    let m = msg();
    let extra = if smaller { m.funny_smaller.as_slice() } else { &[] };
    let i = fastrand::usize(..m.funny.len() + extra.len());
    m.funny.get(i).copied().unwrap_or_else(|| extra[i - m.funny.len()])
}

struct MergeGroup<'a> {
    dir: PathBuf,
    files: Vec<&'a InputEntry>,
}

fn group_by_parent<'a>(entries: &[&'a InputEntry]) -> Vec<MergeGroup<'a>> {
    let mut map: HashMap<PathBuf, Vec<&'a InputEntry>> = HashMap::new();
    for e in entries {
        let parent = e.file.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
        map.entry(parent).or_default().push(*e);
    }
    let mut groups: Vec<MergeGroup<'a>> = map
        .into_iter()
        .map(|(dir, files)| MergeGroup { dir, files })
        .collect();
    groups.sort_by_key(|a| path_key(&a.dir));
    groups
}

struct MergeWindowState {
    next_claim: usize,
    next_write: usize,
    reserved_bytes: u64,
    buffered_bytes: u64,
}

/// Bounds worker lookahead and completed-page RAM in streaming Merge pipelines
/// without risking deadlock: the head-of-line item (`next_claim == next_write`)
/// is always permitted regardless of `reserved_bytes + buffered_bytes`.
struct MergeWindow {
    estimates: Vec<u64>,
    max_ahead: usize,
    max_bytes: u64,
    state: Mutex<MergeWindowState>,
    cv: std::sync::Condvar,
}

impl MergeWindow {
    fn new(estimates: Vec<u64>, workers: usize) -> Self {
        let max_bytes = (usable_ram() / 8).clamp(64 * 1024 * 1024, 256 * 1024 * 1024);
        Self::with_max_bytes(estimates, workers, max_bytes)
    }

    fn with_max_bytes(estimates: Vec<u64>, workers: usize, max_bytes: u64) -> Self {
        Self {
            estimates,
            max_ahead: workers.saturating_mul(2).max(2),
            max_bytes,
            state: Mutex::new(MergeWindowState {
                next_claim: 0,
                next_write: 0,
                reserved_bytes: 0,
                buffered_bytes: 0,
            }),
            cv: std::sync::Condvar::new(),
        }
    }

    fn claim(&self) -> Option<(usize, u64)> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if st.next_claim >= self.estimates.len() {
                return None;
            }
            let idx = st.next_claim;
            let est = self.estimates[idx];
            let is_head = idx == st.next_write;
            let ahead = idx.saturating_sub(st.next_write);
            let committed = st.reserved_bytes.saturating_add(st.buffered_bytes);
            if is_head
                || (ahead < self.max_ahead && committed.saturating_add(est) <= self.max_bytes)
            {
                st.next_claim += 1;
                st.reserved_bytes = st.reserved_bytes.saturating_add(est);
                return Some((idx, est));
            }
            st = self.cv.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn settle(&self, reserved_est: u64, actual_bytes: u64) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.reserved_bytes = st.reserved_bytes.saturating_sub(reserved_est);
        st.buffered_bytes = st.buffered_bytes.saturating_add(actual_bytes);
        if actual_bytes < reserved_est {
            self.cv.notify_all();
        }
    }

    fn mark_written(&self, new_next_write: usize, freed_bytes: u64) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.next_write = new_next_write;
        st.buffered_bytes = st.buffered_bytes.saturating_sub(freed_bytes);
        self.cv.notify_all();
    }
}

fn estimate_merge_item_bytes(path: &Path) -> u64 {
    fs::metadata(fs_path(path))
        .map(|m| m.len())
        .unwrap_or(256 * 1024)
        .max(64 * 1024)
}

fn cap_name_parts(parts: &[String]) -> String {
    const LIMIT: usize = 120;
    const HEAD: usize = 55;
    const TAIL: usize = 55;
    let full = parts.join("_");
    let chars = full.chars().count();
    if chars <= LIMIT {
        return full;
    }
    let head: String = full.chars().take(HEAD).collect();
    let tail: String = full.chars().skip(chars - TAIL).collect();
    let hash = crc32fast::hash(full.as_bytes());
    format!("{}_{:08x}_{}", head, hash, tail)
}

fn merge_path_plans(
    groups: &[MergeGroup<'_>],
    common_base: &Path,
    out_dir: &Path,
) -> Vec<(usize, PathBuf, String)> {
    let root_name = common_base.file_name().map(|s| s.to_string_lossy().into_owned())
        .or_else(|| std::env::current_dir().ok()?.file_name().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "SeaMaestro".to_owned());

    let rels: Vec<(usize, Vec<String>, bool)> = groups
        .iter()
        .enumerate()
        .map(|(idx, g)| {
            let rel = g.dir.strip_prefix(common_base).unwrap_or(&g.dir);
            let mut comps: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect();
            let is_root = comps.is_empty();
            if is_root {
                comps.push(root_name.clone());
            }
            (idx, comps, is_root)
        })
        .collect();

    let common_len = {
        let mut bound = usize::MAX;
        for (_, comps, _) in &rels {
            bound = bound.min(comps.len().saturating_sub(1));
        }
        let mut cl = 0usize;
        'outer: while cl < bound {
            let c = &rels[0].1[cl];
            for (_, comps, _) in &rels[1..] {
                if &comps[cl] != c {
                    break 'outer;
                }
            }
            cl += 1;
        }
        cl
    };

    let mut children: HashMap<Vec<String>, HashSet<String>> = HashMap::new();
    for (_, comps, _) in &rels {
        let path_len = comps.len().saturating_sub(1);
        let path = &comps[common_len..path_len];
        let leaf = comps.last().cloned().unwrap_or_default();
        for i in 0..path.len() {
            let node: Vec<String> = path[..=i].to_vec();
            let next = if i + 1 < path.len() { path[i + 1].clone() } else { leaf.clone() };
            children.entry(node).or_default().insert(next);
        }
    }

    let mut plans = Vec::with_capacity(rels.len());
    for (idx, comps, is_root) in &rels {
        let path_len = comps.len().saturating_sub(1);
        let path = &comps[common_len..path_len];
        let leaf = comps.last().cloned().unwrap_or_default();
        let mut dir_parts: Vec<String> = Vec::new();
        let mut name_parts: Vec<String> = Vec::new();
        for i in 0..path.len() {
            let node: Vec<String> = path[..=i].to_vec();
            let count = children.get(&node).map(|s| s.len()).unwrap_or(0);
            if count > 1 {
                name_parts.push(path[i].clone());
                dir_parts.push(cap_name_parts(&name_parts));
                name_parts.clear();
            } else {
                name_parts.push(path[i].clone());
            }
        }
        let mut full = path.to_vec();
        full.push(leaf.clone());
        let leaf_branches = children.get(&full).map(|s| s.len()).unwrap_or(0) > 1;
        if leaf_branches {
            name_parts.push(leaf.clone());
            dir_parts.push(cap_name_parts(&name_parts));
            name_parts.clear();
            name_parts.push(leaf.clone());
        } else {
            name_parts.push(leaf.clone());
        }

        if dir_parts.is_empty() {
            if !is_root {
                name_parts.insert(0, root_name.clone());
            }
        } else {
            dir_parts[0] = format!("{}_{}", root_name, dir_parts[0]);
        }

        let name = cap_name_parts(&name_parts);
        let dir = dir_parts.iter().fold(out_dir.to_path_buf(), |acc, d| acc.join(d));
        plans.push((*idx, dir, name));
    }
    plans
}

pub(crate) fn effective_threads(threads: usize) -> usize {
    if threads == 0 {
        return 0;
    }
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let cap = cpus.saturating_mul(2).clamp(1, 64);
    threads.min(cap)
}

#[cfg(windows)]
fn process_cpu_mask() -> Option<usize> {
    process_cpu_masks().map(|(allowed, _)| allowed)
}

#[cfg(windows)]
fn process_cpu_masks() -> Option<(usize, usize)> {
    extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn GetProcessAffinityMask(process: *mut std::ffi::c_void, allowed: *mut usize, system: *mut usize) -> i32;
    }
    let (mut allowed, mut system) = (0, 0);
    let ok = unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut allowed, &mut system) };
    let mask = allowed & system;
    (ok != 0 && mask != 0).then_some((mask, system))
}

#[cfg(windows)]
fn merge_physical_cores(allowed: usize) -> Option<usize> {
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct ProcessorInfo {
        mask: usize,
        relationship: i32,
        details: [u64; 2],
    }
    extern "system" {
        fn GetLogicalProcessorInformation(buffer: *mut ProcessorInfo, length: *mut u32) -> i32;
    }
    let mut records = vec![ProcessorInfo::default(); 512];
    let mut bytes = std::mem::size_of_val(records.as_slice()) as u32;
    let stride = std::mem::size_of::<ProcessorInfo>();
    if unsafe { GetLogicalProcessorInformation(records.as_mut_ptr(), &mut bytes) } == 0
        || !(bytes as usize).is_multiple_of(stride)
    {
        return None;
    }
    let cores = records.get(..bytes as usize / stride)?.iter()
        .filter(|r| r.relationship == 0 && r.mask & allowed != 0).count();
    (cores > 0).then_some(cores)
}

fn merge_auto_workers(logical: usize, physical: Option<usize>) -> usize {
    logical.min(physical.unwrap_or(logical)).clamp(1, 64)
}

fn merge_chunk_workers(slice_len: usize, config: &Config) -> usize {
    let limit = if config.cut {
        1
    } else if config.threads != 0 {
        effective_threads(config.threads)
    } else {
        let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        #[cfg(windows)]
        let (cpus, physical) = {
            let mask = process_cpu_mask().unwrap_or(usize::MAX);
            (cpus.min(mask.count_ones() as usize), merge_physical_cores(mask))
        };
        #[cfg(not(windows))]
        let physical = None;
        merge_auto_workers(cpus, physical)
    };
    let workers = limit.min(slice_len).max(1);
    if config.profile { eprintln!("  merge_workers={workers}"); }
    workers
}

struct PlannedMergeGroup<'a> {
    out_file: PathBuf,
    out_name: String,
    ordered: Vec<&'a InputEntry>,
}

struct FlatMergeItem<'a> {
    group_idx: usize,
    is_first_in_group: bool,
    is_last_in_group: bool,
    entry: &'a InputEntry,
}

struct ActiveMergeSink {
    out_file: PathBuf,
    // Keep `sink` before `guard` so `sink` closes its file handle before `guard` removes the temp file.
    sink: Option<crate::pdf::PdfSink<std::io::BufWriter<fs::File>>>,
    guard: Option<TempFileGuard>,
    written: usize,
    failed: bool,
}

fn expected_pages(config: &Config, first: &Path, collected: usize) -> usize {
    if config.missing_pages.is_empty() { return collected; }
    let dir = first.parent().unwrap_or(Path::new("."));
    collected + config.missing_pages.get(&normalized_path_key(dir)).copied().unwrap_or(0)
}

fn merge_output_path(path: &Path, written: usize, total: usize) -> PathBuf {
    if written == total {
        return path.to_owned();
    }
    let suffix = format!("_INCOMPLETE_{written}-of-{total}.pdf");
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut remaining = 230usize.saturating_sub(suffix.len());
    let prefix: String = stem.chars().take_while(|c| {
        if c.len_utf16() > remaining { return false; }
        remaining -= c.len_utf16();
        true
    }).collect();
    path.with_file_name(format!("{prefix}{suffix}"))
}

fn report_partial_pdf(path: &Path, written: usize, total: usize) {
    if written < total {
        note_partial_output(path, format!("{} — {} {written}/{total}", path.display(), msg().incomplete_pdf));
    }
}

#[derive(Default)]
struct PublishedPdfs {
    documents: usize,
    pages: usize,
    failed: bool,
}

#[allow(clippy::too_many_arguments)]
fn merge_groups_to_pdfs(
    planned_groups: &[PlannedMergeGroup<'_>],
    config: &Config,
    pb: &Option<ProgressBar>,
    progress: &AtomicUsize,
    stat_in: &AtomicU64,
    stat_out: &AtomicU64,
    total: usize,
    error_list: &mut Vec<(String, String)>,
) -> PublishedPdfs {
    let m = msg();
    let mut flat: Vec<FlatMergeItem<'_>> = Vec::new();
    for (g_idx, grp) in planned_groups.iter().enumerate() {
        let len = grp.ordered.len();
        for (p_idx, entry) in grp.ordered.iter().enumerate() {
            flat.push(FlatMergeItem {
                group_idx: g_idx,
                is_first_in_group: p_idx == 0,
                is_last_in_group: p_idx + 1 == len,
                entry,
            });
        }
    }
    let total_flat = flat.len();
    if total_flat == 0 {
        return PublishedPdfs::default();
    }

    let workers = merge_chunk_workers(total_flat, config);
    set_avif_threads(total_flat, workers);
    let estimates: Vec<u64> = flat
        .iter()
        .map(|item| estimate_merge_item_bytes(&item.entry.file))
        .collect();
    let window = MergeWindow::new(estimates, workers);
    let window = &window;
    let flat_ref = &flat;
    let mut active: Option<ActiveMergeSink> = None;
    let mut saved = PublishedPdfs::default();

    let print_order = Mutex::new(());
    let run_worker_item = |flat_idx: usize| -> (PdfTaskResult, u64) {
        let item = &flat_ref[flat_idx];
        let entry = item.entry;
        let out_name = planned_groups[item.group_idx].out_name.as_str();
        let name = entry.file.file_name().unwrap_or_default().to_string_lossy();
        let in_size = fs::metadata(fs_path(&entry.file)).map(|mt| mt.len()).unwrap_or(1);
        #[cfg(feature = "bg")]
        let frame = cut_frame_config(config, pb, flat_idx);
        #[cfg(feature = "bg")]
        let config = frame.as_ref().unwrap_or(config);
        let res = run_safely(|| process_one_to_pdf(entry, config))
            .map_err(|e| format!("{:#}", e));

        let printing = print_order.lock().unwrap_or_else(|e| e.into_inner());
        let current = progress.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some(ref pb) = pb {
            pb.inc(1);
        }

        match &res {
            Ok((page, note)) => {
                let out_size = page.size_hint() as u64;
                let pct = (out_size as f64 / in_size as f64) * 100.0;
                let change_pct =
                    ((in_size as f64 - out_size as f64) / in_size as f64 * 100.0).abs();
                let diff_str = if out_size < in_size {
                    (if config.cut { "-{}, -{:.0}%" } else { m.diff_down })
                        .replacen("{}", &human_size(in_size.saturating_sub(out_size)), 1)
                        .replacen("{:.0}", &format!("{:.0}", change_pct), 1)
                } else {
                    (if config.cut { "+{}, +{:.0}%" } else { m.diff_up })
                        .replacen("{}", &human_size(out_size.saturating_sub(in_size)), 1)
                        .replacen("{:.0}", &format!("{:.0}", change_pct), 1)
                };
                let line = fill_braces(
                    m.file_line,
                    &[
                        current.to_string(),
                        total.to_string(),
                        short_name(&name, 28).to_string(),
                        short_name(out_name, 28).to_string(),
                        human_size(in_size).to_string(),
                        human_size(out_size).to_string(),
                        diff_str.to_string(),
                        file_remark(&entry.file, pct, config),
                    ],
                );
                match pb {
                    Some(pb) => pb.println(line),
                    None => eprintln!("{}", line),
                }
                if let Some(note) = note {
                    let text = msg()
                        .note_upscale
                        .replacen("{}", &note.w0.to_string(), 1)
                        .replacen("{}", &note.h0.to_string(), 1)
                        .replacen("{}", &note.tw.to_string(), 1)
                        .replacen("{}", &note.th.to_string(), 1);
                    let line = format!("  {}  {}", name, text);
                    match pb {
                        Some(pb) => pb.println(line),
                        None => eprintln!("{}", line),
                    }
                }
                stat_in.fetch_add(in_size, Ordering::Relaxed);
            }
            Err(_) => {
                let line = m
                    .file_error
                    .replacen("{}", &current.to_string(), 1)
                    .replacen("{}", &total.to_string(), 1)
                    .replacen("{}", &short_name(&name, 28), 1);
                match pb {
                    Some(pb) => pb.println(line),
                    None => eprintln!("{}", line),
                }
            }
        }

        drop(printing);
        let page_bytes = res.as_ref().map_or(0, |(p, _)| p.size_hint() as u64);
        (res, page_bytes)
    };
    let run_worker_item = &run_worker_item;

    let mut consume_item = |flat_idx: usize, res: PdfTaskResult| {
        let item = &flat_ref[flat_idx];
        if item.is_first_in_group {
            let out_file = planned_groups[item.group_idx].out_file.clone();
            let opened: Result<(TempFileGuard, crate::pdf::PdfSink<std::io::BufWriter<fs::File>>)> =
                match create_exclusive_temp_near(&out_file) {
                    Ok((guard, file)) => match crate::pdf::PdfSink::from_file(file) {
                        Ok(sink) => Ok((guard, sink)),
                        Err(e) => {
                            drop(guard);
                            Err(e)
                        }
                    },
                    Err(e) => Err(e.into()),
                };
            active = Some(match opened {
                Ok((guard, sink)) => ActiveMergeSink {
                    out_file,
                    sink: Some(sink),
                    guard: Some(guard),
                    written: 0,
                    failed: false,
                },
                Err(e) => {
                    eprintln!("  {:#}", e);
                    saved.failed = true;
                    ActiveMergeSink {
                        out_file,
                        sink: None,
                        guard: None,
                        written: 0,
                        failed: true,
                    }
                }
            });
        }

        match res {
            Ok((page, _)) => {
                if let Some(ref mut act) = active {
                    if !act.failed {
                        if let Some(ref mut sink) = act.sink {
                            match sink.write_page(&page, act.written) {
                                Ok(_) => act.written += 1,
                                Err(e) => {
                                    act.sink.take();
                                    act.guard.take();
                                    eprintln!("  {:#}", e);
                                    saved.failed = true;
                                    act.failed = true;
                                }
                            }
                        }
                    }
                }
                drop(page);
            }
            Err(e) => {
                saved.failed = true;
                let name = item.entry.file.file_name().unwrap_or_default().to_string_lossy();
                let line = format!("  MAYDAY! {} — {}", name, e);
                if let Some(pb) = pb {
                    pb.println(line);
                } else {
                    eprintln!("{}", line);
                }
                error_list.push((name.to_string(), e));
            }
        }

        if item.is_last_in_group {
            if let Some(mut act) = active.take() {
                if !act.failed {
                    if act.written > 0 {
                        if let Some(mut sink) = act.sink.take() {
                            match sink.finish(act.written) {
                                Ok(size) => {
                                    drop(sink);
                                    if let Some(mut guard) = act.guard.take() {
                                        let pages = &planned_groups[item.group_idx].ordered;
                                        let expected = expected_pages(config, &pages[0].file, pages.len());
                                        let dest = merge_output_path(&act.out_file, act.written, expected);
                                        match publish_temp_no_replace(guard.path(), &dest, 0) {
                                            Ok(published) => {
                                                guard.disarm();
                                                report_partial_pdf(&published, act.written, expected);
                                                saved.documents += 1;
                                                saved.pages += act.written;
                                                stat_out.fetch_add(size, Ordering::Relaxed);
                                            }
                                            Err(e) => {
                                                drop(guard);
                                                eprintln!("  {:#}", e);
                                                saved.failed = true;
                                            }
                                        }
                                    }
                                }
                                Err(e) => {
                                    drop(sink);
                                    act.guard.take();
                                    eprintln!("  {:#}", e);
                                    saved.failed = true;
                                }
                            }
                        }
                    } else {
                        act.sink.take();
                        act.guard.take();
                    }
                }
            }
        }
    };

    let (tx, rx) = std::sync::mpsc::channel::<(usize, PdfTaskResult, u64)>();

    std::thread::scope(|s| {
        let mut spawned = 0usize;
        for _ in 0..workers {
            let tx = tx.clone();
            let spawn_res = std::thread::Builder::new().spawn_scoped(s, move || {
                while let Some((flat_idx, reserved)) = window.claim() {
                    let (res, page_bytes) = run_worker_item(flat_idx);
                    window.settle(reserved, page_bytes);
                    let _ = tx.send((flat_idx, res, page_bytes));
                }
            });
            if spawn_res.is_ok() {
                spawned += 1;
            } else {
                break;
            }
        }
        drop(tx);

        if spawned == 0 {
            while let Some((flat_idx, reserved)) = window.claim() {
                let (res, page_bytes) = run_worker_item(flat_idx);
                window.settle(reserved, page_bytes);
                consume_item(flat_idx, res);
                window.mark_written(flat_idx + 1, page_bytes);
            }
        } else {
            // Stream completed pages into PdfSink in exact order on the main thread
            // as soon as `next_idx` becomes ready, freeing each page immediately.
            let mut pending: std::collections::BTreeMap<usize, (PdfTaskResult, u64)> =
                std::collections::BTreeMap::new();
            let mut next_idx = 0usize;
            for (flat_idx, res, page_bytes) in rx {
                pending.insert(flat_idx, (res, page_bytes));
                while let Some((res, freed_bytes)) = pending.remove(&next_idx) {
                    consume_item(next_idx, res);
                    next_idx += 1;
                    window.mark_written(next_idx, freed_bytes);
                }
            }
        }
    });

    saved
}

fn resolve_merge_out_dir(
    root: &Path,
    root_entries: &[&InputEntry],
    relocate_dir: Option<&Path>,
    base_to_unique: &mut HashMap<String, PathBuf>,
    used_out_dirs: &mut HashSet<String>,
) -> Result<PathBuf> {
    let any_removable = is_on_removable_drive(root);
    let is_loose = root_entries.iter().all(|e| e.direct_file);
    let logical_base = if any_removable {
        match relocate_dir {
            Some(dest) => dest.to_owned(),
            None => desktop::removable_dir()?,
        }.join("SeaMaestroMerged")
    } else if is_loose {
        root.join("SeaMaestroMerged")
    } else {
        root.parent().unwrap_or(root).join("SeaMaestroMerged")
    };
    let base_key = normalized_path_key(&logical_base);
    if let Some(existing) = base_to_unique.get(&base_key) {
        return Ok(existing.clone());
    }
    let target_base = match relocate_dir {
        Some(dest) => dest.join("SeaMaestroMerged"),
        None => logical_base,
    };
    let chosen = unique_output_dir_reserved(&target_base, used_out_dirs)?;
    base_to_unique.insert(base_key, chosen.clone());
    Ok(chosen)
}

fn process_merge_with_dirs(
    entries: &[InputEntry],
    config: &Config,
    used_out_dirs: &mut HashSet<String>,
) {
    let total = entries.len();
    if total == 0 { captain_log(0); return; }

    if let Some(max_bytes) = config.max_bytes {
        process_merge_with_max(entries, config, max_bytes);
        return;
    }

    let start = std::time::Instant::now();
    let mut by_root: std::collections::BTreeMap<PathBuf, Vec<&InputEntry>> = std::collections::BTreeMap::new();
    for e in entries {
        by_root.entry(e.root.clone()).or_default().push(e);
    }

    let global_out_dir = config.output.as_ref().map(PathBuf::from);
    if let Some(out) = &global_out_dir {
        if let Err(e) = fs::create_dir_all(fs_path(out)) {
            eprintln!("  {}", msg().err_mkdir.replacen("{}", &out.display().to_string(), 1));
            eprintln!("  {:#}", e);
            HAD_ERRORS.store(true, Ordering::Relaxed);
            return;
        }
    }

    captain_log(total);

    let progress = AtomicUsize::new(0);
    let stat_in = AtomicU64::new(0);
    let stat_out = AtomicU64::new(0);
    let mut error_list: Vec<(String, String)> = Vec::new();

    let mut base_to_unique: HashMap<String, PathBuf> = HashMap::new();
    let mut used_pdf_paths: HashSet<String> = HashSet::new();
    let suffix = build_suffix(config);
    let mut planned_groups: Vec<PlannedMergeGroup<'_>> = Vec::new();

    for (root, root_entries) in &by_root {
        let out_dir = match resolve_merge_out_dir(
            root,
            root_entries,
            global_out_dir.as_deref(),
            &mut base_to_unique,
            used_out_dirs,
        ) {
            Ok(dir) => dir,
            Err(err) => {
                eprintln!("  {} {:#}", msg().mayday_captain, err);
                HAD_ERRORS.store(true, Ordering::Relaxed);
                continue;
            }
        };
        if let Err(e) = fs::create_dir_all(fs_path(&out_dir)) {
            eprintln!("  {}", msg().err_mkdir.replacen("{}", &out_dir.display().to_string(), 1));
            eprintln!("  {:#}", e);
            HAD_ERRORS.store(true, Ordering::Relaxed);
            continue;
        }

        let groups = group_by_parent(root_entries);
        let common_base = root.clone();
        let plans = merge_path_plans(&groups, &common_base, &out_dir);

        for (idx, dir, name) in &plans {
            if let Err(e) = fs::create_dir_all(fs_path(dir)) {
                eprintln!("  {}", msg().err_mkdir.replacen("{}", &dir.display().to_string(), 1));
                eprintln!("  {:#}", e);
                HAD_ERRORS.store(true, Ordering::Relaxed);
                continue;
            }
            let out_file = unique_merge_pdf_reserved(dir, name, &suffix, &mut used_pdf_paths);
            let out_name = out_file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let mut ordered: Vec<&InputEntry> = groups[*idx].files.to_vec();
            ordered.sort_by_key(|a| path_key(&a.file));
            if !ordered.is_empty() {
                planned_groups.push(PlannedMergeGroup {
                    out_file,
                    out_name,
                    ordered,
                });
            }
        }
    }

    let pb = make_progress_bar(total, config.cut);
    if let Some(bar) = pb.as_ref().filter(|_| !config.cut) {
        bar.set_message(msg().progress_pdf);
    }

    let published = merge_groups_to_pdfs(
        &planned_groups,
        config,
        &pb,
        &progress,
        &stat_in,
        &stat_out,
        total,
        &mut error_list,
    );
    if published.failed {
        HAD_ERRORS.store(true, Ordering::Relaxed);
    }

    if let Some(pb) = pb {
        pb.finish_and_clear();
    }

    let m = msg();
    let in_total = stat_in.load(Ordering::Relaxed);
    let out_total = stat_out.load(Ordering::Relaxed);

    let summary = console_text::pdf_result(config.lang, published.documents, published.pages);
    voyage_summary(Voyage::Saved(summary), start.elapsed(), error_list.len(), Some((in_total, out_total)));

    let mut printed_dirs = HashSet::new();
    for unique in base_to_unique.values() {
        if printed_dirs.insert(unique.clone()) {
            eprintln!("  {}", m.output_label.replacen("{}", &output_location(unique), 1));
        }
    }
    if printed_dirs.is_empty() {
        if let Some(out) = &global_out_dir {
            eprintln!("  {}", m.output_label.replacen("{}", &output_location(out), 1));
        }
    }

    finish_voyage(config.cut, error_list.is_empty(), out_total < in_total);
    if !error_list.is_empty() {
        HAD_ERRORS.store(true, Ordering::Relaxed);
    }
}

fn process_one_to_pdf_path(path: &Path, config: &Config) -> Result<(crate::pdf::PdfPage, Option<UpscaleNote>)> {
    process_one_to_pdf_path_with_cache(path, config, None, None)
}

type MergeStage4Cache = Stage4Cache<'static, (usize, usize)>;

fn process_one_to_pdf_path_with_cache(
    path: &Path,
    config: &Config,
    cache_insert: Option<(&MergeStage4Cache, (usize, usize))>,
    evictor: Option<&dyn MemEvictor>,
) -> Result<(crate::pdf::PdfPage, Option<UpscaleNote>)> {
    let (raw, file_permit) = read_input_with_evict(path, evictor)?;

    if let Some(page) = passthrough_jpeg_pdf(&raw, config) {
        return Ok((page, None));
    }

    let PreparedInput { raw, permit: file_permit, svg, page } =
        prepare_input(path, raw, file_permit, Some(config), evictor)?;
    let svg_render = svg
        .as_ref()
        .map(|s| parsed_svg_dims(s, config));

    if let Some(page) = page {
        return Ok((page, None));
    }

    let (mut decoded, upscale) = run_pipeline_owned_with_evict(
        raw,
        config,
        path,
        svg,
        svg_render,
        file_permit,
        evictor,
    )?;
    let page = crate::pdf::make_page(&decoded.img, config, decoded.icc.as_deref())?;
    if let Some((cache, key)) = cache_insert {
        decoded.exif = None;
        cache.try_insert_decoded(key, decoded);
    } else {
        decoded.release_permit();
        drop(decoded);
    }
    Ok((page, upscale))
}

fn encode_pdf_page_from_cache(
    file_cfg: &Config,
    prev_upscale: Option<UpscaleNote>,
    cache: &Stage4Cache<'static, (usize, usize)>,
    key: (usize, usize),
) -> Result<Option<(crate::pdf::PdfPage, Option<UpscaleNote>)>> {
    let Some((w, h)) = cache.dims(&key) else {
        return Ok(None);
    };
    let encode_need = encode_need_for(w, h, ImageFormat::Pdf);
    let budget = mem_budget();
    if !budget.acquire_with_evict(encode_need, || cache.cache_gen(), || cache.evict_one()) {
        return Err(mem_too_large_err(encode_need, budget.total()));
    }
    let encode_permit = MemPermit {
        budget,
        need: encode_need,
    };
    let Some(borrow) = cache.get_borrow(&key) else {
        drop(encode_permit);
        return Ok(None);
    };
    let page = crate::pdf::make_page(&borrow.decoded().img, file_cfg, borrow.decoded().icc.as_deref())?;
    drop(borrow);
    drop(encode_permit);
    Ok(Some((page, prev_upscale)))
}

fn process_one_to_pdf(entry: &InputEntry, config: &Config) -> Result<(crate::pdf::PdfPage, Option<UpscaleNote>)> {
    process_one_to_pdf_path(&entry.file, config)
}

#[cfg(test)]
fn unique_merge_pdf(out_dir: &Path, rel: &str, config: &Config) -> PathBuf {
    let suffix = build_suffix(config);
    let mut used = HashSet::new();
    unique_merge_pdf_reserved(out_dir, rel, &suffix, &mut used)
}

// ── --max Merge engine ────────────────────────────────────────

struct MergeGroupSpec {
    rel_name: String,
    final_path: PathBuf,
    display_name: String,
    ordered_files: Vec<PathBuf>,
}

#[derive(Clone)]
struct StagedPdfPage {
    input_path: PathBuf,
    in_bytes: u64,
    out_bytes: u64,
    width: u32,
    height: u32,
    page_w: f64,
    page_h: f64,
    gray: bool,
    dct: bool,
    stream_offset: Option<u64>,
    stream_len: Option<usize>,
    icc_stream: Option<(u64, usize)>,
    prev_pdf_path: PathBuf,
    current_quality: u8,
    can_adjust_quality: bool,
    can_resize: bool,
    is_vector_pdf: bool,
    upscale_note: Option<UpscaleNote>,
    applied_cap: Option<u32>,
}

impl StagedPdfPage {
    fn read_raster(
        &self, cache: &mut HashMap<PathBuf, fs::File>, offset: u64, len: usize,
    ) -> Result<crate::pdf::PdfPage> {
        let icc = self.icc_stream.map(|(pos, size)| {
            read_pdf_stream(cache, &self.prev_pdf_path, pos, size)
        }).transpose()?;
        Ok(crate::pdf::PdfPage::Raster {
            width: self.width,
            height: self.height,
            page_w: self.page_w,
            page_h: self.page_h,
            gray: self.gray,
            dct: self.dct,
            icc,
            data: read_pdf_stream(cache, &self.prev_pdf_path, offset, len)?,
        })
    }

    fn long_side(&self) -> u32 {
        self.width.max(self.height)
    }
}

#[derive(Clone)]
enum MergePageOutcome {
    Ok(StagedPdfPage),
    Err(String),
}

#[derive(Clone)]
struct StagedPdfGroup {
    rel_name: String,
    final_path: PathBuf,
    display_name: String,
    staged_pdf_path: Option<PathBuf>,
    pdf_bytes: u64,
    pages: Vec<MergePageOutcome>,
}

#[derive(Clone)]
struct MergeCandidateSet {
    groups: Vec<StagedPdfGroup>,
    out_total: u64,
    applied_quality: Option<u8>,
    applied_cap: Option<u32>,
    reencode_failed_pages: HashSet<(usize, usize)>,
    reencode_failed_groups: HashSet<usize>,
}

impl MergeCandidateSet {
    fn reencode_errors(&self) -> usize {
        self.reencode_failed_pages.len() + self.reencode_failed_groups.len()
    }
}

struct MaxMergeResult {
    groups: Vec<StagedPdfGroup>,
    #[cfg_attr(not(test), allow(dead_code))]
    ok_pages: usize,
    ok_pdfs: usize,
    error_list: Vec<(String, String)>,
    finalize_errors: Vec<(String, String)>,
    reencode_errors: usize,
    in_total: u64,
    out_total: u64,
    max_bytes: u64,
    limit_met: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    passes: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    stage4_cache_hits: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    reused_pdfs: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    reused_pages: usize,
    applied_quality: Option<u8>,
    applied_cap: Option<u32>,
}

fn unique_merge_pdf_reserved(
    out_dir: &Path,
    rel: &str,
    suffix: &str,
    used: &mut HashSet<String>,
) -> PathBuf {
    let collides = |p: &Path| fs_path(p).exists() || used.contains(&normalized_path_key(p));
    let base = out_dir.join(format!("{}_Merged{}.pdf", rel, suffix));
    if !collides(&base) {
        used.insert(normalized_path_key(&base));
        return base;
    }
    let (y, mo, d, h, mi, s) = local_now();
    let stamp = format!("{:04}-{:02}-{:02}_{:02}{:02}{:02}", y, mo, d, h, mi, s);
    let mut candidate = out_dir.join(format!("{}_Merged{}_{}.pdf", rel, suffix, stamp));
    let mut guard = 0u32;
    while collides(&candidate) {
        if guard < 100 {
            candidate = out_dir.join(format!(
                "{}_Merged{}_{}_{}.pdf",
                rel,
                suffix,
                stamp,
                fastrand::u32(100..999)
            ));
        } else {
            candidate = out_dir.join(format!(
                "{}_Merged{}_{}_{:08x}{:08x}.pdf",
                rel,
                suffix,
                stamp,
                fastrand::u32(..),
                guard
            ));
        }
        guard += 1;
    }
    used.insert(normalized_path_key(&candidate));
    candidate
}

type PlannedMergeGroups = (Vec<MergeGroupSpec>, Option<PathBuf>, HashMap<String, PathBuf>);

fn plan_merge_groups(
    entries: &[InputEntry],
    config: &Config,
) -> Result<PlannedMergeGroups> {
    let mut by_root: std::collections::BTreeMap<PathBuf, Vec<&InputEntry>> =
        std::collections::BTreeMap::new();
    for e in entries {
        by_root.entry(e.root.clone()).or_default().push(e);
    }

    let global_out_dir = config.output.as_ref().map(PathBuf::from);
    let mut base_to_unique: HashMap<String, PathBuf> = HashMap::new();
    let mut used_out_dirs: HashSet<String> = HashSet::new();
    let mut used_pdf_paths: HashSet<String> = HashSet::new();
    let mut specs: Vec<MergeGroupSpec> = Vec::new();

    for (root, root_entries) in &by_root {
        let out_dir = resolve_merge_out_dir(
            root,
            root_entries,
            global_out_dir.as_deref(),
            &mut base_to_unique,
            &mut used_out_dirs,
        )?;

        let groups = group_by_parent(root_entries);
        let plans = merge_path_plans(&groups, root, &out_dir);

        let base_suffix = build_suffix(config);
        for (idx, dir, name) in plans {
            let final_path = unique_merge_pdf_reserved(&dir, &name, &base_suffix, &mut used_pdf_paths);
            let display_name = final_path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let mut ordered: Vec<PathBuf> = groups[idx].files.iter().map(|e| e.file.clone()).collect();
            ordered.sort_by_key(|p| path_key(p));
            specs.push(MergeGroupSpec {
                rel_name: name,
                final_path,
                display_name,
                ordered_files: ordered,
            });
        }
    }

    Ok((specs, global_out_dir, base_to_unique))
}

fn staged_merge_pdf_path(staging_dir: &Path, pass_id: usize, group_idx: usize) -> PathBuf {
    staging_dir.join(format!("m_p{}_g{}.pdf", pass_id, group_idx))
}

#[allow(clippy::too_many_arguments)]
fn page_meta_from_written(
    input_path: &Path,
    in_bytes: u64,
    page: &crate::pdf::PdfPage,
    wp: crate::pdf::WrittenPage,
    pdf_path: &Path,
    config: &Config,
    upscale: Option<UpscaleNote>,
    applied_cap: Option<u32>,
) -> StagedPdfPage {
    match page {
        crate::pdf::PdfPage::Raster {
            width,
            height,
            page_w,
            page_h,
            gray,
            dct,
            data,
            ..
        } => StagedPdfPage {
            input_path: input_path.to_path_buf(),
            in_bytes,
            out_bytes: data.len() as u64,
            width: *width,
            height: *height,
            page_w: *page_w,
            page_h: *page_h,
            gray: *gray,
            dct: *dct,
            stream_offset: wp.raster_stream.map(|(o, _)| o),
            stream_len: wp.raster_stream.map(|(_, l)| l),
            icc_stream: wp.icc_stream,
            prev_pdf_path: pdf_path.to_path_buf(),
            current_quality: config.quality,
            can_adjust_quality: max_size::quality_adjustment_allowed(config, false),
            can_resize: true,
            is_vector_pdf: false,
            upscale_note: upscale,
            applied_cap,
        },
        crate::pdf::PdfPage::Vector(vp) => StagedPdfPage {
            input_path: input_path.to_path_buf(),
            in_bytes,
            out_bytes: wp.bytes_written,
            width: vp.width,
            height: vp.height,
            page_w: vp.page_w,
            page_h: vp.page_h,
            gray: false,
            dct: false,
            stream_offset: None,
            stream_len: None,
            icc_stream: None,
            prev_pdf_path: pdf_path.to_path_buf(),
            current_quality: config.quality,
            can_adjust_quality: false,
            can_resize: false,
            is_vector_pdf: true,
            upscale_note: None,
            applied_cap: None,
        },
    }
}

fn read_pdf_stream(
    cache: &mut HashMap<PathBuf, fs::File>,
    path: &Path,
    offset: u64,
    len: usize,
) -> Result<Vec<u8>> {
    use std::io::Seek;
    let file = match cache.entry(path.to_path_buf()) {
        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
        std::collections::hash_map::Entry::Vacant(e) => {
            let f = fs::File::open(fs_path(path))?;
            e.insert(f)
        }
    };
    file.seek(std::io::SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

struct FlatStagedBuildItem {
    group_idx: usize,
    page_idx: usize,
    is_first_in_group: bool,
    is_last_in_group: bool,
}

struct ActiveStagedBuild {
    staged_pdf: PathBuf,
    // Keep `sink` before `guard` so `sink` closes its file handle before `guard` deletes on error.
    sink: Option<crate::pdf::PdfSink<std::io::BufWriter<fs::File>>>,
    guard: Option<TempFileGuard>,
    pages_out: Vec<MergePageOutcome>,
    written: usize,
    failed: Option<String>,
}

fn fail_all_staged_group(spec: &MergeGroupSpec, err: String) -> StagedPdfGroup {
    StagedPdfGroup {
        rel_name: spec.rel_name.clone(),
        final_path: spec.final_path.clone(),
        display_name: spec.display_name.clone(),
        staged_pdf_path: None,
        pdf_bytes: 0,
        pages: spec
            .ordered_files
            .iter()
            .map(|_| MergePageOutcome::Err(err.clone()))
            .collect(),
    }
}

fn build_staged_merge_groups(
    specs: &[MergeGroupSpec],
    staging_dir: &Path,
    config: &Config,
    pb: &Option<ProgressBar>,
    stage4_cache: Option<&Stage4Cache<'static, (usize, usize)>>,
) -> Vec<StagedPdfGroup> {
    let mut groups_out: Vec<Option<StagedPdfGroup>> = vec![None; specs.len()];
    let mut flat: Vec<FlatStagedBuildItem> = Vec::new();
    for (g_idx, spec) in specs.iter().enumerate() {
        let len = spec.ordered_files.len();
        if len == 0 {
            groups_out[g_idx] = Some(StagedPdfGroup {
                rel_name: spec.rel_name.clone(),
                final_path: spec.final_path.clone(),
                display_name: spec.display_name.clone(),
                staged_pdf_path: None,
                pdf_bytes: 0,
                pages: Vec::new(),
            });
            continue;
        }
        for p_idx in 0..len {
            flat.push(FlatStagedBuildItem {
                group_idx: g_idx,
                page_idx: p_idx,
                is_first_in_group: p_idx == 0,
                is_last_in_group: p_idx + 1 == len,
            });
        }
    }

    let total_flat = flat.len();
    if total_flat == 0 {
        return groups_out.into_iter().map(Option::unwrap).collect();
    }

    let workers = merge_chunk_workers(total_flat, config);
    set_avif_threads(total_flat, workers);
    let estimates: Vec<u64> = flat
        .iter()
        .map(|item| estimate_merge_item_bytes(&specs[item.group_idx].ordered_files[item.page_idx]))
        .collect();
    let window = MergeWindow::new(estimates, workers);
    let window = &window;
    let flat_ref = &flat;
    let mut active: Option<ActiveStagedBuild> = None;

    let run_worker_item = |flat_idx: usize| -> (u64, PdfTaskResult, u64) {
        let item = &flat_ref[flat_idx];
        let path = &specs[item.group_idx].ordered_files[item.page_idx];
        let in_size = fs::metadata(fs_path(path)).map(|m| m.len()).unwrap_or(0);
        let key = (item.group_idx, item.page_idx);
        let res = run_safely(|| {
            process_one_to_pdf_path_with_cache(
                path,
                config,
                stage4_cache.map(|c| (c, key)),
                stage4_cache.map(|c| c as &dyn MemEvictor),
            )
        })
        .map_err(|e| format!("{:#}", e));
        if let Some(ref pb) = pb {
            pb.inc(1);
        }
        let page_bytes = res.as_ref().map_or(0, |(p, _)| p.size_hint() as u64);
        (in_size, res, page_bytes)
    };
    let run_worker_item = &run_worker_item;

    let mut consume_item = |flat_idx: usize, in_size: u64, res: PdfTaskResult| {
        let item = &flat_ref[flat_idx];
        let spec = &specs[item.group_idx];

        if item.is_first_in_group {
            let staged_pdf = staged_merge_pdf_path(staging_dir, 0, item.group_idx);
            let staged_fs = fs_path(&staged_pdf);
            let opened = match crate::pdf::PdfSink::create_exclusive(&staged_fs) {
                Ok(sink) => Ok((sink, TempFileGuard::new(staged_fs))),
                Err(e) => Err(format!("{:#}", e)),
            };
            active = Some(match opened {
                Ok((sink, guard)) => ActiveStagedBuild {
                    staged_pdf,
                    sink: Some(sink),
                    guard: Some(guard),
                    pages_out: Vec::with_capacity(spec.ordered_files.len()),
                    written: 0,
                    failed: None,
                },
                Err(err) => ActiveStagedBuild {
                    staged_pdf,
                    sink: None,
                    guard: None,
                    pages_out: Vec::new(),
                    written: 0,
                    failed: Some(err),
                },
            });
        }

        if let Some(ref mut act) = active {
            if act.failed.is_none() {
                match res {
                    Ok((page, upscale)) => {
                        if let Some(ref mut sink) = act.sink {
                            match sink.write_page(&page, act.written) {
                                Ok(wp) => {
                                    let meta = page_meta_from_written(
                                        &spec.ordered_files[item.page_idx],
                                        in_size,
                                        &page,
                                        wp,
                                        &act.staged_pdf,
                                        config,
                                        upscale,
                                        None,
                                    );
                                    act.pages_out.push(MergePageOutcome::Ok(meta));
                                    act.written += 1;
                                }
                                Err(e) => {
                                    act.sink.take();
                                    act.guard.take();
                                    act.failed = Some(format!("{:#}", e));
                                }
                            }
                        }
                        drop(page);
                    }
                    Err(e) => {
                        act.pages_out.push(MergePageOutcome::Err(e));
                    }
                }
            }
        }

        if item.is_last_in_group {
            if let Some(mut act) = active.take() {
                let built = if let Some(err) = act.failed {
                    fail_all_staged_group(spec, err)
                } else if act.written == 0 {
                    act.sink.take();
                    act.guard.take();
                    StagedPdfGroup {
                        rel_name: spec.rel_name.clone(),
                        final_path: spec.final_path.clone(),
                        display_name: spec.display_name.clone(),
                        staged_pdf_path: None,
                        pdf_bytes: 0,
                        pages: act.pages_out,
                    }
                } else {
                    match act.sink.take().unwrap().finish(act.written) {
                        Ok(pdf_bytes) => {
                            if let Some(ref mut g) = act.guard {
                                g.disarm();
                            }
                            StagedPdfGroup {
                                rel_name: spec.rel_name.clone(),
                                final_path: spec.final_path.clone(),
                                display_name: spec.display_name.clone(),
                                staged_pdf_path: Some(act.staged_pdf),
                                pdf_bytes,
                                pages: act.pages_out,
                            }
                        }
                        Err(e) => {
                            act.guard.take();
                            fail_all_staged_group(spec, format!("{:#}", e))
                        }
                    }
                };
                groups_out[item.group_idx] = Some(built);
            }
        }
    };

    let (tx, rx) = std::sync::mpsc::channel::<(usize, u64, PdfTaskResult, u64)>();

    std::thread::scope(|s| {
        let mut spawned = 0usize;
        for _ in 0..workers {
            let tx = tx.clone();
            let spawn_res = std::thread::Builder::new().spawn_scoped(s, move || {
                while let Some((flat_idx, reserved)) = window.claim() {
                    let (in_size, res, page_bytes) = run_worker_item(flat_idx);
                    window.settle(reserved, page_bytes);
                    let _ = tx.send((flat_idx, in_size, res, page_bytes));
                }
            });
            if spawn_res.is_ok() {
                spawned += 1;
            } else {
                break;
            }
        }
        drop(tx);

        if spawned == 0 {
            while let Some((flat_idx, reserved)) = window.claim() {
                let (in_size, res, page_bytes) = run_worker_item(flat_idx);
                window.settle(reserved, page_bytes);
                consume_item(flat_idx, in_size, res);
                window.mark_written(flat_idx + 1, page_bytes);
            }
        } else {
            let mut pending: std::collections::BTreeMap<usize, (u64, PdfTaskResult, u64)> =
                std::collections::BTreeMap::new();
            let mut next_idx = 0usize;
            for (flat_idx, in_size, res, page_bytes) in rx {
                pending.insert(flat_idx, (in_size, res, page_bytes));
                while let Some((in_size, res, freed_bytes)) = pending.remove(&next_idx) {
                    consume_item(next_idx, in_size, res);
                    next_idx += 1;
                    window.mark_written(next_idx, freed_bytes);
                }
            }
        }
    });

    groups_out.into_iter().map(Option::unwrap).collect()
}

type MergePagePlan = Option<(Config, Option<u32>)>;

struct FlatRebuildItem {
    group_idx: usize,
    page_idx: usize,
    is_first_in_group: bool,
    is_last_in_group: bool,
    work: Option<(Config, Option<u32>)>,
}

struct RebuildWorkItem {
    flat_idx: usize,
    group_idx: usize,
    page_idx: usize,
    path: PathBuf,
    cfg: Config,
    cap: Option<u32>,
    prev_upscale: Option<UpscaleNote>,
}

struct ActiveRebuildSink {
    new_pdf: PathBuf,
    // Keep `sink` before `guard` so `sink` closes its file handle before `guard` deletes on error.
    sink: Option<crate::pdf::PdfSink<std::io::BufWriter<fs::File>>>,
    guard: Option<TempFileGuard>,
    new_pages: Vec<MergePageOutcome>,
    written: usize,
    reused_pages: usize,
    local_failed_pages: HashSet<(usize, usize)>,
    err: Option<anyhow::Error>,
}

#[allow(clippy::too_many_arguments)]
fn rebuild_merge_candidate(
    base: &MergeCandidateSet,
    pass_id: usize,
    staging_dir: &Path,
    base_config: &Config,
    group_plans: &[Vec<MergePagePlan>],
    pb: &Option<ProgressBar>,
    stage4_cache: Option<&Stage4Cache<'static, (usize, usize)>>,
) -> (MergeCandidateSet, usize, usize) {
    let mut out_groups: Vec<Option<StagedPdfGroup>> = vec![None; base.groups.len()];
    let mut reused_pdfs = 0usize;
    let mut reused_pages = 0usize;
    let mut reencode_failed_pages = base.reencode_failed_pages.clone();
    let mut reencode_failed_groups = base.reencode_failed_groups.clone();
    let mut flat: Vec<FlatRebuildItem> = Vec::new();
    let mut work: Vec<RebuildWorkItem> = Vec::new();

    for (g_idx, (prev_g, plans)) in base.groups.iter().zip(group_plans.iter()).enumerate() {
        if prev_g.staged_pdf_path.is_none() {
            out_groups[g_idx] = Some(prev_g.clone());
            continue;
        }
        if plans.iter().all(|p| p.is_none()) {
            reused_pdfs += 1;
            reused_pages += prev_g
                .pages
                .iter()
                .filter(|o| matches!(o, MergePageOutcome::Ok(_)))
                .count();
            out_groups[g_idx] = Some(prev_g.clone());
            continue;
        }
        let len = prev_g.pages.len();
        if len == 0 {
            out_groups[g_idx] = Some(prev_g.clone());
            continue;
        }
        for (p_idx, (outcome, plan)) in prev_g.pages.iter().zip(plans.iter()).enumerate() {
            let flat_idx = flat.len();
            let item_work = if let MergePageOutcome::Ok(ref p) = outcome {
                let planned = if let Some((ref fc, cap)) = plan {
                    Some((fc.clone(), *cap))
                } else if p.is_vector_pdf || p.stream_offset.is_none() || p.stream_len.is_none() {
                    Some((base_config.clone(), p.applied_cap))
                } else {
                    None
                };
                if let Some((ref fc, cap)) = planned {
                    work.push(RebuildWorkItem {
                        flat_idx,
                        group_idx: g_idx,
                        page_idx: p_idx,
                        path: p.input_path.clone(),
                        cfg: fc.clone(),
                        cap,
                        prev_upscale: p.upscale_note,
                    });
                }
                planned
            } else {
                None
            };
            flat.push(FlatRebuildItem {
                group_idx: g_idx,
                page_idx: p_idx,
                is_first_in_group: p_idx == 0,
                is_last_in_group: p_idx + 1 == len,
                work: item_work,
            });
        }
    }

    let work_count = work.len() as u64;
    if let Some(ref pb) = pb {
        pb.set_length(work_count.max(1));
        pb.set_position(0);
    }

    if let Some(cache) = stage4_cache {
        let max_encode_need = work
            .iter()
            .filter(|w| w.cap.is_none())
            .filter_map(|w| {
                cache
                    .dims(&(w.group_idx, w.page_idx))
                    .map(|(dw, dh)| encode_need_for(dw, dh, ImageFormat::Pdf))
            })
            .max()
            .unwrap_or(0);
        cache.trim_for_headroom(max_encode_need);
    }

    let group_failed: Vec<AtomicBool> = (0..base.groups.len())
        .map(|_| AtomicBool::new(false))
        .collect();
    let group_failed_ref = &group_failed;
    let mut active: Option<ActiveRebuildSink> = None;
    let mut file_cache: HashMap<PathBuf, fs::File> = HashMap::new();

    let mut apply_flat_item = |item: &FlatRebuildItem,
                               fresh_res: Option<(PdfTaskResult, Config, Option<u32>)>| {
        let prev_g = &base.groups[item.group_idx];

        if item.is_first_in_group {
            let new_pdf = staged_merge_pdf_path(staging_dir, pass_id, item.group_idx);
            let new_fs = fs_path(&new_pdf);
            let opened = match crate::pdf::PdfSink::create_exclusive(&new_fs) {
                Ok(sink) => Ok((sink, TempFileGuard::new(new_fs))),
                Err(e) => Err(e),
            };
            let local_failed_pages: HashSet<(usize, usize)> = reencode_failed_pages
                .iter()
                .copied()
                .filter(|(g, _)| *g == item.group_idx)
                .collect();
            active = Some(match opened {
                Ok((sink, guard)) => ActiveRebuildSink {
                    new_pdf,
                    sink: Some(sink),
                    guard: Some(guard),
                    new_pages: Vec::with_capacity(prev_g.pages.len()),
                    written: 0,
                    reused_pages: 0,
                    local_failed_pages,
                    err: None,
                },
                Err(e) => {
                    group_failed_ref[item.group_idx].store(true, Ordering::Relaxed);
                    ActiveRebuildSink {
                        new_pdf,
                        sink: None,
                        guard: None,
                        new_pages: Vec::new(),
                        written: 0,
                        reused_pages: 0,
                        local_failed_pages,
                        err: Some(e),
                    }
                }
            });
        }

        if let Some(ref mut act) = active {
            if act.err.is_none() {
                match &prev_g.pages[item.page_idx] {
                    MergePageOutcome::Err(e) => {
                        act.new_pages.push(MergePageOutcome::Err(e.clone()));
                    }
                    MergePageOutcome::Ok(prev_p) => {
                        if let Some((res, fc, cap)) = fresh_res {
                            match res {
                                Ok((page, upscale)) => {
                                    let wp = act.sink.as_mut().unwrap().write_page(&page, act.written);
                                    match wp {
                                        Ok(wp) => {
                                            let meta = page_meta_from_written(
                                                &prev_p.input_path,
                                                prev_p.in_bytes,
                                                &page,
                                                wp,
                                                &act.new_pdf,
                                                &fc,
                                                upscale,
                                                cap,
                                            );
                                            act.new_pages.push(MergePageOutcome::Ok(meta));
                                            act.written += 1;
                                            act.local_failed_pages
                                                .remove(&(item.group_idx, item.page_idx));
                                        }
                                        Err(e) => {
                                            act.sink.take();
                                            act.guard.take();
                                            act.err = Some(e);
                                            group_failed_ref[item.group_idx]
                                                .store(true, Ordering::Relaxed);
                                        }
                                    }
                                    drop(page);
                                }
                                Err(e) => {
                                    if let (Some(off), Some(len)) = (prev_p.stream_offset, prev_p.stream_len) {
                                        let name = prev_p
                                            .input_path
                                            .file_name()
                                            .unwrap_or_default()
                                            .to_string_lossy();
                                        let warn = format!("  ⚠ {} — {}", name, e);
                                        if let Some(ref pb) = pb {
                                            pb.println(warn);
                                        } else {
                                            eprintln!("{}", warn);
                                        }
                                        match prev_p.read_raster(&mut file_cache, off, len) {
                                            Ok(page) => {
                                                match act.sink.as_mut().unwrap().write_page(&page, act.written) {
                                                    Ok(wp) => {
                                                        let mut kept = prev_p.clone();
                                                        kept.prev_pdf_path = act.new_pdf.clone();
                                                        kept.stream_offset = wp.raster_stream.map(|(o, _)| o);
                                                        kept.stream_len = wp.raster_stream.map(|(_, l)| l);
                                                        kept.icc_stream = wp.icc_stream;
                                                        act.new_pages.push(MergePageOutcome::Ok(kept));
                                                        act.written += 1;
                                                        act.reused_pages += 1;
                                                        act.local_failed_pages
                                                            .insert((item.group_idx, item.page_idx));
                                                    }
                                                    Err(io_e) => {
                                                        act.sink.take();
                                                        act.guard.take();
                                                        act.err = Some(io_e);
                                                        group_failed_ref[item.group_idx]
                                                            .store(true, Ordering::Relaxed);
                                                    }
                                                }
                                            }
                                            Err(io_e) => {
                                                act.sink.take();
                                                act.guard.take();
                                                act.err = Some(io_e);
                                                group_failed_ref[item.group_idx]
                                                    .store(true, Ordering::Relaxed);
                                            }
                                        }
                                    } else {
                                        act.sink.take();
                                        act.guard.take();
                                        act.err = Some(anyhow::anyhow!("{}", e));
                                        group_failed_ref[item.group_idx]
                                            .store(true, Ordering::Relaxed);
                                    }
                                }
                            }
                        } else {
                            // Unchanged raster page: reuse compressed stream directly from prev_pdf_path.
                            if let (Some(off), Some(len)) = (prev_p.stream_offset, prev_p.stream_len) {
                                match prev_p.read_raster(&mut file_cache, off, len) {
                                    Ok(page) => {
                                        match act.sink.as_mut().unwrap().write_page(&page, act.written) {
                                            Ok(wp) => {
                                                let mut kept = prev_p.clone();
                                                kept.prev_pdf_path = act.new_pdf.clone();
                                                kept.stream_offset = wp.raster_stream.map(|(o, _)| o);
                                                kept.stream_len = wp.raster_stream.map(|(_, l)| l);
                                                kept.icc_stream = wp.icc_stream;
                                                act.new_pages.push(MergePageOutcome::Ok(kept));
                                                act.written += 1;
                                                act.reused_pages += 1;
                                            }
                                            Err(e) => {
                                                act.sink.take();
                                                act.guard.take();
                                                act.err = Some(e);
                                                group_failed_ref[item.group_idx]
                                                    .store(true, Ordering::Relaxed);
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        act.sink.take();
                                        act.guard.take();
                                        act.err = Some(e);
                                        group_failed_ref[item.group_idx]
                                            .store(true, Ordering::Relaxed);
                                    }
                                }
                            } else {
                                act.sink.take();
                                act.guard.take();
                                act.err = Some(anyhow::anyhow!(
                                    "missing raster stream offset for reused page"
                                ));
                                group_failed_ref[item.group_idx].store(true, Ordering::Relaxed);
                            }
                        }
                    }
                }
            }
        }

        if item.is_last_in_group {
            file_cache.clear();
            if let Some(mut act) = active.take() {
                let result = if let Some(err) = act.err {
                    Err(err)
                } else {
                    match act.sink.take().unwrap().finish(act.written) {
                        Ok(pdf_bytes) => {
                            if let Some(ref mut g) = act.guard {
                                g.disarm();
                            }
                            Ok((
                                StagedPdfGroup {
                                    rel_name: prev_g.rel_name.clone(),
                                    final_path: prev_g.final_path.clone(),
                                    display_name: prev_g.display_name.clone(),
                                    staged_pdf_path: Some(act.new_pdf),
                                    pdf_bytes,
                                    pages: act.new_pages,
                                },
                                act.reused_pages,
                                act.local_failed_pages,
                            ))
                        }
                        Err(e) => {
                            act.guard.take();
                            Err(e)
                        }
                    }
                };
                match result {
                    Ok((new_g, rp_pages, local_failed)) => {
                        reused_pages += rp_pages;
                        reencode_failed_pages.retain(|(g, _)| *g != item.group_idx);
                        reencode_failed_pages.extend(local_failed);
                        reencode_failed_groups.remove(&item.group_idx);
                        out_groups[item.group_idx] = Some(new_g);
                    }
                    Err(err) => {
                        let warn = format!("  ⚠ {} — {:#}", prev_g.display_name, err);
                        if let Some(ref pb) = pb {
                            pb.println(warn);
                        } else {
                            eprintln!("{}", warn);
                        }
                        reencode_failed_groups.insert(item.group_idx);
                        out_groups[item.group_idx] = Some(prev_g.clone());
                    }
                }
            }
        }
    };

    if work.is_empty() {
        for item in &flat {
            apply_flat_item(item, None);
        }
    } else {
        let workers = merge_chunk_workers(work.len(), base_config);
        set_avif_threads(work.len(), workers);
        let estimates: Vec<u64> = work
            .iter()
            .map(|w| match &base.groups[w.group_idx].pages[w.page_idx] {
                MergePageOutcome::Ok(p) if p.out_bytes > 0 => p.out_bytes.max(64 * 1024),
                _ => estimate_merge_item_bytes(&w.path),
            })
            .collect();
        let window = MergeWindow::new(estimates, workers);
        let window = &window;
        let work_ref = &work;
        let run_work_item = |w_idx: usize| -> (Option<PdfTaskResult>, u64) {
            let w = &work_ref[w_idx];
            if group_failed_ref[w.group_idx].load(Ordering::Relaxed) {
                if let Some(ref pb) = pb {
                    pb.inc(1);
                }
                return (None, 0);
            }
            let res = run_safely(|| {
                if let (Some(cache), None) = (stage4_cache, w.cap) {
                    if let Some(cached_page) = encode_pdf_page_from_cache(
                        &w.cfg,
                        w.prev_upscale,
                        cache,
                        (w.group_idx, w.page_idx),
                    )? {
                        return Ok(cached_page);
                    }
                }
                process_one_to_pdf_path_with_cache(
                    &w.path,
                    &w.cfg,
                    None,
                    stage4_cache.map(|c| c as &dyn MemEvictor),
                )
            })
            .map_err(|e| format!("{:#}", e));
            if let Some(ref pb) = pb {
                pb.inc(1);
            }
            let page_bytes = res.as_ref().map_or(0, |(p, _)| p.size_hint() as u64);
            (Some(res), page_bytes)
        };
        let run_work_item = &run_work_item;
        let (tx, rx) = std::sync::mpsc::channel::<(usize, Option<PdfTaskResult>, u64)>();

        std::thread::scope(|s| {
            let mut spawned = 0usize;
            for _ in 0..workers {
                let tx = tx.clone();
                let spawn_res = std::thread::Builder::new().spawn_scoped(s, move || {
                    while let Some((w_idx, reserved)) = window.claim() {
                        let (opt_res, page_bytes) = run_work_item(w_idx);
                        window.settle(reserved, page_bytes);
                        let _ = tx.send((w_idx, opt_res, page_bytes));
                    }
                });
                if spawn_res.is_ok() {
                    spawned += 1;
                } else {
                    break;
                }
            }
            drop(tx);

            let mut next_flat = 0usize;
            while next_flat < flat.len() && flat[next_flat].work.is_none() {
                apply_flat_item(&flat[next_flat], None);
                next_flat += 1;
            }

            if spawned == 0 {
                while let Some((w_idx, reserved)) = window.claim() {
                    let (opt_res, page_bytes) = run_work_item(w_idx);
                    window.settle(reserved, page_bytes);
                    let w = &work_ref[w_idx];
                    debug_assert_eq!(w.flat_idx, next_flat);
                    let fresh = opt_res.map(|res| (res, w.cfg.clone(), w.cap));
                    apply_flat_item(&flat[next_flat], fresh);
                    next_flat += 1;
                    window.mark_written(w_idx + 1, page_bytes);

                    while next_flat < flat.len() && flat[next_flat].work.is_none() {
                        apply_flat_item(&flat[next_flat], None);
                        next_flat += 1;
                    }
                }
            } else {
                let mut pending: std::collections::BTreeMap<usize, (Option<PdfTaskResult>, u64)> =
                    std::collections::BTreeMap::new();
                let mut next_work = 0usize;
                for (w_idx, opt_res, page_bytes) in rx {
                    pending.insert(w_idx, (opt_res, page_bytes));
                    while let Some((opt_res, freed_bytes)) = pending.remove(&next_work) {
                        let w = &work_ref[next_work];
                        debug_assert_eq!(w.flat_idx, next_flat);
                        let fresh = opt_res.map(|res| (res, w.cfg.clone(), w.cap));
                        apply_flat_item(&flat[next_flat], fresh);
                        next_work += 1;
                        next_flat += 1;
                        window.mark_written(next_work, freed_bytes);

                        while next_flat < flat.len() && flat[next_flat].work.is_none() {
                            apply_flat_item(&flat[next_flat], None);
                            next_flat += 1;
                        }
                    }
                }
            }
        });
    }

    let groups: Vec<StagedPdfGroup> = out_groups.into_iter().map(Option::unwrap).collect();
    let out_total = groups.iter().map(|g| g.pdf_bytes).fold(0u64, u64::saturating_add);
    (
        MergeCandidateSet {
            groups,
            out_total,
            applied_quality: base.applied_quality,
            applied_cap: base.applied_cap,
            reencode_failed_pages,
            reencode_failed_groups,
        },
        reused_pdfs,
        reused_pages,
    )
}

fn merge_adjustable_bytes(set: &MergeCandidateSet, floor: u8) -> u64 {
    set.groups
        .iter()
        .flat_map(|g| g.pages.iter())
        .filter_map(|o| match o {
            MergePageOutcome::Ok(p) if p.can_adjust_quality && p.current_quality > floor => {
                Some(p.out_bytes)
            }
            _ => None,
        })
        .fold(0u64, u64::saturating_add)
}

fn merge_size_items(set: &MergeCandidateSet) -> Vec<max_size::SizeItem> {
    let mut items = Vec::new();
    for g in &set.groups {
        if g.staged_pdf_path.is_none() {
            continue;
        }
        let mut pages_sum = 0u64;
        for o in &g.pages {
            if let MergePageOutcome::Ok(p) = o {
                pages_sum = pages_sum.saturating_add(p.out_bytes);
                items.push(max_size::SizeItem {
                    out_bytes: p.out_bytes,
                    long_side: p.long_side(),
                    can_resize: p.can_resize,
                });
            }
        }
        let pdf_overhead = g.pdf_bytes.saturating_sub(pages_sum);
        if pdf_overhead > 0 {
            items.push(max_size::SizeItem {
                out_bytes: pdf_overhead,
                long_side: 0,
                can_resize: false,
            });
        }
    }
    items
}

fn collect_merge_keep_paths(sets: &[&MergeCandidateSet]) -> Vec<PathBuf> {
    let mut keep = Vec::new();
    for set in sets {
        for g in &set.groups {
            if let Some(ref p) = g.staged_pdf_path {
                keep.push(p.clone());
            }
            for outcome in &g.pages {
                if let MergePageOutcome::Ok(page) = outcome {
                    keep.push(page.prev_pdf_path.clone());
                }
            }
        }
    }
    keep
}

fn page_qualities(group: &StagedPdfGroup) -> impl Iterator<Item = u8> + '_ {
    group.pages.iter().filter_map(|o| match o {
        MergePageOutcome::Ok(p) if p.can_adjust_quality => Some(p.current_quality),
        _ => None,
    })
}

fn effective_merge_group_suffix(group: &StagedPdfGroup, config: &Config) -> String {
    let (group_q, high) = quality_span(page_qualities(group)).unwrap_or((config.quality, config.quality));
    let group_cap = group
        .pages
        .iter()
        .filter_map(|o| match o {
            MergePageOutcome::Ok(p) => p.applied_cap,
            _ => None,
        })
        .min();
    let eff_size = match group_cap {
        Some(cap) => capped_target_size(config.target_size.as_ref(), cap),
        None => config.target_size.clone(),
    };
    let suffix = build_suffix_with(config, eff_size.as_ref(), group_q);
    if high == group_q { suffix } else {
        suffix.replacen(&format!("_q{group_q}"), &format!("_q{group_q}-{high}"), 1)
    }
}

fn recompute_max_merge_group_paths(groups: &mut [StagedPdfGroup], config: &Config) {
    if config.keep_names {
        return;
    }
    let base_suffix = build_suffix(config);
    let any_changed = groups
        .iter()
        .any(|g| g.staged_pdf_path.is_some() && effective_merge_group_suffix(g, config) != base_suffix);
    if !any_changed {
        return;
    }

    let mut used_pdf_paths: HashSet<String> = HashSet::new();
    for g in groups.iter_mut() {
        if g.staged_pdf_path.is_none() {
            continue;
        }
        let eff_suffix = effective_merge_group_suffix(g, config);
        let out_dir = g
            .final_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let final_path = unique_merge_pdf_reserved(&out_dir, &g.rel_name, &eff_suffix, &mut used_pdf_paths);
        let display_name = final_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        g.final_path = final_path;
        g.display_name = display_name;
    }
}

fn run_max_merge_engine(
    specs: &[MergeGroupSpec],
    staging_dir: &Path,
    config: &Config,
    max_bytes: u64,
    pb: &Option<ProgressBar>,
) -> MaxMergeResult {
    let total_files: usize = specs.iter().map(|s| s.ordered_files.len()).sum();
    if let Some(ref pb) = pb {
        pb.set_length(total_files.max(1) as u64);
        pb.set_position(0);
    }

    let stage4_cache: Option<Stage4Cache<'static, (usize, usize)>> = if stage4_cache_enabled(config) {
        Some(Stage4Cache::new(mem_budget()))
    } else {
        None
    };

    // ── Stage 1 (Pass 0): build all PDFs into staging ──────────
    let groups0 = build_staged_merge_groups(
        specs,
        staging_dir,
        config,
        pb,
        stage4_cache.as_ref(),
    );
    let out_total_0 = groups0.iter().map(|g| g.pdf_bytes).fold(0u64, u64::saturating_add);
    let ok_pdfs_0 = groups0.iter().filter(|g| g.staged_pdf_path.is_some()).count();
    let pass0_long_sides: Vec<Vec<u32>> = groups0
        .iter()
        .map(|g| {
            g.pages
                .iter()
                .map(|o| match o {
                    MergePageOutcome::Ok(p) => p.long_side(),
                    MergePageOutcome::Err(_) => 0,
                })
                .collect()
        })
        .collect();

    let mut best = MergeCandidateSet {
        groups: groups0,
        out_total: out_total_0,
        applied_quality: None,
        applied_cap: None,
        reencode_failed_pages: HashSet::new(),
        reencode_failed_groups: HashSet::new(),
    };
    let mut passes = 1usize;
    let mut total_reused_pdfs = 0usize;
    let mut total_reused_pages = 0usize;
    if ok_pdfs_0 > 0 && out_total_0 > max_bytes {
        if let Some(floor) = max_size::quality_floor(ImageFormat::Pdf) {
            let full = best.clone();
            let adjustable = merge_adjustable_bytes(&full, floor);
            max_size::search_quality(config.quality, floor, adjustable,
                out_total_0.saturating_sub(adjustable), max_bytes, |quality| {
                let plans: Vec<Vec<MergePagePlan>> = full.groups.iter().map(|g| {
                    g.pages.iter().map(|o| {
                        let MergePageOutcome::Ok(p) = o else { return None };
                        if !p.can_adjust_quality || p.current_quality <= quality { return None; }
                        let mut cfg = config.clone();
                        cfg.quality = quality;
                        Some((cfg, None))
                    }).collect()
                }).collect();
                if !plans.iter().flatten().any(Option::is_some) { return None; }
                let (mut candidate, pdfs, pages) = rebuild_merge_candidate(
                    &full, passes, staging_dir, config, &plans, pb, stage4_cache.as_ref(),
                );
                passes += 1;
                total_reused_pdfs += pdfs;
                total_reused_pages += pages;
                candidate.applied_quality = Some(quality);
                let bytes = candidate.out_total;
                if prefer_max_result(bytes, best.out_total, max_bytes, candidate.reencode_errors()) {
                    best = candidate;
                }
                max_size::prune_unused_staged_files(staging_dir, &collect_merge_keep_paths(&[&full, &best]));
                Some(bytes)
            });
        }
    }
    let stage4_cache_hits = stage4_cache.as_ref().map_or(0, |c| c.hits());
    drop(stage4_cache);

    if ok_pdfs_0 > 0 && best.out_total > max_bytes {
        let full = best.clone();
        let items = merge_size_items(&full);
        max_size::search_caps(&items, max_bytes, |cap| {
            let plans: Vec<Vec<MergePagePlan>> = full.groups.iter().enumerate().map(|(gi, g)| {
                g.pages.iter().enumerate().map(|(pi, o)| {
                    let MergePageOutcome::Ok(p) = o else { return None };
                    if !p.can_resize || p.long_side() <= cap { return None; }
                    let mut cfg = config.clone();
                    if p.can_adjust_quality { cfg.quality = p.current_quality; }
                    cfg.target_size = capped_target_size(config.target_size.as_ref(), cap);
                    cfg.trim_pad_scale = stage5_trim_pad_scale(pass0_long_sides[gi][pi].max(p.long_side()), cap);
                    Some((cfg, Some(cap)))
                }).collect()
            }).collect();
            if !plans.iter().flatten().any(Option::is_some) { return None; }
            let (mut candidate, pdfs, pages) = rebuild_merge_candidate(
                &full, passes, staging_dir, config, &plans, pb, None,
            );
            passes += 1;
            total_reused_pdfs += pdfs;
            total_reused_pages += pages;
            candidate.applied_cap = Some(cap);
            let bytes = candidate.out_total;
            if prefer_max_result(bytes, best.out_total, max_bytes, candidate.reencode_errors()) {
                best = candidate;
            }
            max_size::prune_unused_staged_files(staging_dir, &collect_merge_keep_paths(&[&full, &best]));
            Some(bytes)
        });
    }

    max_size::prune_unused_staged_files(staging_dir, &collect_merge_keep_paths(&[&best]));
    recompute_max_merge_group_paths(&mut best.groups, config);
    let reencode_errors = best.reencode_errors();

    // ── Finalization: move winning staged PDFs into place ──────
    let mut final_groups = Vec::with_capacity(best.groups.len());
    let mut error_list: Vec<(String, String)> = Vec::new();
    let mut finalize_errors: Vec<(String, String)> = Vec::new();
    let mut ok_pages = 0usize;
    let mut ok_pdfs = 0usize;
    let mut in_total = 0u64;
    let mut out_total = 0u64;

    for (g_idx, mut g) in best.groups.into_iter().enumerate() {
        let mut group_in = 0u64;
        let mut group_ok_pages = 0usize;
        for (p_idx, outcome) in g.pages.iter().enumerate() {
            match outcome {
                MergePageOutcome::Ok(p) => {
                    group_ok_pages += 1;
                    group_in = group_in.saturating_add(p.in_bytes);
                }
                MergePageOutcome::Err(err) => {
                    let name = specs[g_idx]
                        .ordered_files
                        .get(p_idx)
                        .and_then(|p| p.file_name())
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    error_list.push((name, err.clone()));
                }
            }
        }

        if let Some(ref staged_pdf) = g.staged_pdf_path {
            let pages = &specs[g_idx].ordered_files;
            let expected = expected_pages(config, &pages[0], pages.len());
            let dest = merge_output_path(&g.final_path, group_ok_pages, expected);
            match finalize_staged_file(staged_pdf, &dest, false) {
                Ok(published) => {
                    report_partial_pdf(&published, group_ok_pages, expected);
                    g.final_path = published;
                    g.display_name = g
                        .final_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    let actual_len = fs::metadata(fs_path(&g.final_path))
                        .map(|m| m.len())
                        .unwrap_or(g.pdf_bytes);
                    g.pdf_bytes = actual_len;
                    ok_pdfs += 1;
                    ok_pages += group_ok_pages;
                    in_total = in_total.saturating_add(group_in);
                    out_total = out_total.saturating_add(actual_len);
                }
                Err(err) => {
                    g.staged_pdf_path = None;
                    g.pdf_bytes = 0;
                    let msg_str = format!("{:#}", err);
                    finalize_errors.push((g.display_name.clone(), msg_str.clone()));
                    error_list.push((g.display_name.clone(), msg_str));
                }
            }
        }
        final_groups.push(g);
    }

    let limit_met = ok_pdfs > 0 && out_total <= max_bytes;
    let applied_quality = published_quality(best.applied_quality, final_groups.iter()
        .filter(|g| g.staged_pdf_path.is_some()).flat_map(page_qualities));
    MaxMergeResult {
        groups: final_groups,
        ok_pages,
        ok_pdfs,
        error_list,
        finalize_errors,
        reencode_errors,
        in_total,
        out_total,
        max_bytes,
        limit_met,
        passes,
        stage4_cache_hits,
        reused_pdfs: total_reused_pdfs,
        reused_pages: total_reused_pages,
        applied_quality,
        applied_cap: best.applied_cap,
    }
}

fn process_merge_with_max(entries: &[InputEntry], config: &Config, max_bytes: u64) {
    let total = entries.len();
    let start = std::time::Instant::now();
    let m = msg();

    let (specs, global_out_dir, base_to_unique) = match plan_merge_groups(entries, config) {
        Ok(planned) => planned,
        Err(err) => {
            eprintln!("  {} {:#}", m.mayday_captain, err);
            HAD_ERRORS.store(true, Ordering::Relaxed);
            return;
        }
    };
    if let Some(out) = &global_out_dir {
        if let Err(e) = fs::create_dir_all(fs_path(out)) {
            eprintln!("  {}", m.err_mkdir.replacen("{}", &out.display().to_string(), 1));
            eprintln!("  {:#}", e);
            HAD_ERRORS.store(true, Ordering::Relaxed);
            return;
        }
    }

    captain_log(total);

    let pb = make_progress_bar(total, false);
    if let Some(bar) = &pb {
        bar.set_message(m.progress_pdf);
    }

    let staging_anchor = global_out_dir
        .clone()
        .or_else(|| base_to_unique.values().next().cloned())
        .unwrap_or_else(|| PathBuf::from("."));

    let staging = match max_size::StagingDir::create_near(&staging_anchor) {
        Ok(dir) => dir,
        Err(err) => {
            if let Some(pb) = pb {
                pb.finish_and_clear();
            }
            eprintln!("  {} {:#}", m.mayday_captain, err);
            HAD_ERRORS.store(true, Ordering::Relaxed);
            return;
        }
    };

    let outcome = run_max_merge_engine(&specs, staging.path(), config, max_bytes, &pb);
    if config.profile { eprintln!("  max_passes={}", outcome.passes); }

    if let Some(pb) = pb {
        pb.finish_and_clear();
    }
    staging.cleanup();

    // Final per-file log (once, after finalization).
    let mut current = 0usize;
    for (g_idx, g) in outcome.groups.iter().enumerate() {
        for (p_idx, item) in g.pages.iter().enumerate() {
            current += 1;
            let input = &specs[g_idx].ordered_files[p_idx];
            let name = input.file_name().unwrap_or_default().to_string_lossy();
            match item {
                MergePageOutcome::Ok(p) => {
                    let in_size = p.in_bytes.max(1);
                    let out_size = p.out_bytes;
                    let pct = (out_size as f64 / in_size as f64) * 100.0;
                    let change_pct =
                        ((in_size as f64 - out_size as f64) / in_size as f64 * 100.0).abs();
                    let diff_str = if out_size < in_size {
                        m.diff_down
                            .replacen("{}", &human_size(in_size.saturating_sub(out_size)), 1)
                            .replacen("{:.0}", &format!("{:.0}", change_pct), 1)
                    } else {
                        m.diff_up
                            .replacen("{}", &human_size(out_size.saturating_sub(in_size)), 1)
                            .replacen("{:.0}", &format!("{:.0}", change_pct), 1)
                    };
                    let line = fill_braces(
                        m.file_line,
                        &[
                            current.to_string(),
                            total.to_string(),
                            short_name(&name, 28),
                            short_name(&g.display_name, 28),
                            human_size(p.in_bytes),
                            human_size(out_size),
                            diff_str,
                            file_remark(input, pct, config),
                        ],
                    );
                    eprintln!("{}", line);
                    if let Some(note) = p.upscale_note {
                        let text = m
                            .note_upscale
                            .replacen("{}", &note.w0.to_string(), 1)
                            .replacen("{}", &note.h0.to_string(), 1)
                            .replacen("{}", &note.tw.to_string(), 1)
                            .replacen("{}", &note.th.to_string(), 1);
                        eprintln!("  {}  {}", name, text);
                    }
                }
                MergePageOutcome::Err(err) => {
                    let line = m
                        .file_error
                        .replacen("{}", &current.to_string(), 1)
                        .replacen("{}", &total.to_string(), 1)
                        .replacen("{}", &short_name(&name, 28), 1);
                    eprintln!("{}", line);
                    eprintln!("  MAYDAY! {} — {}", name, err);
                }
            }
        }
    }

    for (name, err) in &outcome.finalize_errors {
        eprintln!("  MAYDAY! {} — {}", name, err);
    }

    let in_total = outcome.in_total;
    let out_total = outcome.out_total;

    let total_errors = outcome.error_list.len().saturating_add(outcome.reencode_errors);
    let summary = console_text::pdf_result(config.lang, outcome.ok_pdfs, outcome.ok_pages);
    voyage_summary(Voyage::Saved(summary), start.elapsed(), total_errors, Some((in_total, out_total)));

    if outcome.ok_pdfs > 0 {
        show_mixed_quality(outcome.groups.iter().filter(|g| g.staged_pdf_path.is_some()).flat_map(page_qualities));
        let max_actual_side = outcome
            .groups
            .iter()
            .filter(|g| g.staged_pdf_path.is_some())
            .flat_map(|g| g.pages.iter())
            .filter_map(|item| match item {
                MergePageOutcome::Ok(p) if !p.is_vector_pdf => Some(p.long_side()),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        let summary_cap = verified_applied_cap(outcome.applied_cap, max_actual_side);
        for line in format_max_summary_lines(
            m,
            out_total,
            outcome.max_bytes,
            outcome.limit_met,
            outcome.applied_quality,
            summary_cap,
        ) {
            eprintln!("{}", line);
        }
    }

    let mut printed_dirs = HashSet::new();
    for unique in base_to_unique.values() {
        if printed_dirs.insert(unique.clone()) {
            eprintln!(
                "  {}",
                m.output_label.replacen("{}", &output_location(unique), 1)
            );
        }
    }
    if printed_dirs.is_empty() {
        if let Some(out) = &global_out_dir {
            eprintln!("  {}", m.output_label.replacen("{}", &output_location(out), 1));
        }
    }

    let failed = !outcome.error_list.is_empty() || outcome.reencode_errors > 0 || !outcome.limit_met;
    finish_voyage(config.cut, !failed, out_total < in_total);
    if failed {
        HAD_ERRORS.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod cli_tests {
    use clap::CommandFactory;

    #[test]
    fn visible_long_flags_are_single_words() {
        let cmd = super::Cli::command();
        let bad: Vec<String> = cmd
            .get_arguments()
            .filter_map(|a| a.get_long())
            .filter(|name| name.contains('-'))
            .map(|name| name.to_string())
            .collect();
        assert!(bad.is_empty(), "multi-word long flags found: {:?}", bad);
    }

    #[test]
    fn sharpen_budget_distinguishes_opaque_16bit_and_weighted_pixels() {
        let mut cfg = super::config_default();
        cfg.format = super::ImageFormat::Tiff;
        cfg.sharpen = true;
        let peak = super::planned_sharpen_peak(4096, 3072, 3, &cfg);
        assert_eq!(peak, 120 << 20);
        assert!(super::post_decode_stage_need((4096, 3072), (4096, 3072), 6, false, &cfg) >= peak);
        let mut pixels = image::ImageBuffer::from_pixel(100, 100, image::Rgba([1, 2, 3, 65535]));
        let opaque = image::DynamicImage::ImageRgba16(pixels.clone());
        assert!(!super::weighted_sharpen(&opaque));
        assert_eq!(super::sharpen_scratch(&opaque, false), 10000 * 4);
        pixels.get_pixel_mut(99, 99)[3] = 65534;
        let alpha = image::DynamicImage::ImageRgba16(pixels);
        assert!(super::weighted_sharpen(&alpha));
        assert_eq!(super::sharpen_scratch(&alpha, true), 10000 * 8);
        for bg in [None, Some("none"), Some("transparent"), Some("white")] {
            cfg.bg_color = bg.map(str::to_owned);
            for (channels, bytes) in [(2, 12), (4, 16)] {
                let peak = super::planned_sharpen_peak(4096, 3072, channels, &cfg);
                assert_eq!(peak, (if bg == Some("white") { 10 } else { bytes }) * (12 << 20));
                let post = super::post_decode_stage_need(
                    (4096, 3072), (4096, 3072), 2 * channels, true, &cfg,
                );
                assert!(post >= peak);
            }
        }
    }

    #[test]
    fn one_distant_alpha_pixel_does_not_change_the_16_bit_noise_threshold() {
        let mut pixels = image::ImageBuffer::from_fn(64, 8, |x, _| {
            let v = if x < 32 { 30000 + (x % 2) as u16 * 170 } else { 45000 };
            image::Rgba([v, v, v, 65535])
        });
        for a in [65535, 65534] {
            pixels.get_pixel_mut(63, 7)[3] = a;
            let img = image::DynamicImage::ImageRgba16(pixels.clone());
            let weighted = super::weighted_sharpen(&img);
            let result = super::sharpen_par(img, 3, weighted).into_rgba16();
            assert_eq!(result.get_pixel(63, 7)[3], a);
            for x in 3..28 {
                assert_eq!(result.get_pixel(x, 3), pixels.get_pixel(x, 3));
            }
            assert!(result.get_pixel(31, 3)[0] < 30000);
            assert!(result.get_pixel(32, 3)[0] > 45000);
        }
    }

    #[test]
    fn reserve_sharpen_space_before_parallel_tiff_and_png_decode() {
        let mut cfg = super::config_default();
        cfg.format = super::ImageFormat::Tiff;
        cfg.sharpen = true;
        let dims = (4096, 3072);
        for format in [image::ImageFormat::Tiff, image::ImageFormat::Png] {
            for (img, channels) in [
                (image::DynamicImage::new_rgb8(5, 4), None),
                (image::DynamicImage::new_rgb16(5, 4), Some(3)),
                (image::DynamicImage::new_rgba16(5, 4), Some(4)),
            ] {
                let mut stream = std::io::Cursor::new(Vec::new());
                img.write_to(&mut stream, format).unwrap();
                let raw = stream.into_inner();
                assert_eq!(crate::decode::high_depth_channels(&raw), channels);
                let need = |c| super::compute_need_inner(&raw, dims.0, dims.1, dims.0, dims.1, dims, false, c);
                let mut plain = cfg.clone();
                plain.sharpen = false;
                let expected = channels.map_or(0, |n| {
                    super::planned_sharpen_peak(dims.0, dims.1, n, &cfg)
                        .min(crate::decode::budget_total().saturating_sub(raw.len() as u64))
                });
                assert_eq!(need(&cfg), need(&plain).max(expected));
            }
        }
    }

    #[test]
    fn transparent_sharpen_ignores_hidden_colors_at_both_depths() {
        for gray in [false, true] {
            for depth in [8, 16] {
                let sample = |hidden: u16| {
                    let rgba = image::ImageBuffer::from_fn(11, 9, |x, _| {
                        let (v, a) = match x {
                            0..=2 => (hidden,0), 3 => (24000,30000), 4..=6 => (24000,65535), _ => (45000,65535),
                        };
                        image::Rgba([v,v,v,a])
                    });
                    let mut img = image::DynamicImage::ImageRgba16(rgba);
                    if gray { img = image::DynamicImage::ImageLumaA16(img.into_luma_alpha16()); }
                    if depth == 8 {
                        img = if gray { image::DynamicImage::ImageLumaA8(img.into_luma_alpha8()) }
                            else { image::DynamicImage::ImageRgba8(img.into_rgba8()) };
                    }
                    let src = img.to_rgba16();
                    let weighted = super::weighted_sharpen(&img);
                    assert!(weighted);
                    let dst = super::sharpen_par(img, 3, weighted).into_rgba16();
                    assert!(src.pixels().zip(dst.pixels()).all(|(a,b)| a[3] == b[3]));
                    assert_ne!(src.get_pixel(6,4)[0], dst.get_pixel(6,4)[0]);
                    dst.pixels().filter(|p| p[3] != 0).copied().collect::<Vec<_>>()
                };
                assert_eq!(sample(0),sample(65535));
            }
        }
    }

    #[test]
    fn plain_flag_keeps_de_fringe_on_by_default() {
        use clap::Parser;
        let defaults = super::Cli::try_parse_from(["seamaestro"]).expect("defaults must parse");
        assert!(defaults.de_fringe, "de-fringe must be on without --plain");
        let plain = super::Cli::try_parse_from(["seamaestro", "--plain"]).expect("plain must parse");
        assert!(!plain.de_fringe, "--plain must turn de-fringe off");
        let alias =
            super::Cli::try_parse_from(["seamaestro", "--no-de-fringe"]).expect("alias must parse");
        assert!(!alias.de_fringe, "--no-de-fringe must turn de-fringe off");
    }

    #[test]
    fn name_flag_parses_and_keeps_original_names() {
        use clap::Parser;
        let defaults = super::Cli::try_parse_from(["seamaestro"]).expect("defaults must parse");
        assert!(!defaults.name, "keep-names must be off without --name");
        let named = super::Cli::try_parse_from(["seamaestro", "--name"]).expect("--name must parse");
        assert!(named.name, "--name must turn keep-names on");
    }

    #[test]
    fn keep_names_drops_suffix_from_output_file() {
        let mut config = super::config_default();
        let input = std::path::Path::new("pics/photo.jpg");
        let dir = std::path::Path::new("out");
        config.cut = true;
        config.format = super::ImageFormat::Png;
        let cut = super::compute_output_path(input, &config, dir, None);
        assert_eq!(cut.file_name().unwrap(), "photo_cut.png");
        config.keep_names = true;
        let kept = super::compute_output_path(input, &config, dir, None);
        assert_eq!(kept.file_name().unwrap(), "photo.png");
    }

    #[test]
    fn background_flattens_alpha_formats_only_when_set() {
        let mut config = super::config_default();
        config.format = super::ImageFormat::Jpeg;
        assert!(super::should_flatten(&config), "formats without alpha are always matted");
        config.format = super::ImageFormat::Png;
        assert!(!super::should_flatten(&config), "png without --bg keeps transparency");
        config.bg_color = Some("#808080".to_string());
        assert!(super::should_flatten(&config), "explicit --bg mattes any format");
        config.bg_color = Some("transparent".to_string());
        assert!(!super::should_flatten(&config), "--bg transparent keeps the alpha");
        config.bg_color = Some("none".to_string());
        assert!(!super::should_flatten(&config), "--bg none keeps the alpha");
    }

    #[test]
    fn pdf_bg_fill_paints_the_whole_page_in_its_own_state() {
        let fill = String::from_utf8(super::pdf_bg_fill(10, 20, [128, 128, 128])).unwrap();
        assert!(fill.starts_with("q\n"), "must isolate graphics state: {fill:?}");
        assert!(fill.contains("rg"), "colour operator missing: {fill:?}");
        assert!(fill.contains("0 0 10 20 re"), "page rect missing: {fill:?}");
        assert!(fill.ends_with("f\nQ\n"), "must restore graphics state: {fill:?}");
    }

    #[test]
    fn pause_flag_is_recognised_in_the_argument_vector() {
        let check = |args: &[&str]| {
            super::pause_flag_in_args(args.iter().map(|s| s.to_string()))
        };
        assert!(check(&["SeaMaestro.exe", "--nopause"]));
        assert!(check(&["SeaMaestro.exe", "--no-pause"]));
        assert!(check(&["SeaMaestro.exe", "photo.jpg", "--nopause"]));
        assert!(check(&["SeaMaestro.exe", "--nopause=true"]));
        assert!(!check(&["SeaMaestro.exe", "photo.jpg"]));
        assert!(!check(&["SeaMaestro.exe", "--nopause-typo"]));
        assert!(!check(&[]));
    }

    #[test]
    fn pause_flag_ignores_positional_arguments() {
        let check = |args: &[&str]| {
            super::pause_flag_in_args(args.iter().map(|s| s.to_string()))
        };
        assert!(!check(&["SeaMaestro.exe", "vacation_nopause.jpg"]));
        assert!(!check(&["SeaMaestro.exe", "nopause"]));
        assert!(!check(&["SeaMaestro.exe", "nopause", "--format", "jpeg"]));
        assert!(check(&["SeaMaestro.exe", "nopause", "--nopause"]));
    }

    #[test]
    fn additional_need_does_not_double_count_the_held_read() {
        assert_eq!(super::additional_need(500, Some(120)), 380);
        assert_eq!(super::additional_need(500, None), 500);
        assert_eq!(super::additional_need(100, Some(4096)), 0, "held permit already covers the need");
    }

    #[test]
    fn decoded_holds_encode_only_permit_and_releases_it_explicitly() {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            200,
            200,
            image::Rgb([20, 40, 60]),
        ));
        let mut png_bytes = Vec::new();
        img.write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();

        // Downscaling 200x200 PNG -> 50x50 JPEG: decode_need (64 MB+) > encode_need (16 MB+).
        // run_pipeline must shrink the permit held in Decoded down to encode_only_need.
        let mut cfg = super::config_default();
        cfg.format = super::ImageFormat::Jpeg;
        cfg.target_size = Some(super::Size::LongEdge(50));

        let budget = super::mem_budget();
        let raw_len = png_bytes.len() as u64;
        assert!(budget.acquire(raw_len));
        let file_permit = super::MemPermit { budget, need: raw_len };

        let (mut decoded, _) =
            super::run_pipeline(&png_bytes, &cfg, None, None, None, Some(&file_permit)).unwrap();
        let expected_encode = super::encode_need_for(50, 50, super::ImageFormat::Jpeg);
        let decode_floor = 64 * 1024 * 1024u64;
        assert!(expected_encode < decode_floor);
        assert_eq!(
            decoded.permit.as_ref().map(|p| p.need),
            Some(expected_encode),
            "Decoded must keep only encode_need after pipeline shrink"
        );

        decoded.release_permit();
        assert!(decoded.permit.is_none(), "release_permit must drop the MemPermit");
        drop(file_permit);

        // Encoding to JXL keeps the full JXL encode_need (16x + 512 MB) alive in Decoded.
        let mut jxl_cfg = super::config_default();
        jxl_cfg.format = super::ImageFormat::Jxl;
        assert!(budget.acquire(raw_len));
        let file_permit_jxl = super::MemPermit { budget, need: raw_len };
        let (decoded_jxl, _) =
            super::run_pipeline(&png_bytes, &jxl_cfg, None, None, None, Some(&file_permit_jxl))
                .unwrap();
        let expected_jxl_encode = super::encode_need_for(200, 200, super::ImageFormat::Jxl);
        assert_eq!(
            decoded_jxl.permit.as_ref().map(|p| p.need),
            Some(expected_jxl_encode)
        );
        drop(decoded_jxl);
        drop(file_permit_jxl);
    }

    #[test]
    fn same_path_folds_dot_and_absolute_forms() {
        let cwd = std::env::current_dir().unwrap();
        let rel = std::path::Path::new("alpha.png");
        assert!(super::same_path(rel, rel), "identical paths match");
        assert!(super::same_path(&cwd.join("alpha.png"), rel), "absolute vs relative match");
        assert!(super::same_path(std::path::Path::new("./alpha.png"), rel), "dot form matches");
        assert!(super::same_path(std::path::Path::new("out/../alpha.png"), rel), "parent form matches");
        assert!(super::same_path(&cwd.join("out/../alpha.png"), rel), "parent form matches absolute");
        assert!(!super::same_path(std::path::Path::new("beta.png"), rel), "different names differ");
    }

    #[test]
    fn transparent_background_is_rejected_for_alpha_less_formats() {
        let mut config = super::config_default();
        config.format = super::ImageFormat::Jpeg;
        config.bg_color = Some("transparent".to_string());
        assert!(super::cut_format_error(&config).is_some(), "jpeg cannot hold transparency");
        config.format = super::ImageFormat::Png;
        assert!(super::cut_format_error(&config).is_none(), "png keeps transparency");
        config.format = super::ImageFormat::Jpeg;
        config.bg_color = None;
        assert!(super::cut_format_error(&config).is_none(), "no --bg: nothing to validate");
        config.bg_color = Some("#808080".to_string());
        assert!(super::cut_format_error(&config).is_none(), "a concrete colour is fine");
    }

    #[test]
    fn keep_names_keeps_merged_pdf_suffix_free() {
        let mut config = super::config_default();
        config.merge = true;
        config.cut = true;
        config.format = super::ImageFormat::Pdf;
        let dir = std::path::Path::new("out");
        let plain = super::unique_merge_pdf(dir, "doc", &config);
        assert!(plain.to_string_lossy().contains("_cut"));
        config.keep_names = true;
        let kept = super::unique_merge_pdf(dir, "doc", &config);
        assert_eq!(kept.file_name().unwrap(), "doc_Merged.pdf");
    }

    #[cfg(feature = "bg")]
    #[test]
    fn cut_workers_leave_room_for_one_shared_session_and_possible_fallback() {
        use super::cut::{frame_headroom, EP_AUTO, EP_CPU, EP_DML};
        let workers = |ep, mib: u64| super::cut_workers_for_budget(frame_headroom(ep, mib << 20), 128 << 20, 2);
        for ep in [EP_CPU, EP_AUTO] {
            assert_eq!(workers(ep, 0), 1);
            assert_eq!(workers(ep, 4300), 1);
            assert_eq!(workers(ep, 5119), 1);
            assert_eq!(workers(ep, 5120), 2);
            assert_eq!(workers(ep, 6100), 2);
        }
        assert_eq!(workers(EP_DML, 4300), 2);
    }

    #[test]
    fn cut_workers_follow_the_budget_with_a_hard_ceiling() {
        assert_eq!(super::cut_workers_for_budget(0, 512 * 1024 * 1024, 8), 1);
        assert_eq!(super::cut_workers_for_budget(600 * 1024 * 1024, 512 * 1024 * 1024, 8), 1);
        assert_eq!(super::cut_workers_for_budget(1024 * 1024 * 1024, 512 * 1024 * 1024, 8), 2);
        assert_eq!(super::cut_workers_for_budget(64 * 1024 * 1024 * 1024, 512 * 1024 * 1024, 8), 2);
        assert_eq!(super::cut_workers_for_budget(64 * 1024 * 1024 * 1024, 512 * 1024 * 1024, 1), 1);
        assert_eq!(super::cut_workers_for_budget(4800 * 1024 * 1024, 2590 * 1024 * 1024, 8), 1);
        assert_eq!(super::cut_workers_for_budget(19_200 * 1024 * 1024, 2590 * 1024 * 1024, 8), 2);
    }

    #[test]
    fn ram_override_reads_megabytes_only() {
        assert_eq!(super::ram_override_from(Some("4096".to_string())), Some(4096 * 1024 * 1024));
        assert_eq!(super::ram_override_from(Some(" 2048 ".to_string())), Some(2048 * 1024 * 1024));
        assert_eq!(super::ram_override_from(Some("0".to_string())), None);
        assert_eq!(super::ram_override_from(Some("lots".to_string())), None);
        assert_eq!(super::ram_override_from(None), None);
    }

    #[test]
    fn cut_stage_dims_follow_the_resize_before_cut_rule() {
        let mut config = super::config_default();
        config.cut = true;
        config.target_size = Some(super::Size::LongEdge(4000));
        assert_eq!(super::cut_stage_dims((5888, 4416), (4000, 3000), &config), (4000, 3000));
        assert_eq!(super::cut_stage_dims((4000, 3000), (4000, 3000), &config), (4000, 3000));
        assert_eq!(super::cut_stage_dims((3000, 2000), (4000, 3000), &config), (3000, 2000));
        config.crop = true;
        assert_eq!(super::cut_stage_dims((5888, 4416), (4000, 3000), &config), (5888, 4416));
        config.crop = false;
        config.cut = false;
        assert_eq!(super::cut_stage_dims((5888, 4416), (4000, 3000), &config), (5888, 4416));
    }

    #[test]
    fn braces_in_a_file_name_cannot_shift_the_fields_that_follow() {
        let two = |a: &str, b: &str| super::fill_braces("{} {}", &[a.to_string(), b.to_string()]);
        assert_eq!(two("a", "b"), "a b");
        assert_eq!(two("a{}b", "c"), "a{}b c", "text substituted in must never be scanned again");
        assert_eq!(super::fill_braces("{} {} {}", &["a".to_string(), "b".to_string()]), "a b {}");
        assert_eq!(super::fill_braces("{}", &["a".to_string(), "b".to_string()]), "a");
        assert_eq!(super::fill_braces("no slots", &["a".to_string()]), "no slots");
    }

    #[test]
    fn human_size_uses_decimal_units() {
        assert_eq!(super::human_size(0), "0 B");
        assert_eq!(super::human_size(999), "999 B");
        assert_eq!(super::human_size(1_000), "1.0 KB");
        assert_eq!(super::human_size(1_500), "1.5 KB");
        assert_eq!(super::human_size(999_999), "1000.0 KB");
        assert_eq!(super::human_size(1_000_000), "1.0 MB");
        assert_eq!(super::human_size(2_500_000), "2.5 MB");
        assert_eq!(super::human_size(999_999_999), "1000.0 MB");
        assert_eq!(super::human_size(1_000_000_000), "1.00 GB");
        assert_eq!(super::human_size(2_500_000_000), "2.50 GB");
    }
}

#[cfg(test)]
mod print_tests {
    use super::*;

    #[test]
    fn cm_to_px_matches_the_default_dpi() {
        assert_eq!(cm_to_px(20.0, 300), 2362);
        assert_eq!(cm_to_px(30.0, 300), 3543);
        assert_eq!(cm_to_px(10.0, 150), 591);
        assert_eq!(cm_to_px(0.0, 300), 1);
    }

    #[test]
    fn resolve_print_builds_dimensions_from_two_sides() {
        let mut c = config_default();
        c.print_w_cm = Some(20.0);
        c.print_h_cm = Some(20.0);
        resolve_print(&mut c).unwrap();
        match c.target_size {
            Some(Size::Dimensions(w, h)) => {
                assert_eq!(w, 2362);
                assert_eq!(h, 2362);
            }
            _ => panic!("expected Dimensions"),
        }
    }

    #[test]
    fn resolve_print_keeps_one_side_proportional() {
        let mut c = config_default();
        c.print_w_cm = Some(10.0);
        resolve_print(&mut c).unwrap();
        assert!(matches!(c.target_size, Some(Size::Width(w)) if w == 1181));

        let mut c = config_default();
        c.print_h_cm = Some(15.0);
        resolve_print(&mut c).unwrap();
        assert!(matches!(c.target_size, Some(Size::Height(h)) if h == 1772));
    }

    #[test]
    fn size_argument_accepts_cm_tokens_for_both_sides() {
        let mut c = config_default();
        assert!(apply_size_spec(&mut c, "w20cm_h10cm").unwrap());
        assert_eq!(c.print_w_cm, Some(20.0));
        assert_eq!(c.print_h_cm, Some(10.0));
        resolve_print(&mut c).unwrap();
        assert!(matches!(c.target_size, Some(Size::Dimensions(2362, 1181))));
    }

    #[test]
    fn size_argument_keeps_pixel_tokens() {
        let mut c = config_default();
        assert!(apply_size_spec(&mut c, "w800").unwrap());
        assert!(matches!(c.target_size, Some(Size::Width(800))));
        assert!(c.print_w_cm.is_none());
    }

    #[test]
    fn size_argument_accepts_fractional_centimetres() {
        let mut c = config_default();
        assert!(apply_size_spec(&mut c, "w29.7cm").unwrap());
        assert_eq!(c.print_w_cm, Some(29.7));
    }

    #[test]
    fn size_argument_overrides_a_pixel_size_from_the_exe_name() {
        let mut c = config_default();
        c.target_size = Some(Size::Width(800));
        assert!(apply_size_spec(&mut c, "w20cm").unwrap());
        assert!(c.target_size.is_none());
        assert_eq!(c.print_w_cm, Some(20.0));
    }

    #[test]
    fn size_argument_keeps_the_long_edge_token() {
        let mut c = config_default();
        assert!(apply_size_spec(&mut c, "l800").unwrap());
        assert!(matches!(c.target_size, Some(Size::LongEdge(800))));
    }

    #[test]
    fn size_argument_rejects_non_size_words() {
        let mut c = config_default();
        assert!(!apply_size_spec(&mut c, "w20cm_png").unwrap());
        assert!(!apply_size_spec(&mut c, "merge").unwrap());
        assert!(!apply_size_spec(&mut c, "800_bw").unwrap());
        assert!(c.print_w_cm.is_none());
        assert!(matches!(c.format, ImageFormat::Jpeg));
        assert!(c.target_size.is_none());
    }

    #[test]
    fn size_argument_rejects_mixing_pixels_and_centimetres() {
        let mut c = config_default();
        assert!(apply_size_spec(&mut c, "w20cm_800").is_err());
        assert!(apply_size_spec(&mut c, "w800_h10cm").is_err());
    }

    #[test]
    fn size_argument_combines_width_and_height_into_a_cover_crop() {
        let mut c = config_default();
        assert!(apply_size_spec(&mut c, "w800_h600").unwrap());
        assert!(matches!(c.target_size, Some(Size::Dimensions(800, 600))));
    }

    #[test]
    fn size_argument_rejects_a_dimension_after_one_side() {
        let mut c = config_default();
        assert!(!apply_size_spec(&mut c, "w800_100x200").unwrap());
        assert!(!apply_size_spec(&mut c, "h600_100x200").unwrap());
    }

    #[test]
    fn size_argument_rejects_duplicate_centimetres() {
        let mut c = config_default();
        assert!(!apply_size_spec(&mut c, "w20cm_w30cm").unwrap());
        assert!(!apply_size_spec(&mut c, "h10cm_h20cm").unwrap());
    }

    #[test]
    fn size_argument_splits_glued_size_tokens() {
        let mut c = config_default();
        assert!(apply_size_spec(&mut c, "w800h600").unwrap());
        assert!(matches!(c.target_size, Some(Size::Dimensions(800, 600))));

        let mut c = config_default();
        assert!(apply_size_spec(&mut c, "w20cmh10cm").unwrap());
        assert_eq!(c.print_w_cm, Some(20.0));
        assert_eq!(c.print_h_cm, Some(10.0));

        let mut c = config_default();
        assert!(!apply_size_spec(&mut c, "w20cmpng").unwrap());
    }

    #[test]
    fn size_argument_accepts_uppercase_glued_tokens() {
        let mut c = config_default();
        assert!(apply_size_spec(&mut c, "W800H600").unwrap());
        assert!(matches!(c.target_size, Some(Size::Dimensions(800, 600))));
    }

    #[test]
    fn size_argument_overrides_a_print_size_from_the_exe_name() {
        let mut c = config_default();
        c.print_w_cm = Some(20.0);
        c.target_size = Some(Size::Width(2362));
        assert!(apply_size_spec(&mut c, "800").unwrap());
        assert!(matches!(c.target_size, Some(Size::LongEdge(800))));
        assert!(c.print_w_cm.is_none());
    }

    #[test]
    fn resolve_print_is_idempotent_and_follows_dpi() {
        let mut c = config_default();
        c.print_w_cm = Some(20.0);
        resolve_print(&mut c).unwrap();
        resolve_print(&mut c).unwrap();
        assert!(matches!(c.target_size, Some(Size::Width(2362))));
        c.dpi = 150;
        resolve_print(&mut c).unwrap();
        assert!(matches!(c.target_size, Some(Size::Width(1181))));
    }

    #[test]
    fn size_argument_supports_mm_symmetry_mixed_units_and_rejects_bad_mm() {
        // 35x45 mm passport photo @ 300 DPI -> 413x531 px
        let mut c = config_default();
        c.dpi = 300;
        assert!(apply_size_spec(&mut c, "w35mm_h45mm").unwrap());
        assert_eq!(c.print_w_cm, Some(3.5));
        assert_eq!(c.print_h_cm, Some(4.5));
        resolve_print(&mut c).unwrap();
        assert!(matches!(c.target_size, Some(Size::Dimensions(413, 531))));

        // Mixed mm and cm
        let mut c = config_default();
        assert!(apply_size_spec(&mut c, "w200mm_h10cm").unwrap());
        assert_eq!(c.print_w_cm, Some(20.0));
        assert_eq!(c.print_h_cm, Some(10.0));
        resolve_print(&mut c).unwrap();
        assert!(matches!(c.target_size, Some(Size::Dimensions(2362, 1181))));

        let mut c = config_default();
        assert!(apply_size_spec(&mut c, "w20cm_h100mm").unwrap());
        assert_eq!(c.print_w_cm, Some(20.0));
        assert_eq!(c.print_h_cm, Some(10.0));

        // Glued mm, fractional mm, A4 mm
        let mut c = config_default();
        assert!(apply_size_spec(&mut c, "w200mmh100mm").unwrap());
        assert_eq!(c.print_w_cm, Some(20.0));
        assert_eq!(c.print_h_cm, Some(10.0));

        let mut c = config_default();
        assert!(apply_size_spec(&mut c, "w210mm_h297mm").unwrap());
        assert_eq!(c.print_w_cm, Some(21.0));
        assert_eq!(c.print_h_cm, Some(29.7));

        let mut c = config_default();
        assert!(apply_size_spec(&mut c, "w35.5mm").unwrap());
        assert_eq!(c.print_w_cm, Some(3.55));

        // Single 'm', duplicates, out-of-range, and mixing with pixels must be rejected
        let mut c = config_default();
        assert!(!apply_size_spec(&mut c, "w200m").unwrap());
        assert!(!apply_size_spec(&mut c, "w200mm_w300mm").unwrap());
        assert!(!apply_size_spec(&mut c, "w20cm_w300mm").unwrap());
        assert!(!apply_size_spec(&mut c, "h100mm_h200mm").unwrap());
        assert!(!apply_size_spec(&mut c, "w0.5mm").unwrap());
        assert!(!apply_size_spec(&mut c, "w10001mm").unwrap());
        assert!(apply_size_spec(&mut c, "w200mm_800").is_err());
        assert!(apply_size_spec(&mut c, "w800_h100mm").is_err());
    }

    #[test]
    fn max_with_print_mm_size_is_rejected_with_err_max_with_print() {
        let mut c = config_default();
        c.max_bytes = Some(max_size::parse_max_size("10MB").unwrap());
        assert!(apply_size_spec(&mut c, "w200mm").unwrap());
        resolve_print(&mut c).unwrap();
        let err = validate_max_config(&c).expect_err("--max 10MB --size w200mm must fail");
        assert_eq!(err.to_string(), msg().err_max_with_print);
    }
}

#[cfg(test)]
mod max_tests {
    use super::*;

    fn apply_cli(mut base: Config, raw_args: &[&str]) -> Result<Config> {
        let args = normalize_oneline_args(raw_args.iter().map(|s| s.to_string()).collect());
        let matches = cli_command().try_get_matches_from(&args)?;
        let cli = Cli::from_arg_matches(&matches)?;
        apply_cli_flags(&mut base, &cli, &matches)?;
        Ok(base)
    }

    #[test]
    fn cli_max_parses_and_overrides_exe_token() {
        let c = apply_cli(config_default(), &["SeaMaestro.exe", "--max", "17MB"]).unwrap();
        assert_eq!(c.max_bytes, Some(17_000_000));

        let c = apply_cli(config_default(), &["SeaMaestro.exe", "--max", "17 MB"]).unwrap();
        assert_eq!(c.max_bytes, Some(17_000_000));

        let c = apply_cli(config_default(), &["SeaMaestro.exe", "--max17MB"]).unwrap();
        assert_eq!(c.max_bytes, Some(17_000_000));

        let c = apply_cli(config_default(), &["SeaMaestro.exe", "--max500kb"]).unwrap();
        assert_eq!(c.max_bytes, Some(500_000));

        let exe_cfg = Config::from_stem("SeaMaestro_max10mb").unwrap();
        assert_eq!(exe_cfg.max_bytes, Some(10_000_000));
        let overridden = apply_cli(exe_cfg.clone(), &["SeaMaestro_max10mb.exe", "--max", "2.5MB"]).unwrap();
        assert_eq!(overridden.max_bytes, Some(2_500_000));

        let kept = apply_cli(exe_cfg, &["SeaMaestro_max10mb.exe", "--bw"]).unwrap();
        assert_eq!(kept.max_bytes, Some(10_000_000));

        assert!(apply_cli(config_default(), &["SeaMaestro.exe", "--max", "0"]).is_err());
        assert!(apply_cli(config_default(), &["SeaMaestro.exe", "--max", "abc"]).is_err());
    }

    #[test]
    fn cli_quality_sets_quality_explicit_even_for_85() {
        let default_cfg = apply_cli(config_default(), &["SeaMaestro.exe", "--max", "5MB"]).unwrap();
        assert_eq!(default_cfg.quality, 85);
        assert!(!default_cfg.quality_explicit);

        let explicit_85 = apply_cli(config_default(), &["SeaMaestro.exe", "--quality", "85"]).unwrap();
        assert_eq!(explicit_85.quality, 85);
        assert!(explicit_85.quality_explicit);

        let explicit_75 = apply_cli(config_default(), &["SeaMaestro.exe", "--quality", "75"]).unwrap();
        assert_eq!(explicit_75.quality, 75);
        assert!(explicit_75.quality_explicit);
    }

    #[test]
    fn validate_max_config_rejects_incompatible_modes() {
        let mut cut = config_default();
        cut.max_bytes = Some(5_000_000);
        cut.cut = true;
        assert!(validate_max_config(&cut).is_err());

        let mut print_w = config_default();
        print_w.max_bytes = Some(5_000_000);
        print_w.print_w_cm = Some(20.0);
        assert!(validate_max_config(&print_w).is_err());

        let mut print_h = config_default();
        print_h.max_bytes = Some(5_000_000);
        print_h.print_h_cm = Some(10.0);
        assert!(validate_max_config(&print_h).is_err());

        let mut merge_lossless = config_default();
        merge_lossless.max_bytes = Some(5_000_000);
        merge_lossless.merge = true;
        merge_lossless.format = ImageFormat::Pdf;
        merge_lossless.lossless = true;
        assert!(validate_max_config(&merge_lossless).is_err());

        let mut merge_q100 = config_default();
        merge_q100.max_bytes = Some(5_000_000);
        merge_q100.merge = true;
        merge_q100.format = ImageFormat::Pdf;
        merge_q100.quality = 100;
        merge_q100.quality_explicit = true;
        assert!(validate_max_config(&merge_q100).is_err());

        let mut pdf_lossless = config_default();
        pdf_lossless.max_bytes = Some(5_000_000);
        pdf_lossless.format = ImageFormat::Pdf;
        pdf_lossless.lossless = true;
        assert!(validate_max_config(&pdf_lossless).is_err());

        let mut pdf_q100 = config_default();
        pdf_q100.max_bytes = Some(5_000_000);
        pdf_q100.format = ImageFormat::Pdf;
        pdf_q100.quality = 100;
        pdf_q100.quality_explicit = true;
        assert!(validate_max_config(&pdf_q100).is_err());
    }

    #[test]
    fn validate_max_config_allows_valid_combinations() {
        let mut webp_lossless = config_default();
        webp_lossless.max_bytes = Some(5_000_000);
        webp_lossless.format = ImageFormat::WebP;
        webp_lossless.lossless = true;
        assert!(validate_max_config(&webp_lossless).is_ok());

        let mut jpeg_q100 = config_default();
        jpeg_q100.max_bytes = Some(5_000_000);
        jpeg_q100.format = ImageFormat::Jpeg;
        jpeg_q100.quality = 100;
        jpeg_q100.quality_explicit = true;
        assert!(validate_max_config(&jpeg_q100).is_ok());

        let mut merge_q80 = config_default();
        merge_q80.max_bytes = Some(5_000_000);
        merge_q80.merge = true;
        merge_q80.format = ImageFormat::Pdf;
        merge_q80.quality = 80;
        merge_q80.quality_explicit = true;
        assert!(validate_max_config(&merge_q80).is_ok());

        let mut merge_default = config_default();
        merge_default.max_bytes = Some(5_000_000);
        merge_default.merge = true;
        merge_default.format = ImageFormat::Pdf;
        assert!(validate_max_config(&merge_default).is_ok());

        let mut without_max = config_default();
        without_max.cut = true;
        without_max.print_w_cm = Some(20.0);
        without_max.merge = true;
        without_max.lossless = true;
        assert!(validate_max_config(&without_max).is_ok());
    }

    #[test]
    fn build_suffix_handles_max_quality_explicit_and_keep_names() {
        let mut c = config_default();
        c.max_bytes = Some(17_000_000);
        assert_eq!(build_suffix(&c), "_q85");

        let mut c = config_default();
        c.max_bytes = Some(17_000_000);
        c.quality = 75;
        c.quality_explicit = true;
        assert_eq!(build_suffix(&c), "_q75");

        let mut c = config_default();
        c.max_bytes = Some(500_000);
        c.quality = 85;
        c.quality_explicit = true;
        assert_eq!(build_suffix(&c), "_q85");

        let mut c = config_default();
        c.max_bytes = Some(17_000_000);
        c.quality = 75;
        c.quality_explicit = true;
        c.keep_names = true;
        assert_eq!(build_suffix(&c), "");

        let c = config_default();
        assert_eq!(build_suffix(&c), "_q85");
    }

    #[test]
    fn build_suffix_with_reflects_actual_quality_cap_and_format() {
        // Pass 0 default -> _q85
        let mut c = config_default();
        c.max_bytes = Some(17_000_000);
        assert_eq!(build_suffix_with(&c, c.target_size.as_ref(), 85), "_q85");

        // Quality only -> _q70
        assert_eq!(build_suffix_with(&c, c.target_size.as_ref(), 70), "_q70");

        // Quality + cap -> _l1820_q60
        let cap_none = capped_target_size(None, 1820);
        assert_eq!(build_suffix_with(&c, cap_none.as_ref(), 60), "_l1820_q60");

        // Cap over w800 -> _l550_q60
        c.target_size = Some(Size::Width(800));
        let cap_w = capped_target_size(c.target_size.as_ref(), 550);
        assert_eq!(build_suffix_with(&c, cap_w.as_ref(), 60), "_l550_q60");

        // Cap over Size::Dimensions(1200, 600) -> _800x400_q85
        c.target_size = Some(Size::Dimensions(1200, 600));
        let cap_dim = capped_target_size(c.target_size.as_ref(), 800);
        assert_eq!(build_suffix_with(&c, cap_dim.as_ref(), 85), "_800x400_q85");

        // Lossless PNG with cap -> _l1200
        let mut png_cfg = config_default();
        png_cfg.format = ImageFormat::Png;
        png_cfg.max_bytes = Some(5_000_000);
        let cap_png = capped_target_size(None, 1200);
        assert_eq!(build_suffix_with(&png_cfg, cap_png.as_ref(), 85), "_l1200");

        // --name (keep_names) -> ""
        c.keep_names = true;
        assert_eq!(build_suffix_with(&c, cap_dim.as_ref(), 60), "");
    }

    #[test]
    fn banner_quality_shows_auto_only_for_max_without_explicit_quality() {
        let m_en = lang::messages(lang::Lang::En);
        let m_ru = lang::messages(lang::Lang::Ru);
        let m_el = lang::messages(lang::Lang::El);

        let mut c = config_default();
        assert_eq!(banner_quality_value(&c, m_en), "85");

        c.max_bytes = Some(17_000_000);
        assert_eq!(banner_quality_value(&c, m_en), "auto");
        assert_eq!(banner_quality_value(&c, m_ru), "авто");
        assert_eq!(banner_quality_value(&c, m_el), "αυτόματο");

        c.quality_explicit = true;
        assert_eq!(banner_quality_value(&c, m_en), "85");

        c.quality = 75;
        assert_eq!(banner_quality_value(&c, m_en), "75");
    }

    struct TempTestDir(PathBuf);

    impl TempTestDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "seamaestro_max_it_{}_{}_{:08x}",
                tag,
                std::process::id(),
                fastrand::u32(..)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempTestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_noisy_png(path: &Path, w: u32, h: u32, seed: u64) {
        let mut img = image::RgbImage::new(w, h);
        let mut state = seed | 1;
        for (x, y, px) in img.enumerate_pixels_mut() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let n1 = ((state >> 33) & 0xFF) as u8;
            let n2 = ((state >> 25) & 0xFF) as u8;
            let n3 = ((state >> 17) & 0xFF) as u8;
            let gx = ((x * 255) / w.max(1)) as u8;
            let gy = ((y * 255) / h.max(1)) as u8;
            *px = image::Rgb([
                gx.wrapping_add(n1 / 2),
                gy.wrapping_add(n2 / 2),
                gx.wrapping_add(gy).wrapping_add(n3 / 2),
            ]);
        }
        img.save_with_format(path, image::ImageFormat::Png).unwrap();
    }

    fn measure_jpeg_size(input: &Path, cfg: &Config) -> u64 {
        let tmp = TempTestDir::new("measure");
        let staged = tmp.path().join("m.jpg");
        let final_p = tmp.path().join("f.jpg");
        process_image_staged(input, &final_p, &staged, cfg, None)
            .unwrap()
            .out_bytes
    }

    fn ok_final_path(outcome: &TaskOutcome) -> &Path {
        match outcome {
            TaskOutcome::Ok(e) => &e.final_path,
            TaskOutcome::Err(err) => panic!("expected Ok TaskOutcome, got Err: {err}"),
        }
    }

    fn run_engine_in_dir(
        dir: &Path,
        tasks: &[(PathBuf, PathBuf)],
        cfg: &Config,
        max_bytes: u64,
    ) -> MaxEngineResult {
        let staging = max_size::StagingDir::create_near(dir).unwrap();
        let staging_path = staging.path().to_path_buf();
        let res = run_max_engine(tasks, &staging_path, cfg, max_bytes, 2, &None);
        let leftover: Vec<_> = fs::read_dir(&staging_path)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert!(
            leftover.is_empty(),
            "staging dir must have no leftover files before drop, found {:?}",
            leftover
        );
        drop(staging);
        assert!(!staging_path.exists(), "staging dir must be cleaned up on drop");
        res
    }

    #[test]
    fn max_engine_fits_on_first_pass_with_zero_extra_passes() {
        let dir = TempTestDir::new("pass1");
        let input = dir.path().join("photo.png");
        make_noisy_png(&input, 900, 700, 101);

        let mut cfg = config_default();
        cfg.max_bytes = Some(2_000_000);
        let output = compute_output_path(&input, &cfg, &dir.path().join("out"), None);

        let res = run_engine_in_dir(dir.path(), &[(input, output.clone())], &cfg, 2_000_000);
        assert!(res.limit_met);
        assert_eq!(res.passes, 1, "must finish in a single pass with zero overhead");
        assert_eq!(res.ok_count, 1);
        assert_eq!(res.error_count, 0);
        assert_eq!(res.applied_quality, None);
        assert_eq!(res.applied_cap, None);
        assert!(res.out_total <= 2_000_000);

        let actual = ok_final_path(&res.entries[0]);
        let fname = actual.file_name().unwrap().to_string_lossy();
        assert_eq!(fname, "photo_q85.jpg");
        assert!(!fname.contains("_max"));
        assert_eq!(fs::metadata(actual).unwrap().len(), res.out_total);

        let decoded = image::open(actual).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (900, 700));
    }

    #[test]
    fn max_engine_fits_via_quality_reduction_without_resizing() {
        let dir = TempTestDir::new("quality_only");
        let input = dir.path().join("photo.png");
        let output = dir.path().join("out").join("photo_q85.jpg");
        make_noisy_png(&input, 1000, 800, 202);

        let mut cfg85 = config_default();
        cfg85.quality = 85;
        let size_85 = measure_jpeg_size(&input, &cfg85);

        let mut cfg60 = config_default();
        cfg60.quality = 60;
        let size_60 = measure_jpeg_size(&input, &cfg60);
        assert!(size_60 < size_85, "q60 ({size_60}) must be smaller than q85 ({size_85})");

        let limit = (size_85 + size_60) / 2;
        let mut cfg = config_default();
        cfg.max_bytes = Some(limit);

        let res = run_engine_in_dir(dir.path(), &[(input, output)], &cfg, limit);
        assert!(res.limit_met, "expected quality drop alone to fit {} <= {}", res.out_total, limit);
        assert!(res.out_total <= limit);
        assert!(res.applied_quality.is_some_and(|q| (60..85).contains(&q)));
        assert_eq!(res.applied_cap, None, "must not downscale when quality drop suffices");
        assert!(res.passes <= 3, "expected at most 2 quality passes after pass 0, got {}", res.passes);

        let actual = ok_final_path(&res.entries[0]);
        let fname = actual.file_name().unwrap().to_string_lossy();
        assert_eq!(fname, format!("photo_q{}.jpg", res.applied_quality.unwrap()));
        let decoded = image::open(actual).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (1000, 800));
    }

    #[test]
    fn max_engine_explicit_quality_never_drops_quality_and_only_resizes() {
        let dir = TempTestDir::new("explicit_q");
        let input = dir.path().join("photo.png");
        let output = dir.path().join("out").join("photo_q85.jpg");
        make_noisy_png(&input, 1400, 1000, 303);

        let mut cfg = config_default();
        cfg.quality = 85;
        cfg.quality_explicit = true;
        let size_85 = measure_jpeg_size(&input, &cfg);
        let limit = size_85 / 2;
        cfg.max_bytes = Some(limit);

        let res = run_engine_in_dir(dir.path(), &[(input, output)], &cfg, limit);
        assert!(res.limit_met, "expected resize to fit {} <= {}", res.out_total, limit);
        assert!(res.out_total <= limit);
        assert_eq!(res.applied_quality, None, "explicit quality must never be lowered");
        assert!(res.applied_cap.is_some_and(|c| (500..1400).contains(&c)));

        let actual = ok_final_path(&res.entries[0]);
        let fname = actual.file_name().unwrap().to_string_lossy();
        assert_eq!(fname, format!("photo_l{}_q85.jpg", res.applied_cap.unwrap()));
        let decoded = image::open(actual).unwrap();
        let long = decoded.width().max(decoded.height());
        assert!((max_size::MIN_LONG_SIDE..1400).contains(&long));
        assert!(long <= res.applied_cap.unwrap());
    }

    #[test]
    fn max_engine_mixed_batch_keeps_small_images_untouched_and_shrinks_large_ones() {
        let dir = TempTestDir::new("mixed_batch");
        let small_in = dir.path().join("small.png");
        let large_in = dir.path().join("large.png");
        let small_out = dir.path().join("out").join("small_q85.jpg");
        let large_out = dir.path().join("out").join("large_q85.jpg");
        make_noisy_png(&small_in, 550, 400, 404);
        make_noisy_png(&large_in, 1800, 1200, 505);

        let mut cfg = config_default();
        cfg.quality = 85;
        cfg.quality_explicit = true;
        let small_sz = measure_jpeg_size(&small_in, &cfg);
        let large_sz = measure_jpeg_size(&large_in, &cfg);
        // Target lets the 550px image stay untouched while shrinking the 1800px image.
        let limit = small_sz + large_sz * 45 / 100;
        cfg.max_bytes = Some(limit);

        let tasks = vec![(small_in, small_out), (large_in, large_out)];
        let res = run_engine_in_dir(dir.path(), &tasks, &cfg, limit);
        assert!(res.limit_met, "mixed batch must fit: {} <= {}", res.out_total, limit);
        assert_eq!(res.ok_count, 2);
        assert!(res.out_total <= limit);

        let actual_small = ok_final_path(&res.entries[0]);
        let actual_large = ok_final_path(&res.entries[1]);
        assert_eq!(
            actual_small.file_name().unwrap().to_string_lossy(),
            "small_q85.jpg",
            "untouched small file must not get l<cap> in its filename"
        );
        assert_eq!(
            actual_large.file_name().unwrap().to_string_lossy(),
            format!("large_l{}_q85.jpg", res.applied_cap.unwrap()),
            "resized large file must get l<cap> in its filename"
        );

        let small_dec = image::open(actual_small).unwrap();
        assert_eq!(
            (small_dec.width(), small_dec.height()),
            (550, 400),
            "small image below cap_long_side must not be resized"
        );

        let large_dec = image::open(actual_large).unwrap();
        let large_long = large_dec.width().max(large_dec.height());
        assert!((550..1800).contains(&large_long), "large image must shrink, got {large_long}");
    }

    #[test]
    fn max_engine_unreachable_limit_saves_smallest_result_and_marks_exceeded() {
        let dir = TempTestDir::new("unreachable");
        let input = dir.path().join("photo.png");
        let output = dir.path().join("out").join("photo_q85.jpg");
        make_noisy_png(&input, 1200, 900, 606);

        let mut cfg = config_default();
        let baseline = measure_jpeg_size(&input, &cfg);
        let limit = 1_000; // 1 KB — impossible
        cfg.max_bytes = Some(limit);

        let res = run_engine_in_dir(dir.path(), &[(input, output)], &cfg, limit);
        assert!(!res.limit_met, "1 KB limit must report limit_met == false");
        assert_eq!(res.ok_count, 1);
        assert_eq!(res.error_count, 0);
        assert!(res.out_total > limit);
        assert!(
            res.out_total < baseline,
            "must save smallest achieved result ({}) rather than heavy pass 0 ({})",
            res.out_total,
            baseline
        );
        let actual = ok_final_path(&res.entries[0]);
        assert_eq!(actual.file_name().unwrap().to_string_lossy(), "photo_l500_q60.jpg");
        assert_eq!(fs::metadata(actual).unwrap().len(), res.out_total);
        assert_eq!(res.applied_quality, Some(60));
        assert_eq!(res.applied_cap, Some(max_size::MIN_LONG_SIDE));

        let decoded = image::open(actual).unwrap();
        assert_eq!(
            decoded.width().max(decoded.height()),
            max_size::MIN_LONG_SIDE,
            "must clamp downscale at MIN_LONG_SIDE = 500"
        );
    }

    #[test]
    fn max_engine_preserves_cover_crop_aspect_handles_single_pdf_and_corrupt_sibling() {
        // 1. Cover-crop Size::Dimensions(1200, 600) preserves 2:1 aspect when capped.
        let dir = TempTestDir::new("extras");
        let input = dir.path().join("square.png");
        let out_crop = dir.path().join("out").join("square_1200x600_q85.jpg");
        make_noisy_png(&input, 1400, 1400, 707);

        let mut cfg = config_default();
        cfg.target_size = Some(Size::Dimensions(1200, 600));
        cfg.quality = 85;
        cfg.quality_explicit = true;
        let base_crop_sz = measure_jpeg_size(&input, &cfg);
        let limit = base_crop_sz / 2;
        cfg.max_bytes = Some(limit);

        let res = run_engine_in_dir(dir.path(), &[(input.clone(), out_crop)], &cfg, limit);
        assert!(res.limit_met);
        let actual_crop = ok_final_path(&res.entries[0]);
        let (exp_w, exp_h) = max_size::cap_dimensions(1200, 600, res.applied_cap.unwrap());
        assert_eq!(
            actual_crop.file_name().unwrap().to_string_lossy(),
            format!("square_{}x{}_q85.jpg", exp_w, exp_h)
        );
        let dec = image::open(actual_crop).unwrap();
        assert!(dec.width() < 1200 && dec.width() >= max_size::MIN_LONG_SIDE);
        assert!(
            (dec.width() as i32 - dec.height() as i32 * 2).abs() <= 2,
            "2:1 cover-crop aspect ratio must be preserved, got {}x{}",
            dec.width(),
            dec.height()
        );

        // 2. Single-file --format pdf works with --max.
        let out_pdf = dir.path().join("out").join("square_q85.pdf");
        let mut pdf_cfg = config_default();
        pdf_cfg.format = ImageFormat::Pdf;
        pdf_cfg.max_bytes = Some(80_000);
        let res_pdf = run_engine_in_dir(dir.path(), &[(input.clone(), out_pdf)], &pdf_cfg, 80_000);
        assert!(res_pdf.limit_met, "single PDF must fit: {} <= 80000", res_pdf.out_total);
        let actual_pdf = ok_final_path(&res_pdf.entries[0]);
        let pdf_bytes = fs::read(actual_pdf).unwrap();
        assert!(pdf_bytes.starts_with(b"%PDF-"), "output must be a valid PDF");

        // 3. Corrupt sibling fails without breaking optimization of valid file.
        let corrupt = dir.path().join("broken.jpg");
        fs::write(&corrupt, b"not a valid image at all").unwrap();
        let out_valid = dir.path().join("out").join("square_q85.jpg");
        let out_broken = dir.path().join("out").join("broken_q85.jpg");
        let mut mix_cfg = config_default();
        mix_cfg.max_bytes = Some(150_000);
        let res_mix = run_engine_in_dir(
            dir.path(),
            &[(input, out_valid), (corrupt, out_broken.clone())],
            &mix_cfg,
            150_000,
        );
        assert_eq!(res_mix.ok_count, 1);
        assert_eq!(res_mix.error_count, 1);
        assert!(res_mix.limit_met);
        let actual_valid = ok_final_path(&res_mix.entries[0]);
        assert!(actual_valid.exists());
        assert!(!out_broken.exists());
    }

    #[test]
    fn max_engine_replaces_w800_suffix_with_cap_and_handles_collisions_and_explicit_output() {
        // 1. --size w800 + compression replaces _w800 with _l<cap>.
        let dir = TempTestDir::new("w800_rename");
        let input = dir.path().join("banner.png");
        make_noisy_png(&input, 1200, 900, 808);

        let mut cfg = config_default();
        cfg.target_size = Some(Size::Width(800));
        cfg.quality = 85;
        cfg.quality_explicit = true;
        let base_sz = measure_jpeg_size(&input, &cfg);
        let limit = base_sz * 55 / 100;
        cfg.max_bytes = Some(limit);

        let out_dir = dir.path().join("out");
        let planned = compute_output_path(&input, &cfg, &out_dir, None);
        assert_eq!(planned.file_name().unwrap().to_string_lossy(), "banner_w800_q85.jpg");

        let res = run_engine_in_dir(dir.path(), &[(input.clone(), planned.clone())], &cfg, limit);
        assert!(res.limit_met);
        let cap = res.applied_cap.expect("w800 image must be capped further");
        assert!(cap < 800, "cap must be strictly smaller than 800, got {cap}");
        let actual = ok_final_path(&res.entries[0]);
        let fname = actual.file_name().unwrap().to_string_lossy();
        assert_eq!(fname, format!("banner_l{}_q85.jpg", cap));
        assert!(!fname.contains("w800"));
        assert!(!planned.exists(), "old w800 filename must not be written");

        // 2. Collision deduplication for two inputs sharing stem (same.jpg + same.png -> .jpg)
        //    plus a pre-existing file on disk.
        let dir_col = TempTestDir::new("stem_collision");
        let in_png = dir_col.path().join("same.png");
        let in_bmp = dir_col.path().join("same.bmp");
        make_noisy_png(&in_png, 1200, 900, 901);
        let img2 = image::open(&in_png).unwrap();
        img2.save_with_format(&in_bmp, image::ImageFormat::Bmp).unwrap();

        let mut col_cfg = config_default();
        col_cfg.max_bytes = Some(1_000); // forces both to l500_q60
        let col_out_dir = dir_col.path().join("out");
        fs::create_dir_all(&col_out_dir).unwrap();
        // Pre-existing file on disk occupies the primary target name.
        let pre_existing = col_out_dir.join("same_l500_q60.jpg");
        fs::write(&pre_existing, b"keep-me").unwrap();

        let tasks = vec![
            (in_png, col_out_dir.join("same_q85.jpg")),
            (in_bmp, col_out_dir.join("same_1_q85.jpg")),
        ];
        let res_col = run_engine_in_dir(dir_col.path(), &tasks, &col_cfg, 1_000);
        assert_eq!(res_col.ok_count, 2);
        let p0 = ok_final_path(&res_col.entries[0]);
        let p1 = ok_final_path(&res_col.entries[1]);
        assert_eq!(p0.file_name().unwrap().to_string_lossy(), "same_1_l500_q60.jpg");
        assert_eq!(p1.file_name().unwrap().to_string_lossy(), "same_2_l500_q60.jpg");
        assert_eq!(fs::read(&pre_existing).unwrap(), b"keep-me", "pre-existing file must not be overwritten");

        // 3. Explicit single-file --output must keep its exact filename even after multi-pass compression.
        let explicit_out = dir.path().join("custom_exact.jpg");
        let mut exp_cfg = config_default();
        exp_cfg.output = Some(explicit_out.to_string_lossy().into_owned());
        exp_cfg.output_is_dir = false;
        exp_cfg.max_bytes = Some(1_000);
        let res_exp = run_engine_in_dir(dir.path(), &[(input, explicit_out.clone())], &exp_cfg, 1_000);
        assert_eq!(res_exp.ok_count, 1);
        assert_eq!(ok_final_path(&res_exp.entries[0]), explicit_out.as_path());
        assert!(explicit_out.exists());
    }

    fn merge_entries_for_root(root: &Path, files: &[PathBuf]) -> Vec<InputEntry> {
        files
            .iter()
            .map(|f| InputEntry {
                file: f.clone(),
                root: root.to_path_buf(),
                direct_file: false,
            })
            .collect()
    }

    fn run_merge_engine_in_dir(
        dir: &Path,
        entries: &[InputEntry],
        cfg: &Config,
        max_bytes: u64,
    ) -> MaxMergeResult {
        let (specs, _, _) = plan_merge_groups(entries, cfg).unwrap();
        let staging = max_size::StagingDir::create_near(dir).unwrap();
        let staging_path = staging.path().to_path_buf();
        let res = run_max_merge_engine(&specs, &staging_path, cfg, max_bytes, &None);
        let leftover: Vec<_> = fs::read_dir(&staging_path)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert!(
            leftover.is_empty(),
            "merge staging dir must have no leftover files before drop, found {:?}",
            leftover
        );
        drop(staging);
        assert!(!staging_path.exists(), "merge staging dir must be cleaned up on drop");
        res
    }

    fn measure_merge_group_bytes(entries: &[InputEntry], cfg: &Config) -> Vec<u64> {
        let tmp = TempTestDir::new("measure_merge");
        let mut c = cfg.clone();
        c.output = Some(tmp.path().join("m_out").to_string_lossy().into_owned());
        let res = run_merge_engine_in_dir(tmp.path(), entries, &c, u64::MAX);
        res.groups.iter().map(|g| g.pdf_bytes).collect()
    }

    fn assert_valid_pdf_with_pages(path: &Path, expected_pages: usize) -> Vec<u8> {
        let bytes = fs::read(path).expect("PDF must exist on disk");
        assert!(bytes.starts_with(b"%PDF-"), "missing PDF header: {}", path.display());
        assert!(bytes.ends_with(b"%%EOF\n"), "missing PDF EOF: {}", path.display());
        let text = String::from_utf8_lossy(&bytes);
        let needle = format!("/Count {}", expected_pages);
        assert!(text.contains(&needle), "expected {needle} in {}", path.display());
        bytes
    }

    #[test]
    fn max_merge_multifolder_fits_on_first_pass() {
        let dir = TempTestDir::new("merge_pass1");
        let root = dir.path().join("Trip");
        let a = root.join("AlbumA");
        let b = root.join("AlbumB");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();

        let f1 = a.join("01.png");
        let f2 = a.join("02.png");
        let f3 = b.join("01.png");
        let f4 = b.join("02.png");
        make_noisy_png(&f1, 600, 450, 11);
        make_noisy_png(&f2, 600, 450, 12);
        make_noisy_png(&f3, 600, 450, 13);
        make_noisy_png(&f4, 600, 450, 14);

        let entries = merge_entries_for_root(&root, &[f1, f2, f3, f4]);
        let mut cfg = config_default();
        cfg.merge = true;
        cfg.format = ImageFormat::Pdf;
        cfg.max_bytes = Some(5_000_000);
        cfg.output = Some(dir.path().join("out").to_string_lossy().into_owned());

        let res = run_merge_engine_in_dir(dir.path(), &entries, &cfg, 5_000_000);
        assert!(res.limit_met);
        assert_eq!(res.passes, 1, "must finish on pass 0 with zero extra passes");
        assert_eq!(res.ok_pdfs, 2);
        assert_eq!(res.ok_pages, 4);
        assert!(res.error_list.is_empty());
        assert_eq!(res.applied_quality, None);
        assert_eq!(res.applied_cap, None);

        let mut disk_sum = 0u64;
        for g in &res.groups {
            let bytes = assert_valid_pdf_with_pages(&g.final_path, 2);
            assert!(g.display_name.ends_with("_Merged_q85.pdf"), "got {}", g.display_name);
            assert!(!g.display_name.contains("_max"), "must not contain _max: {}", g.display_name);
            disk_sum += bytes.len() as u64;
        }
        assert_eq!(disk_sum, res.out_total);
        assert!(disk_sum <= 5_000_000);
    }

    #[test]
    fn max_merge_multifolder_fits_via_quality_only_without_resizing() {
        let dir = TempTestDir::new("merge_quality");
        let root = dir.path().join("Batch");
        let a = root.join("DirA");
        let b = root.join("DirB");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();

        let f1 = a.join("01.png");
        let f2 = a.join("02.png");
        let f3 = b.join("01.png");
        let f4 = b.join("02.png");
        make_noisy_png(&f1, 900, 700, 21);
        make_noisy_png(&f2, 900, 700, 22);
        make_noisy_png(&f3, 900, 700, 23);
        make_noisy_png(&f4, 900, 700, 24);

        let entries = merge_entries_for_root(&root, &[f1, f2, f3, f4]);

        let mut cfg85 = config_default();
        cfg85.merge = true;
        cfg85.format = ImageFormat::Pdf;
        cfg85.quality = 85;
        let total_85: u64 = measure_merge_group_bytes(&entries, &cfg85).into_iter().sum();

        let mut cfg60 = cfg85.clone();
        cfg60.quality = 60;
        let total_60: u64 = measure_merge_group_bytes(&entries, &cfg60).into_iter().sum();
        assert!(total_60 < total_85, "q60 ({total_60}) must be smaller than q85 ({total_85})");

        let limit = (total_85 + total_60) / 2;
        let mut cfg = cfg85;
        cfg.max_bytes = Some(limit);
        cfg.output = Some(dir.path().join("out").to_string_lossy().into_owned());

        let res = run_merge_engine_in_dir(dir.path(), &entries, &cfg, limit);
        assert!(res.limit_met, "quality-only merge must fit: {} <= {}", res.out_total, limit);
        assert_eq!(res.ok_pdfs, 2);
        assert!(res.applied_quality.is_some_and(|q| (60..85).contains(&q)));
        assert_eq!(res.applied_cap, None, "must not resize when quality drop suffices");

        let mut disk_sum = 0u64;
        let expected_q_suffix = format!("_Merged_q{}.pdf", res.applied_quality.unwrap());
        for g in &res.groups {
            let bytes = assert_valid_pdf_with_pages(&g.final_path, 2);
            assert!(
                g.display_name.ends_with(&expected_q_suffix),
                "expected suffix {expected_q_suffix}, got {}",
                g.display_name
            );
            let text = String::from_utf8_lossy(&bytes);
            assert!(text.contains("/Width 900 /Height 700"), "resolution must stay 900x700");
            disk_sum += bytes.len() as u64;
            for p in &g.pages {
                if let MergePageOutcome::Ok(meta) = p {
                    assert_eq!((meta.width, meta.height), (900, 700));
                }
            }
        }
        assert_eq!(disk_sum, res.out_total);
        assert!(disk_sum <= limit);
    }

    #[test]
    fn max_merge_explicit_quality_reuses_small_folder_and_shrinks_large_folder() {
        let dir = TempTestDir::new("merge_reuse");
        let root = dir.path().join("Docs");
        let small_dir = root.join("Small");
        let large_dir = root.join("Large");
        fs::create_dir_all(&small_dir).unwrap();
        fs::create_dir_all(&large_dir).unwrap();

        let s1 = small_dir.join("01.png");
        let s2 = small_dir.join("02.png");
        let l1 = large_dir.join("01.png");
        let l2 = large_dir.join("02.png");
        let l_small = large_dir.join("03_small.png");
        make_noisy_png(&s1, 520, 400, 31);
        make_noisy_png(&s2, 520, 400, 32);
        make_noisy_png(&l1, 1600, 1200, 33);
        make_noisy_png(&l2, 1600, 1200, 34);
        make_noisy_png(&l_small, 520, 400, 35);

        let entries = merge_entries_for_root(&root, &[s1, s2, l1, l2, l_small]);
        let mut cfg = config_default();
        cfg.merge = true;
        cfg.format = ImageFormat::Pdf;
        cfg.quality = 85;
        cfg.quality_explicit = true;

        let base_sizes = measure_merge_group_bytes(&entries, &cfg);
        assert_eq!(base_sizes.len(), 2);
        // Groups are sorted by path: Large (index 0) and Small (index 1).
        let large_base = base_sizes[0];
        let small_base = base_sizes[1];
        let limit = small_base + large_base * 50 / 100;

        cfg.max_bytes = Some(limit);
        cfg.output = Some(dir.path().join("out").to_string_lossy().into_owned());

        let res = run_merge_engine_in_dir(dir.path(), &entries, &cfg, limit);
        assert!(res.limit_met, "mixed merge must fit: {} <= {}", res.out_total, limit);
        assert_eq!(res.ok_pdfs, 2);
        assert_eq!(res.applied_quality, None, "explicit quality must never drop");
        assert!(
            res.applied_cap.is_some_and(|c| (520..1600).contains(&c)),
            "expected cap in 520..1600, got {:?}",
            res.applied_cap
        );
        assert!(res.reused_pdfs >= 1, "Small folder PDF must be reused intact");
        assert!(res.reused_pages >= 1, "small page inside Large PDF must be stream-reused");

        let mut disk_sum = 0u64;
        let large_suffix = format!("_Merged_l{}_q85.pdf", res.applied_cap.unwrap());
        for g in &res.groups {
            let expected = if g.display_name.contains("Large") { 3 } else { 2 };
            if g.display_name.contains("Small") {
                assert!(
                    g.display_name.ends_with("_Merged_q85.pdf"),
                    "untouched Small folder must not include l<cap>, got {}",
                    g.display_name
                );
            } else {
                assert!(
                    g.display_name.ends_with(&large_suffix),
                    "resized Large folder must include {large_suffix}, got {}",
                    g.display_name
                );
            }
            let bytes = assert_valid_pdf_with_pages(&g.final_path, expected);
            disk_sum += bytes.len() as u64;
            for p in &g.pages {
                if let MergePageOutcome::Ok(meta) = p {
                    let fname = meta.input_path.file_name().unwrap().to_string_lossy();
                    if g.display_name.contains("Small") || fname.contains("03_small") {
                        assert_eq!(
                            (meta.width, meta.height),
                            (520, 400),
                            "small pages must stay untouched"
                        );
                    } else {
                        let long = meta.width.max(meta.height);
                        assert!(
                            (520..1600).contains(&long),
                            "large pages must shrink, got {long}"
                        );
                    }
                }
            }
        }
        assert_eq!(disk_sum, res.out_total);
        assert!(disk_sum <= limit);
    }

    #[test]
    fn max_merge_mixed_vector_svg_and_large_raster_keeps_svg_vector() {
        let dir = TempTestDir::new("merge_svg_raster");
        let root = dir.path().join("Mixed");
        fs::create_dir_all(&root).unwrap();

        let svg_path = root.join("01_logo.svg");
        let svg_data = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="#224488"/><circle cx="100" cy="50" r="35" fill="#ffcc00"/></svg>"##;
        fs::write(&svg_path, svg_data).unwrap();

        let r1 = root.join("02_photo.png");
        let r2 = root.join("03_photo.png");
        make_noisy_png(&r1, 1400, 1000, 41);
        make_noisy_png(&r2, 1400, 1000, 42);

        let entries = merge_entries_for_root(&root, &[svg_path, r1, r2]);
        let mut cfg = config_default();
        cfg.merge = true;
        cfg.format = ImageFormat::Pdf;
        cfg.quality = 85;
        cfg.quality_explicit = true;

        let base_total: u64 = measure_merge_group_bytes(&entries, &cfg).into_iter().sum();
        let limit = base_total * 50 / 100;
        cfg.max_bytes = Some(limit);
        cfg.output = Some(dir.path().join("out").to_string_lossy().into_owned());

        let res = run_merge_engine_in_dir(dir.path(), &entries, &cfg, limit);
        assert!(res.limit_met, "mixed SVG+raster PDF must fit: {} <= {}", res.out_total, limit);
        assert_eq!(res.ok_pdfs, 1);
        assert_eq!(res.ok_pages, 3);

        let g = &res.groups[0];
        let bytes = assert_valid_pdf_with_pages(&g.final_path, 3);
        assert_eq!(bytes.len() as u64, res.out_total);
        assert!(res.out_total <= limit);

        match &g.pages[0] {
            MergePageOutcome::Ok(svg_meta) => {
                assert!(svg_meta.is_vector_pdf, "SVG page must remain vector");
                assert!(!svg_meta.can_resize, "vector SVG page must be fixed weight");
                assert_eq!((svg_meta.width, svg_meta.height), (200, 100));
            }
            MergePageOutcome::Err(e) => panic!("SVG page failed: {e}"),
        }
        for idx in [1, 2] {
            match &g.pages[idx] {
                MergePageOutcome::Ok(rm) => {
                    assert!(!rm.is_vector_pdf);
                    assert!(rm.width.max(rm.height) < 1400, "raster page must downscale");
                }
                MergePageOutcome::Err(e) => panic!("raster page failed: {e}"),
            }
        }
    }

    #[test]
    fn max_merge_unreachable_limit_saves_smallest_pdfs_and_handles_corrupt_group() {
        let dir = TempTestDir::new("merge_unreachable");
        let root = dir.path().join("Set");
        let g1 = root.join("Group1");
        let g2 = root.join("Group2");
        let broken = root.join("Broken");
        fs::create_dir_all(&g1).unwrap();
        fs::create_dir_all(&g2).unwrap();
        fs::create_dir_all(&broken).unwrap();

        let f1 = g1.join("a.png");
        let f2 = g2.join("b.png");
        let f_bad = broken.join("bad.jpg");
        make_noisy_png(&f1, 1200, 900, 51);
        make_noisy_png(&f2, 1200, 900, 52);
        fs::write(&f_bad, b"definitely not a valid jpeg").unwrap();

        let entries = merge_entries_for_root(&root, &[f1, f2, f_bad]);
        let mut cfg = config_default();
        cfg.merge = true;
        cfg.format = ImageFormat::Pdf;
        let baseline: u64 = measure_merge_group_bytes(&entries, &cfg).into_iter().sum();

        let limit = 1_000; // 1 KB — impossible
        cfg.max_bytes = Some(limit);
        cfg.output = Some(dir.path().join("out").to_string_lossy().into_owned());

        let res = run_merge_engine_in_dir(dir.path(), &entries, &cfg, limit);
        assert!(!res.limit_met, "1 KB limit must be reported as exceeded");
        assert_eq!(res.ok_pdfs, 2);
        assert_eq!(res.ok_pages, 2);
        assert_eq!(res.error_list.len(), 1);
        assert!(res.out_total > limit);
        assert!(
            res.out_total < baseline,
            "must save smallest achieved set ({}) instead of pass 0 ({})",
            res.out_total,
            baseline
        );
        assert_eq!(res.applied_quality, Some(60));
        assert_eq!(res.applied_cap, Some(max_size::MIN_LONG_SIDE));

        let mut disk_sum = 0u64;
        for g in &res.groups {
            if g.display_name.contains("Broken") {
                assert!(!g.final_path.exists(), "empty corrupt group must not emit a PDF");
            } else {
                let bytes = assert_valid_pdf_with_pages(&g.final_path, 1);
                disk_sum += bytes.len() as u64;
                if let MergePageOutcome::Ok(meta) = &g.pages[0] {
                    assert_eq!(meta.width.max(meta.height), max_size::MIN_LONG_SIDE);
                }
            }
        }
        assert_eq!(disk_sum, res.out_total);
    }

    #[test]
    fn format_max_summary_lines_matches_en_and_ru_for_all_combinations() {
        let en = lang::messages(lang::Lang::En);
        let ru = lang::messages(lang::Lang::Ru);

        // OK without details -> no parentheses
        assert_eq!(
            format_max_summary_lines(en, 16_800_000, 17_000_000, true, None, None),
            vec!["  ✓ Limit 17 MB: result 16.8 MB"]
        );
        assert_eq!(
            format_max_summary_lines(ru, 16_800_000, 17_000_000, true, None, None),
            vec!["  ✓ Лимит 17 MB: получилось 16.8 MB"]
        );

        // OK with quality only
        assert_eq!(
            format_max_summary_lines(en, 16_800_000, 17_000_000, true, Some(75), None),
            vec!["  ✓ Limit 17 MB: result 16.8 MB (quality 75)"]
        );
        assert_eq!(
            format_max_summary_lines(ru, 16_800_000, 17_000_000, true, Some(75), None),
            vec!["  ✓ Лимит 17 MB: получилось 16.8 MB (качество 75)"]
        );

        // OK with side only
        assert_eq!(
            format_max_summary_lines(en, 16_800_000, 17_000_000, true, None, Some(1820)),
            vec!["  ✓ Limit 17 MB: result 16.8 MB (max side 1820 px)"]
        );
        assert_eq!(
            format_max_summary_lines(ru, 16_800_000, 17_000_000, true, None, Some(1820)),
            vec!["  ✓ Лимит 17 MB: получилось 16.8 MB (сторона ≤ 1820 px)"]
        );

        // OK with both quality and side
        assert_eq!(
            format_max_summary_lines(en, 16_800_000, 17_000_000, true, Some(60), Some(1820)),
            vec!["  ✓ Limit 17 MB: result 16.8 MB (quality 60, max side 1820 px)"]
        );
        assert_eq!(
            format_max_summary_lines(ru, 16_800_000, 17_000_000, true, Some(60), Some(1820)),
            vec!["  ✓ Лимит 17 MB: получилось 16.8 MB (качество 60, сторона ≤ 1820 px)"]
        );

        // Exceeded without details -> no dangling semicolon
        assert_eq!(
            format_max_summary_lines(en, 19_400_000, 17_000_000, false, None, None),
            vec![
                "  ✗ Limit 17 MB: best 19.4 MB (+2.4 MB over limit)",
                "  ⚠ Further compression would severely degrade images. Saved the smallest result.",
            ]
        );
        assert_eq!(
            format_max_summary_lines(ru, 19_400_000, 17_000_000, false, None, None),
            vec![
                "  ✗ Лимит 17 MB: минимум 19.4 MB (+2.4 MB сверх лимита)",
                "  ⚠ Дальше сжимать нельзя без сильной потери качества. Сохранён самый компактный вариант.",
            ]
        );

        // Exceeded with quality only
        assert_eq!(
            format_max_summary_lines(ru, 19_400_000, 17_000_000, false, Some(60), None),
            vec![
                "  ✗ Лимит 17 MB: минимум 19.4 MB (+2.4 MB сверх лимита; качество 60)",
                "  ⚠ Дальше сжимать нельзя без сильной потери качества. Сохранён самый компактный вариант.",
            ]
        );

        // Exceeded with side only
        assert_eq!(
            format_max_summary_lines(ru, 19_400_000, 17_000_000, false, None, Some(500)),
            vec![
                "  ✗ Лимит 17 MB: минимум 19.4 MB (+2.4 MB сверх лимита; сторона ≤ 500 px)",
                "  ⚠ Дальше сжимать нельзя без сильной потери качества. Сохранён самый компактный вариант.",
            ]
        );

        // Exceeded with both quality and side
        assert_eq!(
            format_max_summary_lines(en, 19_400_000, 17_000_000, false, Some(60), Some(500)),
            vec![
                "  ✗ Limit 17 MB: best 19.4 MB (+2.4 MB over limit; quality 60, max side 500 px)",
                "  ⚠ Further compression would severely degrade images. Saved the smallest result.",
            ]
        );
        assert_eq!(
            format_max_summary_lines(ru, 19_400_000, 17_000_000, false, Some(60), Some(500)),
            vec![
                "  ✗ Лимит 17 MB: минимум 19.4 MB (+2.4 MB сверх лимита; качество 60, сторона ≤ 500 px)",
                "  ⚠ Дальше сжимать нельзя без сильной потери качества. Сохранён самый компактный вариант.",
            ]
        );
    }

    #[test]
    fn multi_pool_planning_unifies_normal_and_merge_under_single_max_limit() {
        let dir = TempTestDir::new("multi_pool");
        let root_a = dir.path().join("DiskA").join("Photos");
        let root_b = dir.path().join("DiskB").join("Photos");
        fs::create_dir_all(&root_a).unwrap();
        fs::create_dir_all(&root_b).unwrap();

        let fa = root_a.join("same.png");
        let fb = root_b.join("same.png");
        make_noisy_png(&fa, 1000, 800, 81);
        make_noisy_png(&fb, 1000, 800, 82);

        // 1. Normal mode: two distinct pools keep their own output dirs and combine under one max_bytes.
        let pools = vec![
            Pool {
                key: "c:".to_string(),
                entries: vec![InputEntry {
                    file: fa.clone(),
                    root: root_a.clone(),
                    direct_file: false,
                }],
            },
            Pool {
                key: "d:".to_string(),
                entries: vec![InputEntry {
                    file: fb.clone(),
                    root: root_b.clone(),
                    direct_file: false,
                }],
            },
        ];
        let mut cfg = config_default();
        cfg.max_bytes = Some(150_000);
        let (tasks, bases) = plan_multi_pool_tasks(&pools, &cfg).unwrap();
        assert_eq!(tasks.len(), 2);
        assert_eq!(bases.len(), 2, "each pool keeps its own output base");
        assert!(tasks[0].1.starts_with(dir.path().join("DiskA")));
        assert!(tasks[1].1.starts_with(dir.path().join("DiskB")));

        let res = run_engine_in_dir(dir.path(), &tasks, &cfg, 150_000);
        assert!(res.limit_met, "combined multi-pool total must fit: {} <= 150000", res.out_total);
        assert_eq!(res.ok_count, 2);
        let out0 = ok_final_path(&res.entries[0]);
        let out1 = ok_final_path(&res.entries[1]);
        assert!(out0.starts_with(dir.path().join("DiskA")));
        assert!(out1.starts_with(dir.path().join("DiskB")));
        assert!(out0.exists() && out1.exists());
        let actual_sum =
            fs::metadata(out0).unwrap().len() + fs::metadata(out1).unwrap().len();
        assert_eq!(actual_sum, res.out_total);
        assert!(actual_sum <= 150_000);

        // 1b. With shared --output dir, each pool relocates its tree under shared_out without mixing.
        let shared_root = dir.path().join("shared_out");
        let mut out_cfg = cfg.clone();
        out_cfg.output = Some(shared_root.to_string_lossy().into_owned());
        out_cfg.output_is_dir = true;
        let (shared_tasks, shared_bases) = plan_multi_pool_tasks(&pools, &out_cfg).unwrap();
        assert_eq!(shared_tasks.len(), 2);
        assert!(shared_tasks[0].1.starts_with(&shared_root));
        assert!(shared_tasks[1].1.starts_with(&shared_root));
        assert_ne!(
            path_key(&shared_tasks[0].1),
            path_key(&shared_tasks[1].1),
            "colliding filenames across pools must not overwrite each other"
        );
        assert_eq!(shared_bases.len(), 2, "distinct relocated pool trees keep separate output bases");
        assert!(shared_bases.iter().all(|b| b.starts_with(&shared_root)));

        // 2. Merge mode: entries from two distinct roots plan separate SeaMaestroMerged PDFs under one limit.
        let entries_merge = vec![
            InputEntry {
                file: fa,
                root: root_a,
                direct_file: false,
            },
            InputEntry {
                file: fb,
                root: root_b,
                direct_file: false,
            },
        ];
        let mut merge_cfg = config_default();
        merge_cfg.merge = true;
        merge_cfg.format = ImageFormat::Pdf;
        merge_cfg.max_bytes = Some(150_000);

        let (specs, global_out, base_map) = plan_merge_groups(&entries_merge, &merge_cfg).unwrap();
        assert!(global_out.is_none());
        assert_eq!(specs.len(), 2);
        assert_eq!(base_map.len(), 2, "each root keeps its own SeaMaestroMerged directory");
        assert!(specs[0].final_path.starts_with(dir.path().join("DiskA")));
        assert!(specs[1].final_path.starts_with(dir.path().join("DiskB")));

        let staging = max_size::StagingDir::create_near(dir.path()).unwrap();
        let staging_path = staging.path().to_path_buf();
        let res_m = run_max_merge_engine(&specs, &staging_path, &merge_cfg, 150_000, &None);
        let leftover: Vec<_> = fs::read_dir(&staging_path).unwrap().flatten().collect();
        assert!(leftover.is_empty(), "merge staging dir must be pruned before drop");
        drop(staging);
        assert!(res_m.limit_met, "multi-root merge must fit under single limit: {}", res_m.out_total);
        assert_eq!(res_m.ok_pdfs, 2);
        let pdf0 = &res_m.groups[0].final_path;
        let pdf1 = &res_m.groups[1].final_path;
        assert!(pdf0.starts_with(dir.path().join("DiskA")));
        assert!(pdf1.starts_with(dir.path().join("DiskB")));
        let pdf_sum = fs::metadata(pdf0).unwrap().len() + fs::metadata(pdf1).unwrap().len();
        assert_eq!(pdf_sum, res_m.out_total);
        assert!(pdf_sum <= 150_000);
    }

    #[test]
    fn max_engines_prune_discarded_staged_files_during_multipass_compression() {
        // 1. Normal engine multi-pass: verify discarded pass files are deleted before drop(staging).
        let dir = TempTestDir::new("prune_multipass");
        let input = dir.path().join("big.png");
        make_noisy_png(&input, 1400, 1000, 911);

        let mut cfg = config_default();
        cfg.max_bytes = Some(1_000); // triggers quality + resize passes
        let planned = compute_output_path(&input, &cfg, &dir.path().join("out"), None);

        let staging = max_size::StagingDir::create_near(dir.path()).unwrap();
        let res = run_max_engine(&[(input.clone(), planned)], staging.path(), &cfg, 1_000, 2, &None);
        assert!(res.passes >= 2, "expected multi-pass compression, got {} passes", res.passes);
        let remaining: Vec<_> = fs::read_dir(staging.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert!(
            remaining.is_empty(),
            "discarded staged files must be pruned before drop, remaining: {:?}",
            remaining
        );
        drop(staging);

        // 2. Merge engine multi-pass: verify discarded staged PDFs are deleted before drop(staging).
        let root = dir.path().join("MergePrune");
        fs::create_dir_all(&root).unwrap();
        let m1 = root.join("01.png");
        let m2 = root.join("02.png");
        make_noisy_png(&m1, 1400, 1000, 912);
        make_noisy_png(&m2, 1400, 1000, 913);
        let entries = merge_entries_for_root(&root, &[m1, m2]);

        let mut mcfg = config_default();
        mcfg.merge = true;
        mcfg.format = ImageFormat::Pdf;
        mcfg.max_bytes = Some(1_000);
        mcfg.output = Some(dir.path().join("merge_out").to_string_lossy().into_owned());
        let (specs, _, _) = plan_merge_groups(&entries, &mcfg).unwrap();

        let m_staging = max_size::StagingDir::create_near(dir.path()).unwrap();
        let m_res = run_max_merge_engine(&specs, m_staging.path(), &mcfg, 1_000, &None);
        assert!(m_res.passes >= 2, "expected multi-pass merge, got {} passes", m_res.passes);
        let m_remaining: Vec<_> = fs::read_dir(m_staging.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert!(
            m_remaining.is_empty(),
            "discarded merge staged PDFs must be pruned before drop, remaining: {:?}",
            m_remaining
        );
        drop(m_staging);
    }

    #[test]
    fn dev9_rgb8_reserves_sharpen_at_admission_and_after_scan() {
        let mut cfg = config_default();
        cfg.sharpen = true;
        cfg.format = ImageFormat::Jpeg;
        let dims = (4000, 3000);
        let jpeg = [0xff, 0xd8, 0xff, 0xe0];
        let bytes = 4000 * 3000u64;
        let initial = |c: &Config| compute_need_inner(&jpeg, 4000, 3000, 4000, 3000, dims, false, c);
        assert_eq!(initial(&cfg), bytes * 7);
        cfg.scan = true;
        cfg.crop = true;
        assert_eq!(initial(&cfg), bytes * 11);
        assert_eq!(post_decode_stage_need(dims, dims, 3, false, &cfg), bytes * 7);
        cfg.grayscale = true;
        assert_eq!(sharpen_peak(4000, 3000, 3, false, &cfg), bytes * 5);
    }

    #[test]
    fn dev9_crop_accounts_for_source_conversion_and_warp() {
        let mut cfg = config_default();
        cfg.crop = true;
        for (bpp, alpha, expected) in [(1, false, 7), (3, false, 6), (4, true, 8), (6, false, 12), (8, true, 16)] {
            let reserve = crop_reserve((800, 600), bpp, alpha, &cfg, u64::MAX);
            assert_eq!(reserve, 480000 * expected);
        }
        assert_eq!(crop_reserve((u32::MAX, u32::MAX), 8, true, &cfg, 4096), 4096);
        cfg.crop = false;
        assert_eq!(crop_reserve((800, 600), 3, false, &cfg, u64::MAX), 0);
    }

    #[test]
    fn dev9_memory_pressure_does_not_call_the_total_budget_free() {
        assert_eq!(mem_too_large_err(32 << 20, 128 << 20).to_string(), msg().err_memory_pressure);
        let too_big = mem_too_large_err(512 << 20, 128 << 20).to_string();
        assert!(too_big.contains("512") && too_big.contains("128"));
    }

    #[test]
    fn dev8_scan_reserves_the_full_source_before_resize_and_caps_only_the_filter() {
        let mut cfg = config_default();
        cfg.scan = true;
        cfg.grayscale = true;
        cfg.target_size = Some(Size::LongEdge(1500));
        let dims = (6240, 4160);
        let pixels = 6240 * 4160u64;
        assert_eq!(scan_reserve(dims, false, false, &cfg, u64::MAX), pixels * 11);
        assert_eq!(scan_reserve(dims, false, false, &cfg, 1000), 1000);
        let jpeg = [0xff, 0xd8, 0xff, 0xe0];
        let need = |c| compute_need_inner(&jpeg, 6240, 4160, 6240, 4160, dims, false, c);
        assert!(need(&cfg) >= (pixels * 11).min(mem_budget().total() - jpeg.len() as u64));
        cfg.format = ImageFormat::Png;
        assert_eq!(scan_reserve(dims, true, true, &cfg, u64::MAX), pixels * 24);
        assert_eq!(scan_reserve((u32::MAX, u32::MAX), true, true, &cfg, 500), 500);
        cfg.scan = false;
        assert_eq!(scan_reserve(dims, false, true, &cfg, u64::MAX), 0);
    }

    #[test]
    fn dev8_source_cache_matches_disk_after_grayscale_flatten_and_alpha_resize() {
        use image::ColorType::*;
        let dir = TempTestDir::new("cached_effects");
        let input = dir.path().join("sample.png");
        image::RgbaImage::from_fn(257, 155, |x, y| {
            image::Rgba([x as u8, (y * 3) as u8, (x + y) as u8, (x ^ y) as u8])
        }).save(&input).unwrap();
        for (bw, bg, format, expected) in [
            (true, None, ImageFormat::Jpeg, L8),
            (false, Some("red"), ImageFormat::Jpeg, Rgb8),
            (false, None, ImageFormat::Png, Rgba8),
        ] {
            let path = |name| dir.path().join(format!("{expected:?}-{name}"));
            let mut cfg = config_default();
            cfg.quality_explicit = true;
            cfg.grayscale = bw;
            cfg.bg_color = bg.map(String::from);
            cfg.format = format;
            cfg.target_size = Some(Size::LongEdge(211));
            let cache = Stage4Cache { point: CachePoint::BeforeResize, ..Stage4Cache::new(mem_budget()) };
            let first = process_image_staged_with_cache(
                &input, &path("dest"), &path("first"), &cfg, None, Some((&cache, 0)), Some(&cache),
            ).unwrap();
            {
                let cached = cache.get_borrow(&0).unwrap();
                let image = &cached.decoded().img;
                assert_eq!(image.color(), expected);
                if bg.is_some() {
                    assert_eq!(image.as_rgb8().unwrap().get_pixel(0, 0).0, [255, 0, 0]);
                }
            }
            cfg.target_size = Some(Size::LongEdge(137));
            encode_staged_from_cache(&first, &path("hit"), &cfg, &cache, 0, Some(137)).unwrap().unwrap();
            process_image_staged(&input, &path("dest"), &path("disk"), &cfg, Some(137)).unwrap();
            assert_eq!(fs::read(path("hit")).unwrap(), fs::read(path("disk")).unwrap());
        }
    }

    #[test]
    fn dev7_source_quota_accounts_for_capacity_and_releases_on_eviction() {
        use image::{ColorType::*, DynamicImage};
        for color in [L8, La8, Rgb8, Rgba8, L16, La16, Rgb16, Rgba16, Rgb32F, Rgba32F] {
            let img = DynamicImage::new(37, 19, color);
            assert_eq!(raster_storage(&img), 37 * 19 * u64::from(color.bytes_per_pixel()));
        }
        let budget = MemBudget::new_for_test(16_000);
        let cache = Stage4Cache { point: CachePoint::BeforeResize, ..Stage4Cache::new(&budget) };
        let mut buf = Vec::<u16>::with_capacity(3000);
        buf.resize(30, 0);
        let oversized = DynamicImage::ImageRgb16(image::ImageBuffer::from_raw(5, 2, buf).unwrap());
        assert!(!cache.try_insert_parts(0, oversized, None, None, None));
        assert_eq!(budget.used(), 0);
        assert!(cache.try_insert_parts(1, DynamicImage::new(10, 25, Rgba16), None, None, None));
        assert_eq!(budget.used(), 2000);
        assert!(cache.evict_one());
        assert_eq!(budget.used(), 0);
        assert!(cache.dims(&1).is_none());
    }

    #[test]
    fn dev7_fixed_quality_restarts_each_cap_from_the_unscaled_source() {
        let dir = TempTestDir::new("source_cache");
        let path = |name| dir.path().join(name);
        let input = path("noise.png");
        make_noisy_png(&input, 913, 691, 711);
        let mut cfg = config_default();
        cfg.quality_explicit = true;
        cfg.target_size = Some(Size::LongEdge(731));
        assert!(!stage4_cache_enabled(&cfg));
        let cache = Stage4Cache { point: CachePoint::BeforeResize, ..Stage4Cache::new(mem_budget()) };
        let first = process_image_staged_with_cache(
            &input, &path("dest.jpg"), &path("pass0.jpg"), &cfg, None, Some((&cache, 0)), Some(&cache),
        ).unwrap();
        assert_eq!(cache.dims(&0), Some((913, 691)));
        for cap in [526, 601] {
            cfg.target_size = Some(Size::LongEdge(cap));
            let out = dir.path().join(format!("hit-{cap}.jpg"));
            let disk = dir.path().join(format!("reference-{cap}.jpg"));
            let hit = encode_staged_from_cache(&first, &out, &cfg, &cache, 0, Some(cap)).unwrap().unwrap();
            let direct = process_image_staged(&input, &path("dest.jpg"), &disk, &cfg, Some(cap)).unwrap();
            assert_eq!((hit.out_w, hit.out_h), (direct.out_w, direct.out_h));
            assert_eq!(fs::read(out).unwrap(), fs::read(disk).unwrap());
        }
        assert!(cache.evict_one());
        assert!(encode_staged_from_cache(&first, &path("missing.jpg"), &cfg, &cache, 0, Some(601)).unwrap().is_none());
    }

    #[test]
    fn stage4_cache_enforces_quota_shrinks_permit_and_releases_budget_on_drop() {
        let budget = MemBudget::new_for_test(400_000);
        // Default quota is budget.total() / 4 = 100_000 bytes.
        let cache: Stage4Cache<'_, usize> = Stage4Cache::new(&budget);

        // Simulate Pass 0 holding a larger encode permit (180_000) before moving into cache.
        assert!(budget.acquire(180_000));
        let permit0 = MemPermit { budget: &budget, need: 180_000 };
        let img0 = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(100, 100, image::Rgb([11, 22, 33])));
        let icc0 = Some(vec![7u8; 1_000]);
        let exif0 = Some(vec![9u8; 500]);
        // Weight = 100*100*4 + 1000 + 500 = 41_500.
        assert!(cache.try_insert_parts(0, img0, icc0.clone(), exif0.clone(), Some(permit0)));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.used_bytes(), 41_500);
        assert_eq!(budget.used(), 41_500, "permit must shrink to exact cached frame weight");

        // Second frame (weight = 40_000) fits in remaining quota (41_500 + 40_000 = 81_500 <= 100_000).
        let img1 = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(100, 100, image::Rgb([44, 55, 66])));
        assert!(cache.try_insert_parts(1, img1, None, None, None));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.used_bytes(), 81_500);
        assert_eq!(budget.used(), 81_500);

        // Third frame (weight = 40_000) exceeds quota (121_500 > 100_000) -> rejected and permit released.
        assert!(budget.acquire(60_000));
        let permit2 = MemPermit { budget: &budget, need: 60_000 };
        let img2 = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(100, 100, image::Rgb([77, 88, 99])));
        assert!(!cache.try_insert_parts(2, img2, None, None, Some(permit2)));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.used_bytes(), 81_500);
        assert_eq!(budget.used(), 81_500, "rejected frame must release its existing permit");

        // Borrow verifies zero-copy read and hit counting.
        {
            let borrow = cache.get_borrow(&0).expect("entry 0 must be cached");
            assert_eq!(borrow.decoded().img.width(), 100);
            assert_eq!(borrow.decoded().icc, icc0);
            assert_eq!(borrow.decoded().exif, exif0);
        }
        assert_eq!(cache.hits(), 1);
        assert!(cache.get_borrow(&2).is_none());

        // Dropping the local cache must return MemBudget usage to 0.
        drop(cache);
        assert_eq!(budget.used(), 0, "dropping Stage4Cache must release all MemPermits");
    }

    #[test]
    fn stage4_cache_trim_and_evict_prevent_deadlock_under_tight_budget() {
        // 1. Proactive trim_for_headroom frees cached frames before Stage 4 acquires encode_need.
        let budget = MemBudget::new_for_test(100_000);
        let cache: Stage4Cache<'_, usize> = Stage4Cache::new_with_quota(&budget, 30_000);
        let img_a = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(50, 50, image::Rgb([1, 2, 3])));
        let img_b = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(50, 50, image::Rgb([4, 5, 6])));
        assert!(cache.try_insert_parts(0, img_a, None, None, None)); // 10_000
        assert!(cache.try_insert_parts(1, img_b, None, None, None)); // 10_000
        assert_eq!(budget.used(), 20_000);

        // Need 92_000 out of 100_000 -> headroom leaves max 8_000 for cache -> both 10_000 frames evicted.
        cache.trim_for_headroom(92_000);
        assert_eq!(cache.len(), 0);
        assert_eq!(budget.used(), 0);
        assert!(budget.acquire(92_000));
        drop(MemPermit { budget: &budget, need: 92_000 });
        assert_eq!(budget.used(), 0);

        // 2. Reactive acquire_with_evict under tight budget with a concurrently borrowed entry must not deadlock.
        let img_c = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(60, 50, image::Rgb([7, 8, 9])));
        let img_d = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(60, 50, image::Rgb([10, 11, 12])));
        assert!(cache.try_insert_parts(10, img_c, None, None, None)); // 12_000
        assert!(cache.try_insert_parts(11, img_d, None, None, None)); // 12_000
        assert_eq!(budget.used(), 24_000);

        let borrow_10 = cache.get_borrow(&10).expect("entry 10 must be present");
        let acquired = std::sync::Arc::new(AtomicBool::new(false));
        let acquired_clone = Arc::clone(&acquired);

        std::thread::scope(|s| {
            let budget_ref = &budget;
            let cache_ref = &cache;
            s.spawn(move || {
                let ok = budget_ref.acquire_with_evict(
                    95_000,
                    || cache_ref.cache_gen(),
                    || cache_ref.evict_one(),
                );
                assert!(ok, "acquire_with_evict must succeed once borrowed entry is released");
                acquired_clone.store(true, Ordering::SeqCst);
                drop(MemPermit { budget: budget_ref, need: 95_000 });
            });

            // Hold borrow briefly so the other thread hits the busy-entry wait path, then drop.
            std::thread::sleep(std::time::Duration::from_millis(30));
            drop(borrow_10);
        });

        assert!(acquired.load(Ordering::SeqCst));
        drop(cache);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn stage4_cache_hits_avoid_redecode_and_match_disk_encode_byte_for_byte() {
        let dir = TempTestDir::new("stage4_cache_e2e");
        let in1 = dir.path().join("photo1.png");
        let in2 = dir.path().join("photo2.png");
        make_noisy_png(&in1, 800, 600, 501);
        make_noisy_png(&in2, 800, 600, 502);

        // 1. Standard --max engine: Stage 4 quality pass hits cache and matches disk encode byte-for-byte.
        let mut cfg85 = config_default();
        cfg85.quality = 85;
        let mut cfg60 = cfg85.clone();
        cfg60.quality = 60;
        let sum85 = measure_jpeg_size(&in1, &cfg85) + measure_jpeg_size(&in2, &cfg85);
        let sum60 = measure_jpeg_size(&in1, &cfg60) + measure_jpeg_size(&in2, &cfg60);
        let limit = (sum85 + sum60) / 2;

        let mut cfg = cfg85.clone();
        cfg.max_bytes = Some(limit);
        let out_dir = dir.path().join("out_cached");
        let tasks = vec![
            (in1.clone(), compute_output_path(&in1, &cfg, &out_dir, None)),
            (in2.clone(), compute_output_path(&in2, &cfg, &out_dir, None)),
        ];

        let res = run_engine_in_dir(dir.path(), &tasks, &cfg, limit);
        assert!(res.limit_met, "Stage 4 must fit: {} <= {}", res.out_total, limit);
        assert_eq!(res.applied_cap, None, "must not resize when Stage 4 suffices");
        let q = res.applied_quality.expect("Stage 4 must adjust quality");
        assert!(
            res.stage4_cache_hits >= 2,
            "Stage 4 must encode both frames from cache, got {} hits",
            res.stage4_cache_hits
        );

        // Verify byte-for-byte identity against fresh disk decode+encode at the same quality.
        let mut disk_cfg = config_default();
        disk_cfg.quality = q;
        for (idx, src) in [&in1, &in2].iter().enumerate() {
            let cached_bytes = fs::read(ok_final_path(&res.entries[idx])).unwrap();
            let ref_staged = dir.path().join(format!("ref_{}.jpg", idx));
            let ref_final = dir.path().join(format!("ref_final_{}.jpg", idx));
            process_image_staged(src, &ref_final, &ref_staged, &disk_cfg, None).unwrap();
            let disk_bytes = fs::read(&ref_staged).unwrap();
            assert_eq!(
                cached_bytes, disk_bytes,
                "Stage 4 cached encode must be byte-for-byte identical to disk encode for file #{idx}"
            );
        }

        // 2. Fallback when quota is too small to cache anything -> 0 hits, still byte-for-byte identical.
        let tiny_cache: Stage4Cache<'static, usize> = Stage4Cache::new_with_quota(mem_budget(), 1);
        let fb_staging = max_size::StagingDir::create_near(dir.path()).unwrap();
        let p0_0 = staged_file_path(fb_staging.path(), 0, 0, "jpg");
        let e0 = process_image_staged_with_cache(
            &in1,
            &dir.path().join("fb0.jpg"),
            &p0_0,
            &cfg85,
            None,
            Some((&tiny_cache, 0)),
            Some(&tiny_cache),
        )
        .unwrap();
        assert_eq!(tiny_cache.len(), 0, "1-byte quota must reject caching");
        let base_set = CandidateSet {
            entries: vec![TaskOutcome::Ok(e0)],
            out_total: 0,
            applied_quality: None,
            applied_cap: None,
            reencode_failed: HashSet::new(),
        };
        let fb_cand = reencode_subset(
            &base_set,
            1,
            fb_staging.path(),
            "jpg",
            &[(0, disk_cfg.clone(), None)],
            2,
            &None,
            Some(&tiny_cache),
        );
        assert_eq!(tiny_cache.hits(), 0, "uncached frame must fall back to disk");
        let fb_staged = match &fb_cand.entries[0] {
            TaskOutcome::Ok(e) => &e.staged_path,
            TaskOutcome::Err(err) => panic!("fallback reencode failed: {err}"),
        };
        assert_eq!(
            fs::read(fb_staged).unwrap(),
            fs::read(ok_final_path(&res.entries[0])).unwrap(),
            "fallback disk reencode must match cached encode byte-for-byte"
        );
        drop(fb_staging);
        drop(tiny_cache);

        // 3. Stage 4 disabled (explicit quality / lossless / quality <= floor) -> cache disabled & 0 hits.
        let mut explicit_cfg = cfg85.clone();
        explicit_cfg.quality_explicit = true;
        assert!(!stage4_cache_enabled(&explicit_cfg));
        let mut png_cfg = cfg85.clone();
        png_cfg.format = ImageFormat::Png;
        assert!(!stage4_cache_enabled(&png_cfg));
        let mut floor_cfg = cfg85.clone();
        floor_cfg.quality = 60;
        assert!(!stage4_cache_enabled(&floor_cfg));

        // 4. Pass 0 immediate hit -> 0 Stage 4 hits.
        let res_pass0 = run_engine_in_dir(dir.path(), &tasks, &cfg, 10_000_000);
        assert!(res_pass0.limit_met);
        assert_eq!(res_pass0.passes, 1);
        assert_eq!(res_pass0.stage4_cache_hits, 0);

        // 5. Merge + --max Stage 4 cache hits + exact JPEG raster stream identity.
        let mroot = dir.path().join("MergeCache");
        let ma = mroot.join("DirA");
        let mb = mroot.join("DirB");
        fs::create_dir_all(&ma).unwrap();
        fs::create_dir_all(&mb).unwrap();
        let mf1 = ma.join("01.png");
        let mf2 = ma.join("02.png");
        let mf3 = mb.join("01.png");
        let mf4 = mb.join("02.png");
        make_noisy_png(&mf1, 800, 600, 511);
        make_noisy_png(&mf2, 800, 600, 512);
        make_noisy_png(&mf3, 800, 600, 513);
        make_noisy_png(&mf4, 800, 600, 514);
        let mentries = merge_entries_for_root(&mroot, &[mf1.clone(), mf2, mf3, mf4]);

        let mut m85 = config_default();
        m85.merge = true;
        m85.format = ImageFormat::Pdf;
        m85.quality = 85;
        let mut m60 = m85.clone();
        m60.quality = 60;
        let mt85: u64 = measure_merge_group_bytes(&mentries, &m85).into_iter().sum();
        let mt60: u64 = measure_merge_group_bytes(&mentries, &m60).into_iter().sum();
        let mlimit = (mt85 + mt60) / 2;

        let mut mcfg = m85;
        mcfg.max_bytes = Some(mlimit);
        mcfg.output = Some(dir.path().join("merge_cached_out").to_string_lossy().into_owned());
        let mres = run_merge_engine_in_dir(dir.path(), &mentries, &mcfg, mlimit);
        assert!(mres.limit_met);
        assert_eq!(mres.applied_cap, None);
        let mq = mres.applied_quality.expect("merge Stage 4 must adjust quality");
        assert!(
            mres.stage4_cache_hits >= 4,
            "Merge Stage 4 must encode all 4 pages from cache, got {} hits",
            mres.stage4_cache_hits
        );

        let mut ref_mcfg = config_default();
        ref_mcfg.merge = true;
        ref_mcfg.format = ImageFormat::Pdf;
        ref_mcfg.quality = mq;
        let (ref_page, _) = process_one_to_pdf_path(&mf1, &ref_mcfg).unwrap();
        let ref_jpeg = match ref_page {
            crate::pdf::PdfPage::Raster { data, .. } => data,
            _ => panic!("expected raster page"),
        };
        let pdf_bytes = fs::read(&mres.groups[0].final_path).unwrap();
        assert!(
            pdf_bytes.windows(ref_jpeg.len()).any(|w| w == ref_jpeg.as_slice()),
            "cached Merge Stage 4 PDF must contain byte-identical JPEG stream"
        );
    }

    #[test]
    fn dev17_result_labels_and_nautical_signoff() {
        use lang::Lang::*;
        for language in [En, Ru, Uk, De, Es, Fr, El, Fil] {
            let result = console_text::pdf_result(language, 3, 12);
            let heading = console_text::voyage_result(language, &result, "4s");
            assert!(heading.starts_with("🏁 ") && heading.contains("3 PDF") && heading.contains("12") && heading.ends_with("4s"));
            let messages = lang::messages(language);
            assert_eq!(messages.funny.len() + messages.funny_smaller.len(), 12);
            assert!(messages.funny.iter().all(|s| !s.contains('📉')));
        }
    }

    #[test]
    fn cross_group_merge_and_max_merge_handle_many_small_folders_and_corrupt_files() {
        let dir = TempTestDir::new("cross_group_merge");
        let root = dir.path().join("Tree");
        let mut all_files: Vec<PathBuf> = Vec::new();
        let mut expected_dims: HashMap<String, Vec<(u32, u32)>> = HashMap::new();

        // 8 valid small folders (1–2 files each) with distinct per-page dimensions to verify exact ordering.
        for i in 1..=8usize {
            let folder_name = format!("Folder{:02}", i);
            let folder = root.join(&folder_name);
            fs::create_dir_all(&folder).unwrap();
            let count = if i % 2 == 0 { 2 } else { 1 };
            let mut dims = Vec::new();
            for p in 1..=count {
                let w = 600 + (i as u32) * 20;
                let h = 420 + (p as u32) * 20;
                let file = folder.join(format!("{:02}_page.png", p));
                make_noisy_png(&file, w, h, (i * 100 + p) as u64);
                all_files.push(file);
                dims.push((w, h));
            }
            expected_dims.insert(folder_name, dims);
        }

        // Folder 09: mixed valid + corrupt + valid -> 2-page PDF in exact order + 1 error.
        let mixed_dir = root.join("Folder09_Mixed");
        fs::create_dir_all(&mixed_dir).unwrap();
        let mx1 = mixed_dir.join("01_ok.png");
        let mx_bad = mixed_dir.join("02_corrupt.jpg");
        let mx2 = mixed_dir.join("03_ok.png");
        make_noisy_png(&mx1, 710, 510, 901);
        fs::write(&mx_bad, b"corrupt jpeg payload").unwrap();
        make_noisy_png(&mx2, 730, 530, 903);
        all_files.extend([mx1, mx_bad, mx2]);
        expected_dims.insert("Folder09_Mixed".to_string(), vec![(710, 510), (730, 530)]);

        // Folder 10: all corrupt -> no PDF emitted + 2 errors.
        let broken_dir = root.join("Folder10_AllBad");
        fs::create_dir_all(&broken_dir).unwrap();
        let bad1 = broken_dir.join("01_bad.jpg");
        let bad2 = broken_dir.join("02_bad.png");
        fs::write(&bad1, b"not a jpeg").unwrap();
        fs::write(&bad2, b"not a png").unwrap();
        all_files.extend([bad1, bad2]);

        let entries = merge_entries_for_root(&root, &all_files);

        // ── Part A: Normal cross-group Merge ──────────────────
        let normal_out = dir.path().join("normal_out");
        fs::create_dir_all(&normal_out).unwrap();
        let mut normal_cfg = config_default();
        normal_cfg.merge = true;
        normal_cfg.format = ImageFormat::Pdf;
        normal_cfg.quality = 85;

        let refs: Vec<&InputEntry> = entries.iter().collect();
        let groups = group_by_parent(&refs);
        let plans = merge_path_plans(&groups, &root, &normal_out);
        let suffix = build_suffix(&normal_cfg);
        let mut used_paths = HashSet::new();
        let mut planned_groups: Vec<PlannedMergeGroup<'_>> = Vec::new();
        for (idx, out_d, rel_name) in &plans {
            fs::create_dir_all(fs_path(out_d)).unwrap();
            let out_file = unique_merge_pdf_reserved(out_d, rel_name, &suffix, &mut used_paths);
            let out_name = out_file.file_name().unwrap().to_string_lossy().to_string();
            let mut ordered = groups[*idx].files.to_vec();
            ordered.sort_by_key(|a| path_key(&a.file));
            planned_groups.push(PlannedMergeGroup {
                out_file,
                out_name,
                ordered,
            });
        }

        let progress = AtomicUsize::new(0);
        let stat_in = AtomicU64::new(0);
        let stat_out = AtomicU64::new(0);
        let mut error_list = Vec::new();
        let saved = merge_groups_to_pdfs(
            &planned_groups,
            &normal_cfg,
            &None,
            &progress,
            &stat_in,
            &stat_out,
            entries.len(),
            &mut error_list,
        );
        assert_eq!(saved.documents, 9);
        assert!(saved.failed, "corrupt files must report errors");
        assert_eq!(error_list.len(), 3, "expected exactly 3 corrupt-file errors");
        assert_eq!(progress.load(Ordering::Relaxed), entries.len());
        assert!(stat_out.load(Ordering::Relaxed) > 0);

        // Verify all 9 valid PDFs exist with exact names, page counts, and page order; no PDF for Folder10.
        assert!(!normal_out.join("Tree_Folder10_AllBad_Merged_q85.pdf").exists());
        for (folder, dims) in &expected_dims {
            let mut pdf_path = normal_out.join(format!("Tree_{}_Merged_q85.pdf", folder));
            if folder == "Folder09_Mixed" {
                assert!(!pdf_path.exists());
                pdf_path = normal_out.join("Tree_Folder09_Mixed_Merged_q85_INCOMPLETE_2-of-3.pdf");
            }
            let bytes = assert_valid_pdf_with_pages(&pdf_path, dims.len());
            let text = String::from_utf8_lossy(&bytes);
            let mut cursor = 0usize;
            for &(w, h) in dims {
                let marker = format!("/Width {} /Height {}", w, h);
                let found = text[cursor..]
                    .find(&marker)
                    .unwrap_or_else(|| panic!("missing page {marker} in {folder}"));
                cursor += found + marker.len();
            }
        }

        // ── Part B: Cross-group Merge + --max (Stage 4 quality fit) ──
        let mut cfg60 = normal_cfg.clone();
        cfg60.quality = 60;
        let total85: u64 = measure_merge_group_bytes(&entries, &normal_cfg).into_iter().sum();
        let total60: u64 = measure_merge_group_bytes(&entries, &cfg60).into_iter().sum();
        assert!(total60 < total85);
        let limit = (total85 + total60) / 2;

        let mut max_cfg = normal_cfg.clone();
        max_cfg.max_bytes = Some(limit);
        max_cfg.output = Some(dir.path().join("max_out").to_string_lossy().into_owned());
        let res = run_merge_engine_in_dir(dir.path(), &entries, &max_cfg, limit);
        assert!(res.limit_met, "10-folder --max merge must fit: {} <= {}", res.out_total, limit);
        assert_eq!(res.ok_pdfs, 9, "9 valid folders must emit PDFs");
        assert_eq!(res.error_list.len(), 3, "3 corrupt files must be reported");
        assert!(res.applied_quality.is_some_and(|q| (60..85).contains(&q)));
        assert_eq!(res.applied_cap, None);
        assert!(
            res.stage4_cache_hits >= 14,
            "all 14 valid pages should hit Stage 4 cache, got {}",
            res.stage4_cache_hits
        );

        let mut disk_sum = 0u64;
        for g in &res.groups {
            if g.rel_name == "Tree_Folder10_AllBad" {
                assert!(g.staged_pdf_path.is_none());
                assert!(!g.final_path.exists());
                continue;
            }
            let folder_key = g.rel_name.strip_prefix("Tree_").unwrap_or(&g.rel_name);
            assert_eq!(g.display_name.contains("_INCOMPLETE_2-of-3"), folder_key == "Folder09_Mixed");
            let dims = expected_dims
                .get(folder_key)
                .unwrap_or_else(|| panic!("unexpected group {}", g.rel_name));
            let bytes = assert_valid_pdf_with_pages(&g.final_path, dims.len());
            disk_sum += bytes.len() as u64;
            let text = String::from_utf8_lossy(&bytes);
            let mut cursor = 0usize;
            for &(w, h) in dims {
                let marker = format!("/Width {} /Height {}", w, h);
                let found = text[cursor..]
                    .find(&marker)
                    .unwrap_or_else(|| panic!("wrong page order/dims {marker} in {}", g.rel_name));
                cursor += found + marker.len();
            }
        }
        assert_eq!(disk_sum, res.out_total);
        assert!(disk_sum <= limit);
    }

    #[test]
    fn normalized_paths_prevent_merge_dotdot_collision_source_overwrite_and_preview_overwrite() {
        let dir = TempTestDir::new("path_safety");

        // 1. Merge collision with `..` spelling of the same directory.
        let album = dir.path().join("Album");
        let tmp_sub = dir.path().join("tmp");
        fs::create_dir_all(&album).unwrap();
        fs::create_dir_all(&tmp_sub).unwrap();
        let dotdot_album = tmp_sub.join("..").join("Album");
        let mut used = HashSet::new();
        let p1 = unique_merge_pdf_reserved(&album, "Doc", "_q85", &mut used);
        let p2 = unique_merge_pdf_reserved(&dotdot_album, "Doc", "_q85", &mut used);
        assert!(
            !same_path(&p1, &p2),
            "paths referring to the same dir via `..` must not collide: {:?} vs {:?}",
            p1,
            p2
        );

        // 2. Batch `--output <dir> --name` with a.png + a.jpg -> JPEG must never overwrite a.jpg.
        let batch_dir = dir.path().join("batch_same");
        fs::create_dir_all(&batch_dir).unwrap();
        let a_png = batch_dir.join("a.png");
        let a_jpg = batch_dir.join("a.jpg");
        let existing_other = batch_dir.join("other.jpg");
        make_noisy_png(&a_png, 32, 32, 701);
        let rgb = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(32, 32, image::Rgb([10, 20, 30])));
        rgb.save(&a_jpg).unwrap();
        rgb.save(&existing_other).unwrap();
        let other_png = dir.path().join("other.png");
        make_noisy_png(&other_png, 32, 32, 702);

        let entries = vec![
            InputEntry {
                file: a_png.clone(),
                root: batch_dir.clone(),
                direct_file: true,
            },
            InputEntry {
                file: a_jpg.clone(),
                root: batch_dir.clone(),
                direct_file: true,
            },
            InputEntry {
                file: other_png.clone(),
                root: dir.path().to_path_buf(),
                direct_file: true,
            },
        ];
        let mut cfg = config_default();
        cfg.format = ImageFormat::Jpeg;
        cfg.keep_names = true;
        cfg.output = Some(batch_dir.to_string_lossy().into_owned());
        cfg.output_is_dir = true;

        let mut used_paths = HashSet::new();
        let (planned, _) = plan_pool_tasks(&entries, &cfg, &mut used_paths).unwrap();
        assert_eq!(planned.len(), 3);
        for (_, out) in &planned {
            assert!(
                !same_path(out, &a_jpg),
                "output {:?} must never overwrite sibling source {:?}",
                out,
                a_jpg
            );
            assert!(
                !same_path(out, &a_png),
                "output {:?} must never overwrite source {:?}",
                out,
                a_png
            );
            assert!(
                !same_path(out, &existing_other),
                "disk check on actual base.parent() must protect existing {:?}",
                existing_other
            );
        }
        assert!(!same_path(&planned[0].1, &planned[1].1));

        // 3. Preview in same `--output out --preview out --name` must not overwrite existing output.
        let prev_dir = dir.path().join("out_and_preview");
        fs::create_dir_all(&prev_dir).unwrap();
        let sentinel = b"DO_NOT_OVERWRITE_OUTPUT_FILE";
        let existing_preview_named = prev_dir.join("photo_preview.png");
        fs::write(&existing_preview_named, sentinel).unwrap();

        let mut prev_cfg = config_default();
        prev_cfg.keep_names = true;
        prev_cfg.output = Some(prev_dir.to_string_lossy().into_owned());
        prev_cfg.output_is_dir = true;
        prev_cfg.preview_dir = Some(prev_dir.to_string_lossy().into_owned());

        let sample_img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            40,
            30,
            image::Rgb([80, 120, 160]),
        ));
        write_preview(&sample_img, &prev_cfg, "photo").unwrap();
        assert_eq!(
            fs::read(&existing_preview_named).unwrap(),
            sentinel,
            "write_preview must never overwrite existing photo_preview.png"
        );
        let alt_preview = prev_dir.join("photo_preview_1.png");
        assert!(alt_preview.exists(), "preview must pick a free suffixed name");
    }

    #[test]
    fn temp_path_stays_short_for_250_char_filename() {
        let dir = TempTestDir::new("long_temp_name");
        let long_name = format!("{}.jpg", "x".repeat(246));
        assert_eq!(long_name.len(), 250);
        let target = dir.path().join(&long_name);
        let tmp = temp_path(&target);
        assert_eq!(tmp.parent(), target.parent());
        let tmp_name = tmp.file_name().unwrap().to_string_lossy();
        assert!(
            tmp_name.len() < 40,
            "temp_path filename must stay short and independent of target name, got {} ({} chars)",
            tmp_name,
            tmp_name.len()
        );
        // Verify atomic_write actually succeeds with a long filename on NTFS.
        atomic_write(&target, b"hello long filename").unwrap();
        assert_eq!(fs::read(fs_path(&target)).unwrap(), b"hello long filename");
    }

    #[test]
    fn max_jxl_with_preview_generates_valid_preview_png() {
        let dir = TempTestDir::new("max_jxl_preview");
        let input = dir.path().join("sample.png");
        make_noisy_png(&input, 200, 150, 777);
        let out_dir = dir.path().join("out");
        let prev_dir = dir.path().join("prev");

        let mut cfg = config_default();
        cfg.format = ImageFormat::Jxl;
        cfg.max_bytes = Some(500_000);
        cfg.preview_dir = Some(prev_dir.to_string_lossy().into_owned());

        let planned = compute_output_path(&input, &cfg, &out_dir, None);
        let res = run_engine_in_dir(dir.path(), &[(input.clone(), planned)], &cfg, 500_000);
        assert!(res.limit_met);
        assert_eq!(res.ok_count, 1);
        let entry = match &res.entries[0] {
            TaskOutcome::Ok(e) => e,
            TaskOutcome::Err(err) => panic!("jxl max failed: {err}"),
        };
        assert!(entry.final_path.exists());
        write_final_preview(entry, &cfg, None)
            .expect("write_final_preview must decode JXL output and emit preview PNG");

        let preview_file = prev_dir.join("sample_preview.png");
        assert!(preview_file.exists(), "expected JXL preview at {:?}", preview_file);
        let decoded_prev = image::open(&preview_file).expect("preview must be a valid PNG");
        assert_eq!((decoded_prev.width(), decoded_prev.height()), (200, 150));
    }

    #[test]
    fn max_engine_fits_narrow_4000x1_bmp_above_and_at_min_long_side() {
        let dir = TempTestDir::new("narrow_bmp_4000x1");
        let input = dir.path().join("strip.bmp");
        let mut strip = image::RgbImage::new(4000, 1);
        for x in 0..4000u32 {
            strip.put_pixel(x, 0, image::Rgb([(x % 251) as u8, ((x * 3) % 251) as u8, 90]));
        }
        image::DynamicImage::ImageRgb8(strip)
            .save_with_format(&input, image::ImageFormat::Bmp)
            .unwrap();
        assert!(fs::metadata(&input).unwrap().len() > 12_000);

        let mut cfg = config_default();
        cfg.format = ImageFormat::Bmp;
        for limit in [3_000, 1_554, 1_500] {
            cfg.max_bytes = Some(limit);
            let out_dir = dir.path().join(format!("out-{limit}"));
            let planned = compute_output_path(&input, &cfg, &out_dir, None);
            let res = run_engine_in_dir(dir.path(), &[(input.clone(), planned)], &cfg, limit);
            assert_eq!(res.limit_met, limit >= 1_554);
            assert_eq!(res.limit_met, res.out_total <= limit);
            if limit == 3_000 {
                assert!(res.out_total >= 2_820 && res.applied_cap.unwrap() >= 900);
            } else {
                assert_eq!(res.applied_cap, Some(max_size::MIN_LONG_SIDE));
                assert_eq!(res.out_total, 1_554);
            }
        }
    }

    #[test]
    fn passthrough_jpeg_pdf_strips_exif_preserves_when_requested_and_rejects_rotated_orientation() {
        fn build_exif_with_orientation(orientation: u16) -> Vec<u8> {
            // Minimal valid little-endian TIFF EXIF with Orientation (0x0112) + Software (0x0131).
            let mut tiff = Vec::new();
            tiff.extend_from_slice(b"II*\0");
            tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset
            tiff.extend_from_slice(&2u16.to_le_bytes()); // 2 entries
            // Entry 1: Orientation (0x0112), SHORT (3), count 1, value = orientation
            tiff.extend_from_slice(&0x0112u16.to_le_bytes());
            tiff.extend_from_slice(&3u16.to_le_bytes());
            tiff.extend_from_slice(&1u32.to_le_bytes());
            tiff.extend_from_slice(&orientation.to_le_bytes());
            tiff.extend_from_slice(&0u16.to_le_bytes());
            // Entry 2: Make (0x010F), ASCII (2), count 8, offset = 8 + 2 + 24 + 4 = 38
            tiff.extend_from_slice(&0x010Fu16.to_le_bytes());
            tiff.extend_from_slice(&2u16.to_le_bytes());
            tiff.extend_from_slice(&8u32.to_le_bytes());
            tiff.extend_from_slice(&38u32.to_le_bytes());
            // Next IFD = 0
            tiff.extend_from_slice(&0u32.to_le_bytes());
            // Value at offset 38: "GPS_TAG\0"
            tiff.extend_from_slice(b"GPS_TAG\0");
            tiff
        }

        fn inject_segments_after_soi(jpeg: &[u8], segments: &[u8]) -> Vec<u8> {
            assert_eq!(&jpeg[0..2], &[0xFF, 0xD8]);
            let mut out = Vec::with_capacity(jpeg.len() + segments.len());
            out.extend_from_slice(&jpeg[0..2]);
            out.extend_from_slice(segments);
            out.extend_from_slice(&jpeg[2..]);
            out
        }

        fn find_sos_tail(jpeg: &[u8]) -> &[u8] {
            let pos = jpeg
                .windows(2)
                .position(|w| w == [0xFF, 0xDA])
                .expect("JPEG must contain SOS");
            &jpeg[pos..]
        }

        // Encode a baseline SOF0 JPEG (the JPEG encoder emits progressive SOF2 by default).
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(32, 24, |x, y| {
            image::Rgb([(x * 7) as u8, (y * 9) as u8, 128])
        }));
        let mut base_jpeg = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut base_jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        assert!(jpeg_sof_info(&base_jpeg).is_some(), "fixture must be a baseline SOF0 JPEG");

        // Build APP1 (EXIF Orientation=1 + GPS_TAG) and COM ("secret comment").
        let make_tagged_jpeg = |orient: u16| -> Vec<u8> {
            let exif = build_exif_with_orientation(orient);
            let mut segs = Vec::new();
            // APP1 Exif
            let app1_len = (2 + 6 + exif.len()) as u16;
            segs.extend_from_slice(&[0xFF, 0xE1]);
            segs.extend_from_slice(&app1_len.to_be_bytes());
            segs.extend_from_slice(b"Exif\0\0");
            segs.extend_from_slice(&exif);
            // COM comment
            let comment = b"SECRET_COMMENT";
            let com_len = (2 + comment.len()) as u16;
            segs.extend_from_slice(&[0xFF, 0xFE]);
            segs.extend_from_slice(&com_len.to_be_bytes());
            segs.extend_from_slice(comment);
            inject_segments_after_soi(&base_jpeg, &segs)
        };

        let upright_jpeg = make_tagged_jpeg(1);
        assert_eq!(exif_orientation(&upright_jpeg), Some(1));
        assert!(decode::extract_exif(&upright_jpeg).is_some());

        // 1. keep_exif == false: passthrough strips APP1/COM without re-encoding SOS scan bytes.
        let mut cfg = config_default();
        cfg.merge = true;
        cfg.format = ImageFormat::Pdf;
        cfg.quality = 100;
        cfg.keep_exif = false;
        let page = passthrough_jpeg_pdf(&upright_jpeg, &cfg)
            .expect("upright JPEG must pass through");
        let stripped = match page {
            crate::pdf::PdfPage::Raster { dct, data, width, height, .. } => {
                assert!(dct);
                assert_eq!((width, height), (32, 24));
                data
            }
            _ => panic!("expected raster page"),
        };
        assert!(decode::extract_exif(&stripped).is_none(), "EXIF APP1 must be stripped");
        assert!(
            !stripped.windows(b"SECRET_COMMENT".len()).any(|w| w == b"SECRET_COMMENT"),
            "COM segment must be stripped"
        );
        assert_eq!(
            find_sos_tail(&stripped),
            find_sos_tail(&upright_jpeg),
            "SOS..EOI pixel scan bytes must be preserved verbatim without re-encoding"
        );
        let (redecoded, _, _) = decode_image(&stripped, None, None, None, false).unwrap();
        assert_eq!((redecoded.width(), redecoded.height()), (32, 24));

        // 2. keep_exif == true: EXIF is preserved verbatim.
        cfg.keep_exif = true;
        let page_keep = passthrough_jpeg_pdf(&upright_jpeg, &cfg)
            .expect("upright JPEG with keep_exif=true must pass through");
        let kept = match page_keep {
            crate::pdf::PdfPage::Raster { data, .. } => data,
            _ => panic!("expected raster page"),
        };
        assert_eq!(kept, upright_jpeg);
        assert!(decode::extract_exif(&kept).is_some());

        // 3. Orientation = 6: passthrough MUST be rejected so auto_orient rotates the frame.
        let rotated_jpeg = make_tagged_jpeg(6);
        assert_eq!(exif_orientation(&rotated_jpeg), Some(6));
        cfg.keep_exif = false;
        assert!(
            passthrough_jpeg_pdf(&rotated_jpeg, &cfg).is_none(),
            "Orientation=6 must disable passthrough (keep_exif=false)"
        );
        cfg.keep_exif = true;
        assert!(
            passthrough_jpeg_pdf(&rotated_jpeg, &cfg).is_none(),
            "Orientation=6 must disable passthrough (keep_exif=true)"
        );

        // 4. Truncated JPEG safely returns None for fallback.
        let truncated = &upright_jpeg[..upright_jpeg.len() - 4];
        assert!(strip_jpeg_metadata(truncated).is_none());
    }

    #[test]
    fn crop_svg_percent_is_applied_once_and_jpeg_component_count_gates_scaling() {
        let mut cfg = config_default();
        cfg.crop = true;
        cfg.target_size = Some(Size::Percent(0.5));
        assert_eq!(svg_render_dims((12, 12), &cfg), ((12, 12), false));
        for native in [(65536, 16), (16, 65536)] {
            let pf = preflight_with_orient(false, &cfg, true, native, None);
            let ((w, h), _) = svg_render_dims(native, &cfg);
            assert_eq!(planned_dims(&Size::Percent(pf.svg_percent.unwrap()), w, h), pf.target);
        }
        assert!(preflight_with_orient(false, &cfg, false, (65536, 16), None).svg_percent.is_none());
        cfg.crop = false;
        assert_eq!(svg_render_dims((12, 12), &cfg), ((6, 6), true));
        for marker in [0xc0, 0xc2] {
            for n in [1, 3, 4] {
                let mut raw = vec![255, 216, 255, marker, 0, 8 + n * 3, 8, 1, 244, 3, 32, n];
                for id in 1..=n { raw.extend_from_slice(&[id, 0x11, 0]); }
                assert_eq!(can_scale_jpeg(&raw), n != 4);
                assert_eq!(jpeg_sof_info(&raw).is_some(), marker == 0xc0 && n != 4);
            }
        }
    }

    #[test]
    fn partial_pdf_preserves_complete_name_and_marks_only_the_incomplete_group() {
        let path = Path::new("x/album.pdf");
        assert_eq!(merge_output_path(path, 3, 3), path);
        assert_eq!(merge_output_path(path, 2, 3), Path::new("x/album_INCOMPLETE_2-of-3.pdf"));
    }

    #[test]
    fn reencode_subset_tracks_and_clears_reencode_errors_per_entry() {
        let dir = TempTestDir::new("reencode_err_track");
        let input = dir.path().join("photo.png");
        make_noisy_png(&input, 120, 90, 888);
        let staging = max_size::StagingDir::create_near(dir.path()).unwrap();

        let cfg = config_default();
        let staged0 = staged_file_path(staging.path(), 0, 0, "jpg");
        let final_out = dir.path().join("out.jpg");
        let e0 = process_image_staged(&input, &final_out, &staged0, &cfg, None).unwrap();
        let other = dir.path().join("other.png");
        make_noisy_png(&other, 120, 90, 889);
        let staged1 = staged_file_path(staging.path(), 0, 1, "jpg");
        let e1 = process_image_staged(&other, &dir.path().join("other.jpg"), &staged1, &cfg, None).unwrap();
        let base = CandidateSet {
            entries: vec![TaskOutcome::Ok(e0), TaskOutcome::Ok(e1)],
            out_total: 1000,
            applied_quality: None,
            applied_cap: None,
            reencode_failed: HashSet::new(),
        };

        // Temporarily rename source away to simulate file vanishing mid-run.
        let backup = dir.path().join("photo_hidden.png");
        fs::rename(&input, &backup).unwrap();

        let mut q70 = cfg.clone();
        q70.quality = 70;
        let plan = [(0, q70.clone(), None), (1, q70.clone(), None)];
        let cand_err = reencode_subset(&base, 1, staging.path(), "jpg", &plan, 1, &None, None);
        let qualities = |c: &CandidateSet| c.entries.iter().map(|o| match o {
            TaskOutcome::Ok(e) => e.current_quality,
            _ => panic!("missing staged file"),
        }).collect::<Vec<_>>();
        assert_eq!(quality_span(qualities(&cand_err).into_iter()), Some((70, 85)));
        assert_eq!(published_quality(Some(70), qualities(&cand_err).into_iter()), None);
        assert_eq!(cand_err.reencode_errors(), 1, "missing file fallback must be counted");
        assert_eq!(base.reencode_errors(), 0, "base set must stay unaffected");

        // Restore source and re-encode again: error must clear when entry is replaced cleanly.
        fs::rename(&backup, &input).unwrap();
        let cand_ok = reencode_subset(&cand_err, 2, staging.path(), "jpg", &[(0, q70, None)], 1, &None, None);
        assert_eq!(published_quality(Some(70), qualities(&cand_ok).into_iter()), Some(70));
        assert_eq!(cand_ok.reencode_errors(), 0, "successful replacement must clear prior reencode error");

        staging.cleanup();
    }

    #[test]
    fn unknown_dims_tga_reserves_post_decode_permit_instead_of_zero() {
        let dir = TempTestDir::new("tga_post_decode_permit");
        let tga_path = dir.path().join("tiny.tga");
        // TGA has no magic bytes, so probe_dims returns None (!dims_known).
        let mut tga = vec![0u8; 18];
        tga[2] = 2;  // uncompressed true-color
        tga[12] = 4; // width = 4
        tga[14] = 4; // height = 4
        tga[16] = 24;
        tga[17] = 32;
        tga.extend_from_slice(&[120u8; 4 * 4 * 3]);
        assert!(probe_dims(&tga).is_none(), "TGA must exercise !dims_known path");
        fs::write(&tga_path, &tga).unwrap();

        let mut cfg = config_default();
        cfg.format = ImageFormat::Jpeg;
        let (raw, file_permit) = read_input(&tga_path).unwrap();
        let (mut decoded, _) =
            run_pipeline_owned_with_evict(raw, &cfg, &tga_path, None, None, file_permit, None)
                .unwrap();
        let expected_encode = encode_need_for(4, 4, ImageFormat::Jpeg);
        assert_eq!(
            decoded.permit.as_ref().map(|p| p.need),
            Some(expected_encode),
            "!dims_known input must reserve post-decode memory and keep encode_need in Decoded"
        );
        decoded.release_permit();
    }
}

#[cfg(test)]
mod trim_tests {
    use super::*;
    use crate::trim::TrimMargin;
    use image::{Rgba, RgbaImage};

    fn parse_cli(mut base: Config, raw_args: &[&str]) -> Result<(Config, Vec<String>)> {
        let args = normalize_oneline_args(raw_args.iter().map(|s| s.to_string()).collect());
        let matches = cli_command().try_get_matches_from(&args)?;
        let cli = Cli::from_arg_matches(&matches)?;
        apply_cli_flags(&mut base, &cli, &matches)?;
        Ok((base, cli.files))
    }

    fn encode_rgba_png(rgba: &RgbaImage) -> Vec<u8> {
        let mut buf = Vec::new();
        image::DynamicImage::ImageRgba8(rgba.clone())
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    }

    #[test]
    fn cli_trim_parses_bare_spaced_equals_and_glued_without_eating_files() {
        // Bare --trim before a file must NOT consume the file as a margin.
        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim", "photo.png"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Percent(2.0)));
        assert_eq!(files, vec!["photo.png"]);

        // Numeric-looking filename and plain folder name must stay in files.
        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim", "001.png"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Percent(2.0)));
        assert_eq!(files, vec!["001.png"]);

        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim", "photos"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Percent(2.0)));
        assert_eq!(files, vec!["photos"]);

        // Spaced explicit margins.
        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim", "20", "photo.png"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Px(20)));
        assert_eq!(files, vec!["photo.png"]);

        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim", "0", "photo.png"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Px(0)));
        assert_eq!(files, vec!["photo.png"]);

        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim", "5%", "photo.png"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Percent(5.0)));
        assert_eq!(files, vec!["photo.png"]);

        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim", "5mm", "photo.png"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Mm(5.0)));
        assert_eq!(files, vec!["photo.png"]);

        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim", "1cm", "photo.png"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Cm(1.0)));
        assert_eq!(files, vec!["photo.png"]);

        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim", "0cm", "photo.png"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Px(0)));
        assert_eq!(files, vec!["photo.png"]);

        // Equals and glued forms.
        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim=20", "photo.png"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Px(20)));
        assert_eq!(files, vec!["photo.png"]);

        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim20", "photo.png"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Px(20)));
        assert_eq!(files, vec!["photo.png"]);

        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim5%", "photo.png"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Percent(5.0)));
        assert_eq!(files, vec!["photo.png"]);

        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim5mm", "photo.png"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Mm(5.0)));
        assert_eq!(files, vec!["photo.png"]);

        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim=0.5cm", "photo.png"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Cm(0.5)));
        assert_eq!(files, vec!["photo.png"]);

        let (c, files) = parse_cli(config_default(), &["SeaMaestro.exe", "--trim1cm", "photo.png"]).unwrap();
        assert_eq!(c.trim, Some(TrimMargin::Cm(1.0)));
        assert_eq!(files, vec!["photo.png"]);

        // CLI overrides EXE stem.
        let exe_cfg = Config::from_stem("SeaMaestro_trim20").unwrap();
        let (overridden, _) = parse_cli(exe_cfg.clone(), &["SeaMaestro_trim20.exe", "--trim", "photo.png"]).unwrap();
        assert_eq!(overridden.trim, Some(TrimMargin::Percent(2.0)));
        let (kept, _) = parse_cli(exe_cfg, &["SeaMaestro_trim20.exe", "--bw", "photo.png"]).unwrap();
        assert_eq!(kept.trim, Some(TrimMargin::Px(20)));

        // Invalid values error cleanly.
        assert!(parse_cli(config_default(), &["SeaMaestro.exe", "--trim", "-5", "photo.png"]).is_err());
        assert!(parse_cli(config_default(), &["SeaMaestro.exe", "--trim", "99999", "photo.png"]).is_err());
        assert!(parse_cli(config_default(), &["SeaMaestro.exe", "--trim", "51cm", "photo.png"]).is_err());
        assert!(parse_cli(config_default(), &["SeaMaestro.exe", "--trim=abc", "photo.png"]).is_err());
        assert!(parse_cli(config_default(), &["SeaMaestro.exe", "--trimabc", "photo.png"]).is_err());
    }

    #[test]
    fn build_suffix_with_formats_trim_tokens_and_respects_keep_names() {
        let mut c = config_default();
        c.format = ImageFormat::Png;
        c.trim = Some(TrimMargin::Percent(2.0));
        assert_eq!(build_suffix_with(&c, None, 85), "_trim");

        c.trim = Some(TrimMargin::Px(0));
        assert_eq!(build_suffix_with(&c, None, 85), "_trim0");

        c.trim = Some(TrimMargin::Px(20));
        assert_eq!(build_suffix_with(&c, None, 85), "_trim20");

        c.trim = Some(TrimMargin::Percent(5.0));
        assert_eq!(build_suffix_with(&c, None, 85), "_trim5p");

        c.trim = Some(TrimMargin::Mm(5.0));
        assert_eq!(build_suffix_with(&c, None, 85), "_trim5mm");

        c.trim = Some(TrimMargin::Cm(1.0));
        assert_eq!(build_suffix_with(&c, None, 85), "_trim1cm");

        c.trim = Some(TrimMargin::Cm(0.5));
        assert_eq!(build_suffix_with(&c, None, 85), "_trim0.5cm");

        c.cut = true;
        c.trim = Some(TrimMargin::Percent(2.0));
        assert_eq!(build_suffix_with(&c, None, 85), "_cut_trim");

        c.keep_names = true;
        assert_eq!(build_suffix_with(&c, None, 85), "");
    }

    #[test]
    fn cut_stage_dims_preflight_and_svg_render_dims_respect_trim() {
        let mut c = config_default();
        c.cut = true;
        c.target_size = Some(Size::LongEdge(800));
        c.trim = Some(TrimMargin::default());
        assert_eq!(
            cut_stage_dims((4000, 3000), (800, 600), &c),
            (4000, 3000),
            "resize_before_cut must be disabled when --trim is active"
        );

        let pf_cut_trim = preflight_with_orient(true, &c, false, (4000, 3000), None);
        assert_eq!(pf_cut_trim.dct_n, None, "cut + trim must skip JPEG DCT downscale");
        assert!(!pf_cut_trim.exact, "trim invalidates preflight exact size shortcut");

        c.cut = false;
        let pf_trim_jpeg = preflight_with_orient(true, &c, false, (4000, 3000), None);
        assert!(pf_trim_jpeg.dct_n.is_some(), "opaque JPEG without --cut keeps fast DCT downscale");

        // SVG + --trim must not downscale below native before trim, but may upscale small SVGs.
        let ((rw, rh), exact) = svg_render_dims((2000, 1000), &c);
        assert_eq!((rw, rh), (2000, 1000));
        assert!(!exact);

        let ((rw_up, rh_up), exact_up) = svg_render_dims((100, 100), &c);
        assert_eq!((rw_up, rh_up), (800, 800));
        assert!(!exact_up);
    }

    #[test]
    fn pipeline_trim_with_bg_white_produces_centered_white_card() {
        let mut rgba = RgbaImage::from_pixel(120, 100, Rgba([0, 0, 0, 0]));
        // Background alpha noise (1..=37, including BEN2 --soft corner haze)
        rgba.put_pixel(119, 0, Rgba([20, 20, 20, 21]));
        rgba.put_pixel(119, 99, Rgba([20, 20, 20, 37]));
        // Subject touching left & bottom edges: x=0..=39, y=60..=99 -> 40x40
        for y in 60..=99 {
            for x in 0..=39 {
                rgba.put_pixel(x, y, Rgba([20, 80, 200, 255]));
            }
        }
        let png = encode_rgba_png(&rgba);

        let mut cfg = config_default();
        cfg.format = ImageFormat::Png;
        cfg.trim = Some(TrimMargin::Px(10));
        cfg.bg_color = Some("white".to_string());

        let (mut decoded, _) = run_pipeline(&png, &cfg, None, None, None, None).unwrap();
        let rgb = decoded.img.to_rgb8();
        assert_eq!((rgb.width(), rgb.height()), (60, 60));
        // Symmetric 10 px white border on all 4 sides
        assert_eq!(rgb.get_pixel(0, 0).0, [255, 255, 255]);
        assert_eq!(rgb.get_pixel(59, 59).0, [255, 255, 255]);
        assert_eq!(rgb.get_pixel(9, 30).0, [255, 255, 255]);
        assert_eq!(rgb.get_pixel(50, 30).0, [255, 255, 255]);
        // Subject centered at [10..=49, 10..=49]
        assert_eq!(rgb.get_pixel(10, 10).0, [20, 80, 200]);
        assert_eq!(rgb.get_pixel(49, 49).0, [20, 80, 200]);
        decoded.release_permit();
    }

    #[test]
    fn pipeline_trim_zero_with_size_resizes_trimmed_subject() {
        // 600x600 transparent canvas with a 200x100 opaque subject inside
        let mut rgba = RgbaImage::from_pixel(600, 600, Rgba([0, 0, 0, 0]));
        for y in 200..300 {
            for x in 150..350 {
                rgba.put_pixel(x, y, Rgba([220, 40, 60, 255]));
            }
        }
        let png = encode_rgba_png(&rgba);

        let mut cfg = config_default();
        cfg.format = ImageFormat::Png;
        cfg.trim = Some(TrimMargin::Px(0));
        cfg.target_size = Some(Size::LongEdge(800));

        let (mut decoded, _) = run_pipeline(&png, &cfg, None, None, None, None).unwrap();
        assert_eq!(
            (decoded.img.width(), decoded.img.height()),
            (800, 400),
            "--trim 0 --size 800 must resize the trimmed 200x100 subject to 800x400"
        );
        decoded.release_permit();

        // Also verify Percent resize isn't bypassed when trimmed dims happen to match 50% of original.
        let mut sq = RgbaImage::from_pixel(200, 200, Rgba([0, 0, 0, 0]));
        for y in 50..150 {
            for x in 50..150 {
                sq.put_pixel(x, y, Rgba([10, 200, 30, 255]));
            }
        }
        let sq_png = encode_rgba_png(&sq);
        cfg.target_size = Some(Size::Percent(0.5));
        let (mut decoded2, _) = run_pipeline(&sq_png, &cfg, None, None, None, None).unwrap();
        assert_eq!(
            (decoded2.img.width(), decoded2.img.height()),
            (50, 50),
            "--trim 0 --size 50% must scale the trimmed 100x100 subject to 50x50"
        );
        decoded2.release_permit();
    }

    #[test]
    fn pipeline_trim_with_max_and_stage4_cache_fits_limit() {
        let dir = std::env::temp_dir().join(format!(
            "seamaestro_trim_max_{}_{:08x}",
            std::process::id(),
            fastrand::u32(..)
        ));
        fs::create_dir_all(&dir).unwrap();

        let input = dir.join("subject.png");
        let output = dir.join("subject_trim10_q85.jpg");

        // 800x800 canvas with a noisy 400x300 subject inside (so JPEG quality reduction saves bytes).
        let mut rgba = RgbaImage::from_pixel(800, 800, Rgba([0, 0, 0, 0]));
        let mut state: u32 = 0x1234_5678;
        for y in 200..500 {
            for x in 100..500 {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let r = (state >> 24) as u8;
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let g = (state >> 24) as u8;
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let b = (state >> 24) as u8;
                rgba.put_pixel(x, y, Rgba([r, g, b, 255]));
            }
        }
        fs::write(&input, encode_rgba_png(&rgba)).unwrap();

        let mut cfg = config_default();
        cfg.format = ImageFormat::Jpeg;
        cfg.trim = Some(TrimMargin::Px(10));
        cfg.bg_color = Some("white".to_string());

        // Measure pass-0 size at q85 first, then set max_bytes to ~75% so Stage 4 quality reduction runs via Stage4Cache.
        let staging_probe = max_size::StagingDir::create_near(&dir).unwrap();
        let probe = process_image_staged(
            &input,
            &output,
            &staging_probe.path().join("probe.jpg"),
            &cfg,
            None,
        )
        .unwrap();
        assert_eq!((probe.out_w, probe.out_h), (420, 320));
        let limit = (probe.out_bytes * 3) / 4;
        staging_probe.cleanup();

        cfg.max_bytes = Some(limit);
        let staging = max_size::StagingDir::create_near(&dir).unwrap();
        let tasks = vec![(input.clone(), output.clone())];
        let res = run_max_engine(&tasks, staging.path(), &cfg, limit, 1, &None);
        staging.cleanup();

        assert!(res.limit_met, "trimmed image must fit within --max limit");
        assert!(res.out_total <= limit);
        assert!(res.stage4_cache_hits > 0, "Stage4Cache must serve trimmed re-encode");

        let final_path = match &res.entries[0] {
            TaskOutcome::Ok(e) => e.final_path.clone(),
            TaskOutcome::Err(e) => panic!("expected Ok entry, got {e}"),
        };
        assert!(final_path.file_name().unwrap().to_string_lossy().contains("_trim10"));
        let raw_out = fs::read(&final_path).unwrap();
        let (img_out, _, _) = decode_image(&raw_out, Some(&final_path), None, None, false).unwrap();
        assert_eq!((img_out.width(), img_out.height()), (420, 320));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn svg_with_trim_skips_vector_pdf_shortcut_and_trims_margins() {
        let dir = std::env::temp_dir().join(format!(
            "seamaestro_trim_svg_{}_{:08x}",
            std::process::id(),
            fastrand::u32(..)
        ));
        fs::create_dir_all(&dir).unwrap();
        let svg_path = dir.join("icon.svg");
        let pdf_path = dir.join("icon_trim0.pdf");
        let svg_data = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200" viewBox="0 0 200 200"><rect x="60" y="70" width="80" height="40" fill="#0055ff"/></svg>"##;
        fs::write(&svg_path, svg_data).unwrap();

        let mut cfg = config_default();
        cfg.format = ImageFormat::Pdf;
        cfg.trim = Some(TrimMargin::Px(0));

        let (page, _) = process_one_to_pdf_path(&svg_path, &cfg).unwrap();
        match page {
            crate::pdf::PdfPage::Raster { width, height, .. } => {
                assert_eq!((width, height), (80, 40), "SVG must be rasterized and trimmed to rect bounds");
            }
            crate::pdf::PdfPage::Vector(_) => {
                panic!("SVG + --trim must skip the vector PDF shortcut");
            }
        }

        // Also check process_image path writes a raster PDF cleanly.
        let (written, _) = process_image(&svg_path, &cfg, &pdf_path, None).unwrap();
        assert!(written.is_file());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn percent_size_with_trim_does_not_double_apply_on_jpeg_or_svg() {
        // 1) JPEG 400x300 + --trim=0 --size 50% -> exactly 200x150 (not 100x75)
        let rgb = image::RgbImage::from_pixel(400, 300, image::Rgb([40, 120, 200]));
        let mut enc_cfg = config_default();
        enc_cfg.format = ImageFormat::Jpeg;
        enc_cfg.quality = 90;
        let jpeg = crate::encode::encode_to_vec(&image::DynamicImage::ImageRgb8(rgb), &enc_cfg, None, None).unwrap();

        let mut cfg = config_default();
        cfg.format = ImageFormat::Png;
        cfg.trim = Some(TrimMargin::Px(0));
        cfg.target_size = Some(Size::Percent(0.5));

        let pf = preflight_with_orient(true, &cfg, false, (4000, 3000), None);
        assert_eq!(pf.dct_n, None, "Size::Percent must disable JPEG DCT pre-downscale");

        let (mut decoded, _) = run_pipeline(&jpeg, &cfg, None, None, None, None).unwrap();
        assert_eq!(
            (decoded.img.width(), decoded.img.height()),
            (200, 150),
            "JPEG 400x300 + --trim=0 --size 50% must yield 200x150, not 100x75"
        );
        decoded.release_permit();

        // 2) SVG 100x100 + --trim=0 --size 200% -> exactly 200x200 (not 400x400)
        let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100"><rect x="0" y="0" width="100" height="100" fill="#ff3300"/></svg>"##;
        let parsed = decode::parse_svg(svg_bytes, None).unwrap();
        let mut svg_cfg = config_default();
        svg_cfg.format = ImageFormat::Png;
        svg_cfg.trim = Some(TrimMargin::Px(0));
        svg_cfg.target_size = Some(Size::Percent(2.0));

        let svg_render = svg_render_dims((parsed.width, parsed.height), &svg_cfg);
        assert_eq!(svg_render, ((100, 100), false), "SVG + --trim + Percent must render at native size");

        let (mut decoded_svg, _) = run_pipeline(svg_bytes, &svg_cfg, None, Some(&parsed), Some(svg_render), None).unwrap();
        assert_eq!(
            (decoded_svg.img.width(), decoded_svg.img.height()),
            (200, 200),
            "SVG 100x100 + --trim=0 --size 200% must yield 200x200, not 400x400"
        );
        decoded_svg.release_permit();
    }

    #[test]
    fn narrow_trimmed_strip_with_large_width_fails_cleanly_without_oom() {
        // 32x1024 transparent canvas containing a 1x1024 vertical opaque strip.
        // After --trim=0 -> 1x1024. Then --size w4096 requests 4096x4_194_304 (> 32768 px, ~64 GiB).
        let mut rgba = RgbaImage::from_pixel(32, 1024, Rgba([0, 0, 0, 0]));
        for y in 0..1024 {
            rgba.put_pixel(16, y, Rgba([255, 255, 255, 255]));
        }
        let png = encode_rgba_png(&rgba);

        let mut cfg = config_default();
        cfg.format = ImageFormat::Png;
        cfg.trim = Some(TrimMargin::Px(0));
        cfg.target_size = Some(Size::Width(4096));

        let res = run_pipeline(&png, &cfg, None, None, None, None);
        assert!(res.is_err(), "1x1024 trimmed strip resized to w4096 must return a clean error");
        let err_msg = res.err().unwrap().to_string();
        assert!(
            err_msg.contains("32768") || err_msg.contains("limit") || err_msg.contains("MB"),
            "unexpected error message: {err_msg}"
        );
    }

    #[test]
    fn cli_trim_space_args_reject_bad_units_and_keep_existing_numeric_dir() {
        use clap::{CommandFactory, FromArgMatches};

        let parse_with = |raw_args: &[&str], existing_dir: Option<&str>| -> Result<(Cli, Config)> {
            let norm = normalize_oneline_args_with_exists(
                raw_args.iter().map(|s| s.to_string()).collect(),
                |p| existing_dir.is_some_and(|e| e == p),
            );
            let matches = Cli::command().try_get_matches_from(norm)?;
            let cli = Cli::from_arg_matches(&matches)?;
            let mut cfg = config_default();
            apply_cli_flags(&mut cfg, &cli, &matches)?;
            Ok((cli, cfg))
        };

        let (cli_cm, cfg_cm) = parse_with(&["seamaestro", "--trim", "5cm", "photo.png"], None)
            .expect("--trim 5cm photo.png must parse cleanly as 5 cm margin");
        assert_eq!(cfg_cm.trim, Some(TrimMargin::Cm(5.0)));
        assert_eq!(cli_cm.files, vec!["photo.png".to_string()]);

        assert!(
            parse_with(&["seamaestro", "--trim", "5in", "photo.png"], None).is_err(),
            "--trim 5in photo.png must fail explicitly"
        );
        assert!(
            parse_with(&["seamaestro", "--trim", "10pt", "photo.png"], None).is_err(),
            "--trim 10pt photo.png must fail explicitly"
        );
        assert!(
            parse_with(&["seamaestro", "--trim", "2,5%", "photo.png"], None).is_err(),
            "--trim 2,5% photo.png must fail explicitly"
        );
        assert!(
            parse_with(&["seamaestro", "--trim", "-5", "photo.png"], None).is_err(),
            "--trim -5 photo.png must fail explicitly"
        );

        let (cli, cfg) = parse_with(&["seamaestro", "--trim", "2024"], Some("2024"))
            .expect("existing directory '2024' must stay in input paths with default 2% trim");
        assert_eq!(cfg.trim, Some(TrimMargin::Percent(2.0)));
        assert_eq!(cli.files, vec!["2024".to_string()]);
    }

    #[test]
    fn jxl_serial_only_when_the_batch_cannot_fit_a_second_frame() {
        assert!(jxl_serial_batch(1080, [Some(587), Some(600)].into_iter()));
        assert!(!jxl_serial_batch(1200, [Some(600), Some(600)].into_iter()));
        assert!(!jxl_serial_batch(1080, [Some(587), Some(528)].into_iter()));
        assert!(!jxl_serial_batch(1080, [Some(587), None].into_iter()));
    }

    #[test]
    fn merge_auto_respects_topology_availability_and_explicit_choice() {
        assert_eq!(merge_auto_workers(12, Some(6)), 6);
        assert_eq!(merge_auto_workers(4, Some(4)), 4);
        assert_eq!(merge_auto_workers(1, Some(6)), 1);
        assert_eq!(merge_auto_workers(12, None), 12);
        assert_eq!(merge_auto_workers(128, None), 64);
        let mut cfg = config_default();
        cfg.threads = 9;
        assert_eq!(merge_chunk_workers(10, &cfg), effective_threads(9));
        assert_eq!(merge_chunk_workers(2, &cfg), 2);
        cfg.cut = true;
        assert_eq!(merge_chunk_workers(10, &cfg), 1);
    }

    #[test]
    fn merge_chunk_workers_caps_excessive_threads_and_merge_window_reserves_inflight() {
        let mut cfg = config_default();
        cfg.threads = 9999;
        let w = merge_chunk_workers(10_000, &cfg);
        assert!(w <= 64, "merge_chunk_workers must cap excessive --threads to <= 64 (got {w})");
        assert!(w >= 1);

        // Verify strict MergeWindow reserve limit (`committed + est <= max_bytes` for non-head)
        // while still allowing oversized head-of-line items (`is_head`) without deadlock.
        let win = MergeWindow::with_max_bytes(vec![60, 40, 80], 4, 100);
        let (idx0, est0) = win.claim().unwrap();
        assert_eq!((idx0, est0), (0, 60));
        // Second item fits strictly: committed (60) + est (40) == 100 <= max_bytes (100).
        let (idx1, est1) = win.claim().unwrap();
        assert_eq!((idx1, est1), (1, 40));
        // Item 2 (est=80) must wait until committed + 80 <= 100 (i.e. committed <= 20).
        let win_ref = &win;
        let claimed2 = std::sync::atomic::AtomicBool::new(false);
        let claimed2_ref = &claimed2;
        std::thread::scope(|s| {
            s.spawn(move || {
                let (idx2, _) = win_ref.claim().unwrap();
                assert_eq!(idx2, 2);
                claimed2_ref.store(true, Ordering::SeqCst);
            });
            std::thread::sleep(std::time::Duration::from_millis(20));
            assert!(
                !claimed2.load(Ordering::SeqCst),
                "item 2 must wait while committed + est > max_bytes"
            );
            // Settle item 0 to 10 -> committed = 10 + 40 = 50; 50 + 80 = 130 > 100 -> must STILL wait!
            win.settle(est0, 10);
            std::thread::sleep(std::time::Duration::from_millis(20));
            assert!(
                !claimed2.load(Ordering::SeqCst),
                "item 2 must still wait when committed (50) + est (80) > max_bytes (100)"
            );
            // Settle item 1 to 10 -> committed = 20; 20 + 80 = 100 <= 100 -> must proceed!
            win.settle(est1, 10);
        });
        assert!(claimed2.load(Ordering::SeqCst), "item 2 must proceed once committed + est <= max_bytes");

        // Head-of-line item larger than max_bytes must still be admitted immediately (no deadlock).
        let win_big = MergeWindow::with_max_bytes(vec![200, 80], 4, 100);
        assert_eq!(win_big.claim(), Some((0, 200)));
    }

    #[test]
    fn verified_applied_cap_omits_cap_when_rollback_left_larger_frame() {
        assert_eq!(verified_applied_cap(Some(1000), 1000), Some(1000));
        assert_eq!(verified_applied_cap(Some(1000), 800), Some(1000));
        assert_eq!(verified_applied_cap(Some(1000), 1600), None);
        assert_eq!(verified_applied_cap(None, 800), None);
    }

    #[test]
    fn strip_jpeg_metadata_shrinks_capacity_after_removing_large_segments() {
        let rgb = image::RgbImage::from_pixel(16, 16, image::Rgb([100, 150, 200]));
        let mut base = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut base, 85)
            .encode_image(&rgb)
            .unwrap();
        // Inject two 60 KB COM (0xFE) segments right after SOI (0xFF 0xD8).
        let mut bloated = Vec::with_capacity(base.len() + 130_000);
        bloated.extend_from_slice(&base[..2]);
        for _ in 0..2 {
            let payload_len = 60_000usize;
            let seg_len = (payload_len + 2) as u16;
            bloated.push(0xFF);
            bloated.push(0xFE);
            bloated.extend_from_slice(&seg_len.to_be_bytes());
            bloated.extend(std::iter::repeat_n(b'X', payload_len));
        }
        bloated.extend_from_slice(&base[2..]);

        let stripped = strip_jpeg_metadata(&bloated).expect("valid JPEG must strip cleanly");
        assert!(stripped.len() < 10_000);
        assert!(
            stripped.capacity() < bloated.len() / 2,
            "capacity ({}) should shrink after removing >120 KB of metadata (orig {})",
            stripped.capacity(),
            bloated.len()
        );
    }

    #[cfg(unix)]
    #[test]
    fn review_planned_output_uses_real_parent_of_symlink() {
        let root = std::env::temp_dir().join(format!("seamaestro_paths_{:016x}", fastrand::u64(..)));
        fs::create_dir(&root).unwrap();
        let child = root.join("real/child");
        fs::create_dir_all(&child).unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(&child, &link).unwrap();
        let planned = normalize_path(&link.join("../new.png"));
        let expected = fs::canonicalize(root.join("real")).unwrap().join("new.png");
        fs::remove_file(link).unwrap();
        fs::remove_dir(child).unwrap();
        fs::remove_dir(root.join("real")).unwrap();
        fs::remove_dir(root).unwrap();
        assert_eq!(planned, expected);
    }

    #[cfg(windows)]
    #[test]
    fn normalize_path_resolves_windows_junctions_for_existing_and_planned_files() {
        let root = std::env::temp_dir().join(format!(
            "seamaestro_junc_{}_{:08x}",
            std::process::id(),
            fastrand::u32(..)
        ));
        let real_dir = root.join("real");
        let junc_dir = root.join("junc");
        fs::create_dir_all(&real_dir).unwrap();
        let existing_real = real_dir.join("photo.jpg");
        fs::write(&existing_real, b"data").unwrap();

        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junc_dir.to_string_lossy(),
                &real_dir.to_string_lossy(),
            ])
            .status();

        if status.is_ok_and(|s| s.success()) {
            let existing_via_junc = junc_dir.join("photo.jpg");
            assert!(
                same_path(&existing_real, &existing_via_junc),
                "existing file through junction must match real path"
            );

            let planned_real = real_dir.join("sub").join("out_q85.jpg");
            let planned_via_junc = junc_dir.join("sub").join("out_q85.jpg");
            assert!(
                same_path(&planned_real, &planned_via_junc),
                "planned non-existent output through junction must match real path"
            );

            let _ = std::process::Command::new("cmd")
                .args(["/C", "rmdir", &junc_dir.to_string_lossy()])
                .status();
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn trim_5mm_with_print_w20cm_dpi300_exact_width_and_margins() {
        // 500x400 canvas with a 200x100 opaque subject inside.
        let mut rgba = RgbaImage::from_pixel(500, 400, Rgba([0, 0, 0, 0]));
        for y in 120..220 {
            for x in 100..300 {
                rgba.put_pixel(x, y, Rgba([30, 120, 210, 255]));
            }
        }
        let png = encode_rgba_png(&rgba);

        let mut cfg = config_default();
        cfg.format = ImageFormat::Png;
        cfg.dpi = 300;
        cfg.print_w_cm = Some(20.0);
        cfg.trim = Some(TrimMargin::Mm(5.0));
        resolve_print(&mut cfg).unwrap();

        let (mut decoded, upscale) = run_pipeline(&png, &cfg, None, None, None, None).unwrap();
        let out = decoded.img.as_rgba8().expect("stays Rgba8");
        // w20cm @ 300 DPI = 2362 px; 5mm @ 300 DPI = 59 px on all 4 sides.
        // inner = 2244 x 1122 -> total = 2362 x 1240.
        assert_eq!(out.width(), 2362);
        assert_eq!(out.height(), 1122 + 2 * 59);
        assert!(upscale.is_some(), "subject was upscaled from 200x100 to 2244x1122");

        // Exact 59 px transparent margins on all 4 sides.
        assert_eq!(out.get_pixel(58, out.height() / 2).0[3], 0);
        assert_eq!(out.get_pixel(59, out.height() / 2).0[3], 255);
        assert_eq!(out.get_pixel(out.width() - 59, out.height() / 2).0[3], 0);
        assert_eq!(out.get_pixel(out.width() - 60, out.height() / 2).0[3], 255);
        assert_eq!(out.get_pixel(out.width() / 2, 58).0[3], 0);
        assert_eq!(out.get_pixel(out.width() / 2, 59).0[3], 255);
        assert_eq!(out.get_pixel(out.width() / 2, out.height() - 59).0[3], 0);
        assert_eq!(out.get_pixel(out.width() / 2, out.height() - 60).0[3], 255);
        decoded.release_permit();
    }

    #[test]
    fn trim_0_5cm_with_print_w200mm_dpi300_exact_width_and_margins() {
        let mut rgba = RgbaImage::from_pixel(500, 400, Rgba([0, 0, 0, 0]));
        for y in 120..220 {
            for x in 100..300 {
                rgba.put_pixel(x, y, Rgba([30, 120, 210, 255]));
            }
        }
        let png = encode_rgba_png(&rgba);

        let (mut cfg, _) = parse_cli(
            config_default(),
            &["SeaMaestro.exe", "--trim", "0.5cm", "--dpi", "300", "--format", "png", "in.png"],
        )
        .unwrap();
        assert_eq!(cfg.trim, Some(TrimMargin::Cm(0.5)));
        assert!(apply_size_spec(&mut cfg, "w200mm").unwrap());
        resolve_print(&mut cfg).unwrap();

        let (mut decoded, _) = run_pipeline(&png, &cfg, None, None, None, None).unwrap();
        let out = decoded.img.as_rgba8().expect("stays Rgba8");
        assert_eq!(out.width(), 2362);
        assert_eq!(out.height(), 1122 + 2 * 59);
        assert_eq!(out.get_pixel(58, out.height() / 2).0[3], 0);
        assert_eq!(out.get_pixel(59, out.height() / 2).0[3], 255);
        assert_eq!(out.get_pixel(out.width() - 59, out.height() / 2).0[3], 0);
        assert_eq!(out.get_pixel(out.width() - 60, out.height() / 2).0[3], 255);
        assert_eq!(out.get_pixel(out.width() / 2, 58).0[3], 0);
        assert_eq!(out.get_pixel(out.width() / 2, 59).0[3], 255);
        assert_eq!(out.get_pixel(out.width() / 2, out.height() - 59).0[3], 0);
        assert_eq!(out.get_pixel(out.width() / 2, out.height() - 60).0[3], 255);
        decoded.release_permit();
    }

    #[test]
    fn trim_20px_with_500x500_bg_white_contain_centers_without_dark_halo() {
        // 400x300 transparent canvas with a bright yellow 300x100 subject (+ soft anti-aliased fringe).
        let mut rgba = RgbaImage::from_pixel(400, 300, Rgba([0, 0, 0, 0]));
        for y in 80..180 {
            for x in 50..350 {
                rgba.put_pixel(x, y, Rgba([255, 240, 80, 255]));
            }
        }
        let png = encode_rgba_png(&rgba);

        let mut cfg = config_default();
        cfg.format = ImageFormat::Png;
        cfg.trim = Some(TrimMargin::Px(20));
        cfg.target_size = Some(Size::Dimensions(500, 500));
        cfg.bg_color = Some("white".to_string());

        let (mut decoded, upscale) = run_pipeline(&png, &cfg, None, None, None, None).unwrap();
        let rgb = decoded.img.to_rgb8();
        assert_eq!((rgb.width(), rgb.height()), (500, 500));
        let note = upscale.expect("300x100 -> 460x153 is an upscale");
        assert_eq!((note.w0, note.h0, note.tw, note.th), (300, 100, 460, 153));

        // Left/right white margins are exactly 20 px; top/bottom are >= 20 px (173 / 174).
        for x in 0..20 {
            assert_eq!(rgb.get_pixel(x, 250).0, [255, 255, 255], "left margin x={x} must be white");
            assert_eq!(rgb.get_pixel(499 - x, 250).0, [255, 255, 255], "right margin x={} must be white", 499 - x);
        }
        assert_eq!(rgb.get_pixel(20, 250).0, [255, 240, 80]);
        assert_eq!(rgb.get_pixel(479, 250).0, [255, 240, 80]);
        for y in 0..173 {
            assert_eq!(rgb.get_pixel(250, y).0, [255, 255, 255]);
        }
        for y in (173 + 153)..500 {
            assert_eq!(rgb.get_pixel(250, y).0, [255, 255, 255]);
        }
        assert_eq!(rgb.get_pixel(250, 173).0, [255, 240, 80]);
        assert_eq!(rgb.get_pixel(250, 173 + 152).0, [255, 240, 80]);
        decoded.release_permit();

        // Also test soft-edged yellow subject resized + flattened onto white: zero dark halo!
        let mut soft_rgba = rgba;
        for y in 80..180 {
            soft_rgba.put_pixel(49, y, Rgba([255, 240, 80, 12]));
            soft_rgba.put_pixel(350, y, Rgba([255, 240, 80, 12]));
        }
        let soft_png = encode_rgba_png(&soft_rgba);
        let (mut decoded_soft, _) = run_pipeline(&soft_png, &cfg, None, None, None, None).unwrap();
        let soft_rgb = decoded_soft.img.to_rgb8();
        assert_eq!((soft_rgb.width(), soft_rgb.height()), (500, 500));
        // Check entire horizontal slice across the subject and boundary:
        // R must never dip below 250 and G must never dip below 235 (no dark/gray halo on yellow->white edge).
        for x in 0..500 {
            let p = soft_rgb.get_pixel(x, 250).0;
            assert!(
                p[0] >= 250 && p[1] >= 235 && p[2] >= 75,
                "dark halo detected at x={x}: {p:?}"
            );
        }
        decoded_soft.release_permit();
    }

    #[test]
    fn trim_5mm_with_print_w20cm_h10cm_dpi300_contain_fits_exact_canvas() {
        // Tall 100x200 subject inside 400x400 canvas.
        let mut rgba = RgbaImage::from_pixel(400, 400, Rgba([0, 0, 0, 0]));
        for y in 100..300 {
            for x in 150..250 {
                rgba.put_pixel(x, y, Rgba([40, 180, 90, 255]));
            }
        }
        let png = encode_rgba_png(&rgba);

        let mut cfg = config_default();
        cfg.format = ImageFormat::Png;
        cfg.dpi = 300;
        cfg.print_w_cm = Some(20.0);
        cfg.print_h_cm = Some(10.0);
        cfg.trim = Some(TrimMargin::Mm(5.0));
        resolve_print(&mut cfg).unwrap();

        let (mut decoded, _) = run_pipeline(&png, &cfg, None, None, None, None).unwrap();
        let out = decoded.img.as_rgba8().expect("stays Rgba8");
        assert_eq!((out.width(), out.height()), (2362, 1181));

        // Top and bottom margins are exactly 59 px (height-limited); left/right are well above 59 px.
        assert_eq!(out.get_pixel(1181, 58).0[3], 0);
        assert_eq!(out.get_pixel(1181, 59).0[3], 255);
        assert_eq!(out.get_pixel(1181, 1181 - 59).0[3], 0);
        assert_eq!(out.get_pixel(1181, 1181 - 60).0[3], 255);
        for x in 0..59 {
            assert_eq!(out.get_pixel(x, 590).0[3], 0);
            assert_eq!(out.get_pixel(2361 - x, 590).0[3], 0);
        }
        decoded.release_permit();
    }

    #[test]
    fn trim_50_percent_with_w1000_square_object_produces_1000x1000_with_250px_pad() {
        let mut rgba = RgbaImage::from_pixel(300, 300, Rgba([0, 0, 0, 0]));
        for y in 100..200 {
            for x in 100..200 {
                rgba.put_pixel(x, y, Rgba([200, 50, 100, 255]));
            }
        }
        let png = encode_rgba_png(&rgba);

        let mut cfg = config_default();
        cfg.format = ImageFormat::Png;
        cfg.trim = Some(TrimMargin::Percent(50.0));
        cfg.target_size = Some(Size::Width(1000));

        let (mut decoded, _) = run_pipeline(&png, &cfg, None, None, None, None).unwrap();
        let out = decoded.img.as_rgba8().expect("stays Rgba8");
        assert_eq!((out.width(), out.height()), (1000, 1000));
        // Subject occupies [250..750, 250..750] (500x500), pad = 250 px on all 4 sides.
        assert_eq!(out.get_pixel(249, 500).0[3], 0);
        assert_eq!(out.get_pixel(250, 500).0[3], 255);
        assert_eq!(out.get_pixel(749, 500).0[3], 255);
        assert_eq!(out.get_pixel(750, 500).0[3], 0);
        assert_eq!(out.get_pixel(500, 249).0[3], 0);
        assert_eq!(out.get_pixel(500, 250).0[3], 255);
        assert_eq!(out.get_pixel(500, 749).0[3], 255);
        assert_eq!(out.get_pixel(500, 750).0[3], 0);
        decoded.release_permit();
    }

    #[test]
    fn impossible_fixed_trim_margin_errors_cleanly_while_max_stage5_scales_pad_to_500px() {
        // 1) Explicit impossible fixed margin (--trim 60px --size w100) returns a clean error.
        let mut small = RgbaImage::from_pixel(100, 100, Rgba([0, 0, 0, 0]));
        for y in 20..80 {
            for x in 20..80 {
                small.put_pixel(x, y, Rgba([10, 100, 200, 255]));
            }
        }
        let small_png = encode_rgba_png(&small);
        let mut bad_cfg = config_default();
        bad_cfg.format = ImageFormat::Png;
        bad_cfg.trim = Some(TrimMargin::Px(60));
        bad_cfg.target_size = Some(Size::Width(100));
        let err = run_pipeline(&small_png, &bad_cfg, None, None, None, None)
            .err()
            .expect("--trim 60px --size w100 must return an error");
        let msg_text = err.to_string();
        assert!(
            msg_text.contains("60") && msg_text.contains("100"),
            "error should explain margin vs target size, got: {msg_text}"
        );

        // 2) Large noisy transparent PNG with --trim 300px --max 20KB passes Stage 5 down to 500 px without error.
        let dir = std::env::temp_dir().join(format!(
            "seamaestro_trim_stage5_{}_{:08x}",
            std::process::id(),
            fastrand::u32(..)
        ));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("big_card.png");
        let output = dir.join("big_card_trim300.png");

        let mut big = RgbaImage::from_pixel(1200, 1200, Rgba([0, 0, 0, 0]));
        let mut state: u32 = 0xCAFE_BABE;
        for y in 100..1100 {
            for x in 100..1100 {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let r = (state >> 24) as u8;
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let g = (state >> 24) as u8;
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let b = (state >> 24) as u8;
                big.put_pixel(x, y, Rgba([r, g, b, 255]));
            }
        }
        fs::write(&input, encode_rgba_png(&big)).unwrap();

        let mut cfg = config_default();
        cfg.format = ImageFormat::Png; // lossless -> skips Stage 4, goes straight to Stage 5 resize down to 500 px
        cfg.trim = Some(TrimMargin::Px(300));
        cfg.max_bytes = Some(20_000);

        let staging = max_size::StagingDir::create_near(&dir).unwrap();
        let tasks = vec![(input.clone(), output.clone())];
        let res = run_max_engine(&tasks, staging.path(), &cfg, 20_000, 1, &None);
        staging.cleanup();

        let entry = match &res.entries[0] {
            TaskOutcome::Ok(e) => e,
            TaskOutcome::Err(err) => panic!("Stage 5 with --trim 300px must not fail, got: {err}"),
        };
        assert_eq!(entry.out_w.max(entry.out_h), max_size::MIN_LONG_SIDE);
        assert!(
            entry.final_path.file_name().unwrap().to_string_lossy().contains("_trim300"),
            "trim_pad_scale must not alter _trim300 filename suffix"
        );
        let raw_out = fs::read(&entry.final_path).unwrap();
        let (img_out, _, _) = decode_image(&raw_out, Some(&entry.final_path), None, None, false).unwrap();
        let out_rgba = img_out.as_rgba8().unwrap();
        assert_eq!((out_rgba.width(), out_rgba.height()), (500, 500));
        // Scaled pad = round(300 * 500 / 1600) = 94 px; outer margins must be transparent, center opaque.
        assert_eq!(out_rgba.get_pixel(93, 250).0[3], 0);
        assert_eq!(out_rgba.get_pixel(94, 250).0[3], 255);
        assert_eq!(out_rgba.get_pixel(250, 250).0[3], 255);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn opaque_jpeg_bypasses_trim_into_standard_cover_crop_and_svg_renders_crisp_w20cm() {
        // 1) Opaque JPEG 400x200 + --trim 20px --size 100x100 bypasses trim -> standard 100x100 cover-crop.
        let mut rgb = image::RgbImage::from_pixel(400, 200, image::Rgb([20, 80, 180]));
        for y in 0..200 {
            for x in 100..300 {
                rgb.put_pixel(x, y, image::Rgb([240, 200, 40]));
            }
        }
        let mut enc_cfg = config_default();
        enc_cfg.format = ImageFormat::Jpeg;
        enc_cfg.quality = 95;
        let jpeg = crate::encode::encode_to_vec(&image::DynamicImage::ImageRgb8(rgb), &enc_cfg, None, None).unwrap();

        let mut cfg = config_default();
        cfg.format = ImageFormat::Png;
        cfg.trim = Some(TrimMargin::Px(20));
        cfg.target_size = Some(Size::Dimensions(100, 100));

        let (mut decoded, _) = run_pipeline(&jpeg, &cfg, None, None, None, None).unwrap();
        let out_rgb = decoded.img.to_rgb8();
        assert_eq!((out_rgb.width(), out_rgb.height()), (100, 100));
        // Center cover-crop of 400x200 keeps [100..300, 0..200] which is all yellow -> corner (0,0) is yellow, no white/transparent pad.
        let corner = out_rgb.get_pixel(0, 0).0;
        assert!(corner[0] > 200 && corner[1] > 160 && corner[2] < 80, "expected cover-cropped yellow corner, got {corner:?}");
        decoded.release_permit();

        // 2) Small SVG 100x100 + --trim 5mm --size w20cm --dpi 300 renders crisply to exact 2362 px width & 59 px pad.
        let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100"><rect x="25" y="35" width="50" height="25" fill="#1188dd"/></svg>"##;
        let parsed = decode::parse_svg(svg_bytes, None).unwrap();
        let mut svg_cfg = config_default();
        svg_cfg.format = ImageFormat::Png;
        svg_cfg.dpi = 300;
        svg_cfg.print_w_cm = Some(20.0);
        svg_cfg.trim = Some(TrimMargin::Mm(5.0));
        resolve_print(&mut svg_cfg).unwrap();

        let svg_render = svg_render_dims((parsed.width, parsed.height), &svg_cfg);
        assert_eq!(svg_render.0, (2362, 2362));
        let (mut decoded_svg, _) = run_pipeline(svg_bytes, &svg_cfg, None, Some(&parsed), Some(svg_render), None).unwrap();
        let out_svg = decoded_svg.img.as_rgba8().unwrap();
        assert_eq!(out_svg.width(), 2362);
        // Exact 59 px transparent margin on left/right (outermost rect edge pixel may be anti-aliased by resvg at fractional 25*23.62 = 590.5).
        assert_eq!(out_svg.get_pixel(58, out_svg.height() / 2).0[3], 0);
        assert!(out_svg.get_pixel(59, out_svg.height() / 2).0[3] >= trim::ALPHA_WEAK_U8);
        assert_eq!(out_svg.get_pixel(70, out_svg.height() / 2).0[3], 255);
        assert_eq!(out_svg.get_pixel(out_svg.width() - 59, out_svg.height() / 2).0[3], 0);
        assert!(out_svg.get_pixel(out_svg.width() - 60, out_svg.height() / 2).0[3] >= trim::ALPHA_WEAK_U8);
        assert_eq!(out_svg.get_pixel(out_svg.width() - 71, out_svg.height() / 2).0[3], 255);
        decoded_svg.release_permit();
    }

    #[test]
    fn encode_permit_grows_or_rejects_after_trim_expands_jxl_encode_need() {
        // 1) Unit check on a tight 720 MB budget: 1000x10000 JXL encode_need (~1152 MB) must be rejected.
        let encode_1000x10000 = encode_need_for(1000, 10000, ImageFormat::Jxl);
        assert!(encode_1000x10000 > 1_000_000_000);
        let tight = crate::decode::MemBudget::new_for_test(720 * 1024 * 1024);
        assert!(tight.acquire(100 * 1024 * 1024));
        let mut permit_tight = MemPermit {
            budget: &tight,
            need: 100 * 1024 * 1024,
        };
        assert!(
            adjust_permit_for_encode(&mut permit_tight, encode_1000x10000, 0, None).is_err(),
            "encode_need exceeding budget total must be rejected"
        );
        drop(permit_tight);
        assert_eq!(tight.used(), 0);

        // 2) Unit check on a 1300 MB budget where a cached entry blocks immediate growth:
        // adjust_permit_for_encode must evict the cache entry and grow the permit cleanly.
        let room = crate::decode::MemBudget::new_for_test(1300 * 1024 * 1024);
        assert!(room.acquire(100 * 1024 * 1024));
        let mut permit_room = MemPermit {
            budget: &room,
            need: 100 * 1024 * 1024,
        };
        assert!(room.acquire(400 * 1024 * 1024));
        struct SingleEvictor<'a>(std::sync::Mutex<Option<MemPermit<'a>>>);
        impl MemEvictor for SingleEvictor<'_> {
            fn cache_gen(&self) -> u64 {
                0
            }
            fn evict_one(&self) -> bool {
                self.0.lock().unwrap().take().is_some()
            }
        }
        let evictor = SingleEvictor(std::sync::Mutex::new(Some(MemPermit {
            budget: &room,
            need: 400 * 1024 * 1024,
        })));
        adjust_permit_for_encode(&mut permit_room, encode_1000x10000, 0, Some(&evictor))
            .expect("evicting cached permit should let encode permit grow");
        assert_eq!(permit_room.need, encode_1000x10000);
        assert!(evictor.0.lock().unwrap().is_none());
        drop(evictor);
        drop(permit_room);
        assert_eq!(room.used(), 0);

        // 3) Pipeline check: 1000x1000 PNG with a 100x1000 vertical strip + --trim=0 --size w1000 --format jxl
        // expands to 1000x10000; if host budget can hold it, Decoded.permit.need must grow to encode_need_for(1000, 10000, Jxl).
        let mut rgba = RgbaImage::from_pixel(1000, 1000, Rgba([0, 0, 0, 0]));
        for y in 0..1000 {
            for x in 450..550 {
                rgba.put_pixel(x, y, Rgba([40, 120, 200, 255]));
            }
        }
        let png = encode_rgba_png(&rgba);
        let mut cfg = config_default();
        cfg.trim = Some(TrimMargin::Px(0));
        cfg.target_size = Some(Size::Width(1000));
        cfg.format = ImageFormat::Jxl;
        let full_encode = encode_1000x10000.saturating_add(png.len() as u64);
        match run_pipeline(&png, &cfg, None, None, None, None) {
            Ok((mut decoded, _)) => {
                assert_eq!((decoded.img.width(), decoded.img.height()), (1000, 10000));
                assert_eq!(
                    decoded.permit.as_ref().map(|p| p.need),
                    Some(full_encode),
                    "Decoded.permit must grow to cover full 1000x10000 JXL encode_need"
                );
                decoded.release_permit();
            }
            Err(_) => {
                assert!(
                    full_encode > mem_budget().total(),
                    "pipeline may only refuse when host budget < full JXL encode need"
                );
            }
        }
    }

    #[test]
    fn quality_range_is_checked_before_encoding() {
        for value in ["0", "101", "256"] {
            assert!(cli_command().try_get_matches_from(["SeaMaestro", "--quality", value]).is_err());
        }
        for value in ["1", "85", "100"] {
            assert!(cli_command().try_get_matches_from(["SeaMaestro", "--quality", value]).is_ok());
        }
    }

    #[test]
    fn integer_exports_normalize_hdr_and_preserve_16bit_inputs() {
        let mut c = config_default();
        let src = image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
            1, 1, image::Rgb([-0.5, 0.5, 1.5]),
        ));
        for format in [ImageFormat::Png, ImageFormat::Tiff] {
            c.format = format;
            let normalized = downscale_depth(src.clone(), &c);
            assert_eq!(normalized.as_rgb16().unwrap().as_raw(), &[0u16, 32768, 65535]);
            let bytes = crate::encode::encode_to_vec(&normalized, &c, None, None).unwrap();
            let decoded = crate::decode::decode_with_limits(&bytes).unwrap().0;
            assert_eq!(downscale_depth(decoded, &c), normalized);
        }
    }

    #[test]
    fn review_fractional_svg_uses_viewport_for_render_and_preflight() {
        let raw = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1.5" height="2"><circle r="1"/></svg>"#;
        let svg = decode::parse_svg(raw, None).unwrap();
        let mut c = config_default();
        for (size, expected) in [(Size::LongEdge(200), (150, 200)), (Size::Width(90), (90, 120)),
                                 (Size::Percent(20.), (30, 40)), (Size::Height(40), (30, 40))] {
            c.target_size = Some(size);
            let render = parsed_svg_dims(&svg, &c);
            assert_eq!(render, (expected, true));
            let (decoded, _) = run_pipeline(raw, &c, None, Some(&svg), Some(render), None).unwrap();
            assert_eq!((decoded.img.width(), decoded.img.height()), expected);
        }
    }

    #[test]
    fn review_crop_keeps_jpeg_detail_until_page_size_is_known() {
        let mut c = config_default();
        c.target_size = Some(Size::LongEdge(800));
        let scale = |c: &Config| preflight_with_orient(true, c, false, (4000, 3000), None).dct_n;
        assert!(scale(&c).is_some());
        c.crop = true;
        assert!(scale(&c).is_none());
    }

    #[test]
    fn jpeg_scaled_blocks_do_not_change_aspect_ratio() {
        let photo = image::DynamicImage::new_rgb8(1500, 1125);
        let jpeg = crate::encode::encode_to_vec(&photo, &config_default(), None, None).unwrap();
        let mut c = config_default();
        c.format = ImageFormat::Png;
        for (size, target) in [
            (Size::Width(400), (400, 300)),
            (Size::Height(600), (800, 600)),
            (Size::LongEdge(512), (512, 384)),
            (Size::MaxLongEdge(500), (500, 375)),
            (Size::Dimensions(400, 400), (400, 400)),
        ] {
            c.target_size = Some(size);
            let (mut d, note) = run_pipeline(&jpeg, &c, None, None, None, None).unwrap();
            assert_eq!((d.img.width(), d.img.height()), target);
            assert!(note.is_none());
            d.release_permit();
        }
        c.crop = true;
        c.target_size = Some(Size::Width(400));
        assert!(!preflight_with_orient(true, &c, false, (1500, 1125), None).exact);
    }

    #[test]
    fn jpeg_dct_downscale_restored_for_plain_percent_without_double_scaling() {
        // Helper: 400x300 RGB JPEG
        let rgb = image::RgbImage::from_pixel(400, 300, image::Rgb([80, 140, 200]));
        let mut enc_cfg = config_default();
        enc_cfg.format = ImageFormat::Jpeg;
        enc_cfg.quality = 90;
        let jpeg =
            crate::encode::encode_to_vec(&image::DynamicImage::ImageRgb8(rgb), &enc_cfg, None, None)
                .unwrap();

        // 1) Plain --size 25% without --trim: dct_n = Some(2), output = 100x75 (NOT 25x18).
        let mut c25 = config_default();
        c25.format = ImageFormat::Png;
        c25.target_size = Some(Size::Percent(0.25));
        let pf25 = preflight_with_orient(true, &c25, false, (400, 300), None);
        assert_eq!(pf25.dct_n, Some(2));
        assert_eq!(pf25.target, (100, 75));
        let (mut d25, up25) = run_pipeline(&jpeg, &c25, None, None, None, None).unwrap();
        assert_eq!((d25.img.width(), d25.img.height()), (100, 75));
        assert!(up25.is_none());
        d25.release_permit();

        // 2) Plain --size 40% without --trim: dct_n = Some(4), output = exact 160x120 (NOT 80x60!).
        let mut c40 = config_default();
        c40.format = ImageFormat::Png;
        c40.target_size = Some(Size::Percent(0.40));
        let pf40 = preflight_with_orient(true, &c40, false, (400, 300), None);
        assert_eq!(pf40.dct_n, Some(4));
        assert_eq!(pf40.target, (160, 120));
        let (mut d40, up40) = run_pipeline(&jpeg, &c40, None, None, None, None).unwrap();
        assert_eq!((d40.img.width(), d40.img.height()), (160, 120));
        assert!(up40.is_none());
        d40.release_permit();

        // 3) --trim=0 --size 50%: dct_n = None, output = exact 200x150 (no double %).
        let mut c_trim = config_default();
        c_trim.format = ImageFormat::Png;
        c_trim.trim = Some(TrimMargin::Px(0));
        c_trim.target_size = Some(Size::Percent(0.50));
        let pf_trim = preflight_with_orient(true, &c_trim, false, (400, 300), None);
        assert_eq!(pf_trim.dct_n, None);
        let (mut d_trim, _) = run_pipeline(&jpeg, &c_trim, None, None, None, None).unwrap();
        assert_eq!((d_trim.img.width(), d_trim.img.height()), (200, 150));
        d_trim.release_permit();

        // 4) Large 12000x8000 JPEG --size 25% without --trim uses DCT 2/8 -> 3000x2000 and fits 256 MB (SEAMAESTRO_RAM_MB=400).
        let pf_big = preflight_with_orient(true, &c25, false, (12000, 8000), None);
        assert_eq!(pf_big.dct_n, Some(2));
        assert_eq!(pf_big.target, (3000, 2000));
        let mut c25_jpg = config_default();
        c25_jpg.format = ImageFormat::Jpeg;
        c25_jpg.target_size = Some(Size::Percent(0.25));
        let need_big = compute_need_inner(
            &jpeg,
            12000,
            8000,
            3000,
            2000,
            (3000, 2000),
            false,
            &c25_jpg,
        );
        assert!(
            need_big < 256 * 1024 * 1024,
            "12000x8000 JPEG --size 25% via DCT 2/8 must fit in 256 MB budget, got {need_big}"
        );
    }

    #[test]
    fn rename_no_replace_and_auto_named_publish_never_overwrite_existing_files() {
        let dir = std::env::temp_dir().join(format!(
            "seamaestro_noreplace_{}_{:08x}",
            std::process::id(),
            fastrand::u32(..)
        ));
        fs::create_dir_all(&dir).unwrap();

        // 1) rename_no_replace refuses to clobber an existing target and leaves both files intact.
        let src = dir.join("src.bin");
        let dst = dir.join("dst.bin");
        fs::write(&src, b"NEW_DATA").unwrap();
        fs::write(&dst, b"EXISTING").unwrap();
        let err = rename_no_replace(&src, &dst)
            .expect_err("rename_no_replace must refuse existing dst");
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&dst).unwrap(), b"EXISTING");
        assert_eq!(fs::read(&src).unwrap(), b"NEW_DATA");

        // 2) atomic_write_no_replace chooses the next free name (_1) and preserves both files.
        let published = atomic_write_no_replace(&dst, b"SECOND").unwrap();
        assert_ne!(published, dst);
        assert_eq!(published.file_name().unwrap(), "dst_1.bin");
        assert_eq!(fs::read(&dst).unwrap(), b"EXISTING");
        assert_eq!(fs::read(&published).unwrap(), b"SECOND");

        // 3) finalize_staged_file(allow_replace = false) picks _2 when dst and dst_1 exist.
        let published2 = finalize_staged_file(&src, &dst, false).unwrap();
        assert_eq!(published2.file_name().unwrap(), "dst_2.bin");
        assert!(!src.exists());
        assert_eq!(fs::read(&dst).unwrap(), b"EXISTING");
        assert_eq!(fs::read(&published).unwrap(), b"SECOND");
        assert_eq!(fs::read(&published2).unwrap(), b"NEW_DATA");

        // 4) Explicit single --output (allow_replace = true) still overwrites existing dst.
        let src2 = dir.join("src2.bin");
        fs::write(&src2, b"EXPLICIT_OVERWRITE").unwrap();
        let replaced = finalize_staged_file(&src2, &dst, true).unwrap();
        assert_eq!(replaced, dst);
        assert_eq!(fs::read(&dst).unwrap(), b"EXPLICIT_OVERWRITE");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage5_max_preserves_upscale_cap_and_pdf_preview_restores_trim_pad_scale() {
        // 1) capped_target_size uses LongEdge when base size allowed upscaling, MaxLongEdge otherwise.
        assert!(matches!(
            capped_target_size(Some(&Size::LongEdge(2000)), 500),
            Some(Size::LongEdge(500))
        ));
        assert!(matches!(
            capped_target_size(None, 500),
            Some(Size::MaxLongEdge(500))
        ));
        assert!(matches!(
            capped_target_size(Some(&Size::MaxLongEdge(2000)), 500),
            Some(Size::MaxLongEdge(500))
        ));

        // 2) 100x100 object + --trim=100 --size 2000 --format bmp --max 200kb -> Stage 5 cap=500 yields 500x500 (NOT 150x150).
        let dir = std::env::temp_dir().join(format!(
            "seamaestro_stage5_up_{}_{:08x}",
            std::process::id(),
            fastrand::u32(..)
        ));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("obj100.png");
        let output = dir.join("obj100_2000_trim100.bmp");
        let mut rgba = RgbaImage::from_pixel(140, 140, Rgba([0, 0, 0, 0]));
        for y in 20..120 {
            for x in 20..120 {
                rgba.put_pixel(x, y, Rgba([((x * 7) % 255) as u8, ((y * 11) % 255) as u8, 120, 255]));
            }
        }
        fs::write(&input, encode_rgba_png(&rgba)).unwrap();

        let mut bmp_cfg = config_default();
        bmp_cfg.format = ImageFormat::Bmp;
        bmp_cfg.trim = Some(TrimMargin::Px(100));
        bmp_cfg.target_size = Some(Size::LongEdge(2000));
        bmp_cfg.max_bytes = Some(200_000);

        let staging = max_size::StagingDir::create_near(&dir).unwrap();
        let res = run_max_engine(
            &[(input.clone(), output.clone())],
            staging.path(),
            &bmp_cfg,
            200_000,
            1,
            &None,
        );
        staging.cleanup();
        let entry = match &res.entries[0] {
            TaskOutcome::Ok(e) => e,
            TaskOutcome::Err(err) => panic!("Stage 5 BMP failed: {err}"),
        };
        assert_eq!(
            (entry.out_w, entry.out_h),
            (500, 500),
            "previously upscaled 2000x2000 frame must cap cleanly to 500x500, not collapse to 150x150"
        );

        // 3) PDF + --trim=300 --max 20kb --preview: StagedEntry preserves trim_pad_scale so write_final_preview succeeds.
        let pdf_in = dir.join("big_card.png");
        let pdf_out = dir.join("big_card_trim300.pdf");
        let preview_dir = dir.join("previews");
        let mut big = RgbaImage::from_pixel(1200, 1200, Rgba([0, 0, 0, 0]));
        let mut state: u32 = 0xDEAD_BEEF;
        for y in 100..1100 {
            for x in 100..1100 {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let r = (state >> 24) as u8;
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let g = (state >> 24) as u8;
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let b = (state >> 24) as u8;
                big.put_pixel(x, y, Rgba([r, g, b, 255]));
            }
        }
        fs::write(&pdf_in, encode_rgba_png(&big)).unwrap();

        let mut pdf_cfg = config_default();
        pdf_cfg.format = ImageFormat::Pdf;
        pdf_cfg.trim = Some(TrimMargin::Px(300));
        pdf_cfg.max_bytes = Some(20_000);
        pdf_cfg.preview_dir = Some(preview_dir.to_string_lossy().into_owned());

        let staging2 = max_size::StagingDir::create_near(&dir).unwrap();
        let res2 = run_max_engine(
            &[(pdf_in.clone(), pdf_out.clone())],
            staging2.path(),
            &pdf_cfg,
            20_000,
            1,
            &None,
        );
        staging2.cleanup();
        let pdf_entry = match &res2.entries[0] {
            TaskOutcome::Ok(e) => e,
            TaskOutcome::Err(err) => panic!("Stage 5 PDF failed: {err}"),
        };
        // The old fixed 500 px cap used only ~14 KB. Restore detail when
        // possible, then reproduce the winning trim geometry in the preview.
        assert!(res2.limit_met && res2.out_total <= 20_000 && res2.out_total >= 18_000);
        assert!(res2.passes <= 5);
        assert!(pdf_entry.long_side() > max_size::MIN_LONG_SIDE);
        assert_eq!(pdf_entry.out_w, pdf_entry.out_h);
        assert_eq!(res2.applied_cap, Some(pdf_entry.long_side()));
        let pdf = fs::read(&pdf_entry.final_path).unwrap();
        assert_eq!(pdf.len() as u64, res2.out_total);
        assert!(String::from_utf8_lossy(&pdf).contains(
            &format!("/Width {} /Height {}", pdf_entry.out_w, pdf_entry.out_h)
        ));
        assert!(
            pdf_entry.trim_pad_scale.is_some(),
            "Stage 5 must preserve trim_pad_scale on StagedEntry"
        );
        write_final_preview(pdf_entry, &pdf_cfg, None)
            .expect("write_final_preview must restore trim_pad_scale without impossible-margin error");
        let preview_files: Vec<_> = fs::read_dir(&preview_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .collect();
        assert_eq!(preview_files.len(), 1, "expected 1 preview PNG");
        let p_bytes = fs::read(&preview_files[0]).unwrap();
        let (p_img, _, _) = decode_image(&p_bytes, Some(&preview_files[0]), None, None, false).unwrap();
        assert_eq!((p_img.width(), p_img.height()), (pdf_entry.out_w, pdf_entry.out_h));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn trim_dimensions_memory_estimate_and_svg_proportional_clamp_and_threads_cap() {
        // 1) RGBA 1x10000 + --trim=0 --size 1000x1000 must NOT inflate pre-decode estimate via cover-crop (1000x10_000_000).
        let strip = RgbaImage::from_pixel(1, 10000, Rgba([10, 200, 90, 255]));
        let png = encode_rgba_png(&strip);
        let mut cfg = config_default();
        cfg.format = ImageFormat::Png;
        cfg.trim = Some(TrimMargin::Px(0));
        cfg.target_size = Some(Size::Dimensions(1000, 1000));

        let pre_need = compute_need_inner(&png, 1, 10000, 1, 10000, (1, 10000), false, &cfg);
        let post_need = post_decode_stage_need((1, 10000), (1000, 1000), 4, true, &cfg);
        assert!(
            pre_need < 256 * 1024 * 1024 && post_need < 256 * 1024 * 1024,
            "1x10000 --trim=0 --size 1000x1000 estimate inflated: pre={pre_need}, post={post_need}"
        );
        let (mut decoded, _) = run_pipeline(&png, &cfg, None, None, None, None).unwrap();
        assert_eq!((decoded.img.width(), decoded.img.height()), (1000, 1000));
        decoded.release_permit();

        // 2) SVG 65536x256 with --trim clamps both axes proportionally to 32768x128.
        let mut svg_cfg = config_default();
        svg_cfg.trim = Some(TrimMargin::Px(0));
        let ((rw, rh), exact) = svg_render_dims((65536, 256), &svg_cfg);
        assert_eq!((rw, rh), (32768, 128));
        assert!(!exact);

        // 3) effective_threads caps excessive values to <= 64 while preserving 0 (auto) and 1.
        assert_eq!(effective_threads(0), 0);
        assert_eq!(effective_threads(1), 1);
        let capped = effective_threads(9999);
        assert!((1..=64).contains(&capped), "effective_threads(9999)={capped} out of 1..=64");
    }

    #[test]
    fn read_file_into_permit_respects_budget_bounds_and_grows_within_limit() {
        let dir = std::env::temp_dir().join(format!(
            "seamaestro_read_bound_{}_{:08x}",
            std::process::id(),
            fastrand::u32(..)
        ));
        fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join("payload.bin");
        let payload = vec![0xABu8; 200_000];
        fs::write(&file_path, &payload).unwrap();

        // Tight budget (100_000 B) must refuse 200_000 B file without exceeding permit.
        let tight = crate::decode::MemBudget::new_for_test(100_000);
        assert!(tight.acquire(50_000));
        let mut p_tight = MemPermit {
            budget: &tight,
            need: 50_000,
        };
        assert!(read_file_into_permit(&file_path, &mut p_tight, None).is_err());
        drop(p_tight);
        assert_eq!(tight.used(), 0);

        // Sufficient budget (300_000 B) starting from small permit (1024 B) grows cleanly.
        let ok_budget = crate::decode::MemBudget::new_for_test(300_000);
        assert!(ok_budget.acquire(1024));
        let mut p_ok = MemPermit {
            budget: &ok_budget,
            need: 1024,
        };
        let got = read_file_into_permit(&file_path, &mut p_ok, None).unwrap();
        assert_eq!(got.len(), payload.len());
        assert!(p_ok.need >= payload.len() as u64);
        drop(p_ok);
        assert_eq!(ok_budget.used(), 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resize_peak_cover_crop_estimate_matches_apply_resize_for_rgba16_dimensions() {
        // Minimal 26-byte PNG header declaring 4000x2000 16-bit RGBA (bit_depth=16, color_type=6).
        let mut png_hdr = vec![0u8; 26];
        png_hdr[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png_hdr[16..20].copy_from_slice(&4000u32.to_be_bytes());
        png_hdr[20..24].copy_from_slice(&2000u32.to_be_bytes());
        png_hdr[24] = 16;
        png_hdr[25] = 6;

        let mut cfg = config_default();
        cfg.format = ImageFormat::Png;
        cfg.target_size = Some(Size::Dimensions(4000, 4000));

        let (cl, ct, cw, ch) = cover_crop_box(4000, 2000, 4000, 4000);
        assert_eq!((cl, ct, cw, ch), (1000.0, 0.0, 2000.0, 2000.0));

        let expected_peak =
            trim::resize_peak_bytes_cropped(4000, 2000, cl, ct, cw, ch, 4000, 4000, 8, true);
        assert_eq!(expected_peak, 320_000_000);
        assert!(expected_peak > 256 * 1024 * 1024);

        let pre = compute_need_inner(&png_hdr, 4000, 2000, 4000, 2000, (4000, 2000), false, &cfg);
        let post = post_decode_stage_need((4000, 2000), (8000, 4000), 8, true, &cfg);
        assert!(
            pre >= expected_peak && post >= expected_peak,
            "pre ({pre}) and post ({post}) must cover cropped resize peak ({expected_peak})"
        );
    }
}

#[cfg(test)]
mod sprint_b_tests {
    use super::*;

    struct TestDir {
        path: PathBuf,
    }

    impl TestDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "smr_sprint_b_{}_{}_{:08x}",
                tag,
                std::process::id(),
                fastrand::u32(..)
            ));
            fs::create_dir_all(&p).unwrap();
            Self { path: p }
        }
        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn write_tiny_png(path: &Path, rgb: [u8; 3]) {
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).unwrap();
        }
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            8,
            8,
            image::Rgb(rgb),
        ));
        let mut bytes = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn f03_exclusive_temp_retries_collision_without_touching_sentinel() {
        let dir = TestDir::new("f03_temp_collision");
        let sentinel = dir.path().join("colliding.tmp");
        let fresh = dir.path().join("fresh.tmp");
        fs::write(&sentinel, b"FOREIGN_SENTINEL").unwrap();

        let (guard, mut file) = create_exclusive_temp_with(
            |attempt| {
                if attempt == 0 {
                    sentinel.clone()
                } else {
                    fresh.clone()
                }
            },
            4,
        )
        .unwrap();
        assert_eq!(normalized_path_key(guard.path()), normalized_path_key(&fresh));
        file.write_all(b"OWNED_PAYLOAD").unwrap();
        file.flush().unwrap();
        drop(file);
        // Simulate handled error: drop armed guard -> only owned file is removed.
        drop(guard);

        assert_eq!(
            fs::read(&sentinel).unwrap(),
            b"FOREIGN_SENTINEL",
            "foreign sentinel must never be overwritten or removed"
        );
        assert!(!fresh.exists(), "owned temp must be cleaned up on handled error");

        // When disarmed after publication, guard leaves the file intact.
        let (mut guard2, mut file2) = create_exclusive_temp_with(|_| fresh.clone(), 2).unwrap();
        file2.write_all(b"KEPT").unwrap();
        drop(file2);
        guard2.disarm();
        drop(guard2);
        assert_eq!(fs::read(&fresh).unwrap(), b"KEPT");
    }

    #[test]
    fn f03_preview_write_failure_leaves_no_partial_final_file_or_temp() {
        let dir = TestDir::new("f03_preview_fail");
        let sentinel_preview = dir.path().join("shot_preview.png");
        fs::write(&sentinel_preview, b"EXISTING_PREVIEW").unwrap();

        let err = publish_preview_with(dir.path(), "shot", None, |file| {
            file.write_all(b"PARTIAL_BYTES")?;
            Err(std::io::Error::other("simulated disk full"))
        });
        assert!(err.is_err());

        // Sentinel untouched, no _preview_1.png created, no leftover .tmp files.
        assert_eq!(fs::read(&sentinel_preview).unwrap(), b"EXISTING_PREVIEW");
        let entries: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["shot_preview.png".to_string()]);

        // Successful preview respects preview_avoid and no-replace suffixing.
        let mut avoid = HashSet::new();
        avoid.insert(normalized_path_key(&dir.path().join("shot_preview_1.png")));
        let published = publish_preview_with(dir.path(), "shot", Some(&avoid), |file| {
            file.write_all(b"COMPLETE_PNG")
        })
        .unwrap();
        assert_eq!(published.file_name().unwrap(), "shot_preview_2.png");
        assert_eq!(fs::read(&published).unwrap(), b"COMPLETE_PNG");
        assert_eq!(fs::read(&sentinel_preview).unwrap(), b"EXISTING_PREVIEW");
    }

    #[test]
    fn f03_cross_volume_copy_helper_and_pdf_sink_exclusive_preserve_sentinels() {
        let dir = TestDir::new("f03_copy_pdf");
        let src = dir.path().join("staged.bin");
        let payload: Vec<u8> = (0..(150 * 1024)).map(|i| (i % 251) as u8).collect();
        fs::write(&src, &payload).unwrap();

        let dst_anchor = dir.path().join("final.bin");
        let mut guard = copy_file_to_exclusive_temp(&fs_path(&src), &dst_anchor).unwrap();
        assert_eq!(fs::read(guard.path()).unwrap(), payload);
        let tmp_path = guard.path().to_path_buf();
        guard.disarm();
        drop(guard);
        assert!(tmp_path.exists());
        let _ = fs::remove_file(&tmp_path);

        // Armed guard cleans up temp on drop.
        let guard2 = copy_file_to_exclusive_temp(&fs_path(&src), &dst_anchor).unwrap();
        let tmp_path2 = guard2.path().to_path_buf();
        drop(guard2);
        assert!(!tmp_path2.exists());

        // PdfSink::create_exclusive refuses pre-existing sentinel without truncating it.
        let existing_pdf = dir.path().join("sentinel.pdf");
        fs::write(&existing_pdf, b"KEEP_ME_INTACT").unwrap();
        assert!(crate::pdf::PdfSink::create_exclusive(&existing_pdf).is_err());
        assert_eq!(fs::read(&existing_pdf).unwrap(), b"KEEP_ME_INTACT");
    }

    #[test]
    fn f01_file_identity_and_invocation_output_resolver() {
        let dir = TestDir::new("f01_resolver");
        let a = dir.path().join("a.png");
        let b = dir.path().join("b.png");
        let other = dir.path().join("other.png");
        let existing_dir = dir.path().join("existing_dir");
        write_tiny_png(&a, [255, 0, 0]);
        write_tiny_png(&b, [0, 0, 255]);
        write_tiny_png(&other, [0, 255, 0]);
        fs::create_dir_all(&existing_dir).unwrap();

        // File identity matches self & dotdot alias, differs for distinct files, fails safely on absent.
        let alias_a = dir.path().join("existing_dir").join("..").join("a.png");
        assert_eq!(file_identity(&a).unwrap(), file_identity(&alias_a).unwrap());
        assert_ne!(file_identity(&a).unwrap(), file_identity(&b).unwrap());
        assert!(file_identity(&dir.path().join("missing.png")).is_err());

        // T15-like multi-input --merge --output b.png refused before writes.
        let collected_two = CollectedInputs {
            entries: vec![
                InputEntry { file: a.clone(), root: dir.path().to_path_buf(), direct_file: true },
                InputEntry { file: b.clone(), root: dir.path().to_path_buf(), direct_file: true },
            ],
            supplied_count: 2,
            any_dir_supplied: false,
            error_count: 0,
            failed_files: Vec::new(),
        };
        let mut cfg = config_default();
        cfg.merge = true;
        cfg.output = Some(b.to_string_lossy().into_owned());
        assert!(resolve_invocation_output(&mut cfg, &collected_two).is_err());

        // Multi-input with unrelated existing regular-file --output rejected.
        cfg.output = Some(other.to_string_lossy().into_owned());
        assert!(resolve_invocation_output(&mut cfg, &collected_two).is_err());

        // Single explicit file: existing dir & trailing separator -> directory output; extensionless -> file.
        let collected_one = CollectedInputs {
            entries: vec![InputEntry {
                file: a.clone(),
                root: dir.path().to_path_buf(),
                direct_file: true,
            }],
            supplied_count: 1,
            any_dir_supplied: false,
            error_count: 0,
            failed_files: Vec::new(),
        };
        let mut c1 = config_default();
        c1.output = Some(existing_dir.to_string_lossy().into_owned());
        resolve_invocation_output(&mut c1, &collected_one).unwrap();
        assert!(c1.output_is_dir);

        c1.output = Some(format!("{}\\", dir.path().join("new_dir").display()));
        resolve_invocation_output(&mut c1, &collected_one).unwrap();
        assert!(c1.output_is_dir);

        c1.output = Some(dir.path().join("extless_target").to_string_lossy().into_owned());
        resolve_invocation_output(&mut c1, &collected_one).unwrap();
        assert!(!c1.output_is_dir);

        // Single explicit file targeting unrelated existing file (T07) allowed.
        c1.output = Some(other.to_string_lossy().into_owned());
        resolve_invocation_output(&mut c1, &collected_one).unwrap();
        assert!(!c1.output_is_dir);

        // Single explicit file targeting self via dotdot alias (T06) refused.
        c1.output = Some(alias_a.to_string_lossy().into_owned());
        assert!(resolve_invocation_output(&mut c1, &collected_one).is_err());

        // Single explicit file with trailing separator over existing regular file rejected.
        c1.output = Some(format!("{}\\", other.display()));
        assert!(resolve_invocation_output(&mut c1, &collected_one).is_err());

        // 1-image directory workflow -> directory output even with nonexistent extensionless --output.
        let collected_dir_one = CollectedInputs {
            entries: vec![InputEntry {
                file: a.clone(),
                root: dir.path().to_path_buf(),
                direct_file: false,
            }],
            supplied_count: 1,
            any_dir_supplied: true,
            error_count: 0,
            failed_files: Vec::new(),
        };
        let mut cd = config_default();
        cd.output = Some(dir.path().join("new_dir_single").to_string_lossy().into_owned());
        resolve_invocation_output(&mut cd, &collected_dir_one).unwrap();
        assert!(cd.output_is_dir);

        // 2 supplied inputs yielding 1 valid entry -> still directory workflow!
        let collected_two_one_valid = CollectedInputs {
            entries: vec![InputEntry {
                file: a.clone(),
                root: dir.path().to_path_buf(),
                direct_file: true,
            }],
            supplied_count: 2,
            any_dir_supplied: false,
            error_count: 1,
            failed_files: Vec::new(),
        };
        let mut c2 = config_default();
        c2.output = Some(dir.path().join("new_dir_two").to_string_lossy().into_owned());
        resolve_invocation_output(&mut c2, &collected_two_one_valid).unwrap();
        assert!(c2.output_is_dir);
        c2.output = Some(other.to_string_lossy().into_owned());
        assert!(resolve_invocation_output(&mut c2, &collected_two_one_valid).is_err());

        // Stdin destination validation.
        assert!(validate_stdin_output_target(&existing_dir.to_string_lossy()).is_err());
        assert!(validate_stdin_output_target(&format!("{}\\", dir.path().join("d").display())).is_err());
        assert!(validate_stdin_output_target(&other.to_string_lossy()).is_ok());
        assert!(validate_stdin_output_target(&dir.path().join("fresh_out").to_string_lossy()).is_ok());
    }

    #[test]
    fn f07_occupied_regular_file_root_uses_timestamped_sibling() {
        let dir = TestDir::new("f07_occupied_root");
        let occupied_file = dir.path().join("SeaMaestroResized");
        fs::write(&occupied_file, b"I_AM_A_FILE").unwrap();

        assert!(!is_directory_empty(&occupied_file));
        assert!(matches!(probe_output_dir(&occupied_file), OutputDirProbe::Occupied));
        assert!(matches!(probe_parent_dir(&occupied_file), OutputDirProbe::Occupied));
        assert!(dir_may_have_entries(&occupied_file));

        let chosen = unique_output_dir(&occupied_file).unwrap();
        assert_ne!(normalized_path_key(&chosen), normalized_path_key(&occupied_file));
        assert!(chosen.file_name().unwrap().to_string_lossy().starts_with("SeaMaestroResized_"));

        let mut used = HashSet::new();
        let chosen_res = unique_output_dir_reserved(&occupied_file, &mut used).unwrap();
        assert_ne!(normalized_path_key(&chosen_res), normalized_path_key(&occupied_file));
        let chosen_res2 = unique_output_dir_reserved(&occupied_file, &mut used).unwrap();
        assert_ne!(normalized_path_key(&chosen_res2), normalized_path_key(&chosen_res));

        // Empty readable directory is available.
        let empty_dir = dir.path().join("empty_ok");
        fs::create_dir_all(&empty_dir).unwrap();
        assert!(is_directory_empty(&empty_dir));
        assert!(matches!(probe_output_dir(&empty_dir), OutputDirProbe::Available));
        assert!(!dir_may_have_entries(&empty_dir));
        assert_eq!(unique_output_dir(&empty_dir).unwrap(), empty_dir);
    }

    #[test]
    fn f07_probe_failure_and_retry_exhaustion_return_controlled_error() {
        let base = PathBuf::from("C:\\synthetic_parent\\SeaMaestroResized");

        // 1. PermissionDenied on base fails immediately without retrying.
        let mut used = HashSet::new();
        let mut calls = 0usize;
        let err = unique_output_dir_reserved_with(&base, &mut used, |_| {
            calls += 1;
            OutputDirProbe::Unresolved(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "injected access denied",
            ))
        });
        assert!(err.is_err(), "unresolved probe must fail safely");
        assert_eq!(calls, 1, "unresolved base probe must stop without retrying");
        assert!(used.is_empty());

        // 2. Occupied base followed by PermissionDenied on timestamp candidate fails cleanly.
        let mut used2 = HashSet::new();
        let mut calls2 = 0usize;
        let err2 = unique_output_dir_reserved_with(&base, &mut used2, |_| {
            calls2 += 1;
            if calls2 == 1 {
                OutputDirProbe::Occupied
            } else {
                OutputDirProbe::Unresolved(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "injected candidate access denied",
                ))
            }
        });
        assert!(err2.is_err());
        assert_eq!(calls2, 2);
        assert!(used2.is_empty());

        // 3. Exhausting all timestamp retries returns Err instead of a colliding candidate.
        let mut used3 = HashSet::new();
        let mut calls3 = 0usize;
        let err3 = unique_output_dir_reserved_with(&base, &mut used3, |_| {
            calls3 += 1;
            OutputDirProbe::Occupied
        });
        assert!(err3.is_err(), "retry exhaustion must not return a colliding candidate");
        assert_eq!(calls3, 258, "expected 1 base probe + 257 timestamped candidate probes");
        assert!(used3.is_empty());

        // 4. Transient collisions resolve cleanly once an available candidate is found.
        let mut used4 = HashSet::new();
        let mut calls4 = 0usize;
        let chosen = unique_output_dir_reserved_with(&base, &mut used4, |_| {
            calls4 += 1;
            if calls4 <= 3 {
                OutputDirProbe::Occupied
            } else {
                OutputDirProbe::Available
            }
        })
        .unwrap();
        assert_eq!(calls4, 4);
        assert_ne!(normalized_path_key(&chosen), normalized_path_key(&base));
        assert!(used4.contains(&normalized_path_key(&chosen)));

        // 5. Unresolved parent probe in resolve_usable_parent_dir_with fails immediately.
        let mut used5 = HashSet::new();
        let mut pcalls = 0usize;
        let perr = resolve_usable_parent_dir_with(
            &base,
            &mut used5,
            |_| {
                pcalls += 1;
                OutputDirProbe::Unresolved(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "injected parent denied",
                ))
            },
            |_| OutputDirProbe::Available,
        );
        assert!(perr.is_err());
        assert_eq!(pcalls, 1);
    }

    #[test]
    fn f04_f07_obstructed_parent_fallback_preserves_child_collision_naming() {
        let dir = TestDir::new("f04_f07_parent_fallback");
        let dest = dir.path().join("dest");
        fs::create_dir_all(&dest).unwrap();
        let obstructed = dest.join("SeaMaestroResized");
        fs::write(&obstructed, b"REGULAR_FILE_OBSTRUCTION").unwrap();

        // 1. Nested single-root with obstructed dest/SeaMaestroResized regular file.
        let tree = dir.path().join("tree");
        let x = tree.join("sub").join("x.png");
        write_tiny_png(&x, [10, 20, 30]);
        let nested_entries = vec![InputEntry {
            file: x.clone(),
            root: tree.clone(),
            direct_file: false,
        }];
        let mut cfg = config_default();
        cfg.format = ImageFormat::Png;
        cfg.output = Some(dest.to_string_lossy().into_owned());
        cfg.output_is_dir = true;

        let mut used_paths = HashSet::new();
        let (nested_tasks, nested_base) = plan_pool_tasks(&nested_entries, &cfg, &mut used_paths).unwrap();
        assert_eq!(nested_tasks.len(), 1);
        let nested_out = &nested_tasks[0].1;
        assert!(
            !nested_out.starts_with(&obstructed),
            "nested output must not plan beneath regular file: {:?}",
            nested_out
        );
        let rel_nested = nested_out.strip_prefix(&dest).unwrap();
        let comps: Vec<String> = rel_nested
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        assert_eq!(comps.len(), 4, "expected SeaMaestroResized_<STAMP>/tree_Resized/sub_Resized/x.png: {:?}", comps);
        assert!(comps[0].starts_with("SeaMaestroResized_"));
        assert_eq!(comps[1], "tree_Resized");
        assert_eq!(comps[2], "sub_Resized");
        assert_eq!(comps[3], "x.png");
        assert!(nested_base.starts_with(dest.join(&comps[0])));

        // 2. Multi-root with obstructed dest/SeaMaestroResized regular file shares one timestamped parent.
        let dir_a = dir.path().join("src").join("dirA");
        let dir_b = dir.path().join("src").join("dirB");
        let fa = dir_a.join("a.png");
        let fb = dir_b.join("b.png");
        write_tiny_png(&fa, [40, 50, 60]);
        write_tiny_png(&fb, [70, 80, 90]);
        let multi_entries = vec![
            InputEntry { file: fa, root: dir_a, direct_file: false },
            InputEntry { file: fb, root: dir_b, direct_file: false },
        ];
        let mut used_paths2 = HashSet::new();
        let (multi_tasks, multi_base) = plan_pool_tasks(&multi_entries, &cfg, &mut used_paths2).unwrap();
        assert_eq!(multi_tasks.len(), 2);
        assert_ne!(normalized_path_key(&multi_base), normalized_path_key(&obstructed));
        assert!(multi_base.file_name().unwrap().to_string_lossy().starts_with("SeaMaestroResized_"));
        for (_, out) in &multi_tasks {
            assert!(out.starts_with(&multi_base), "multi-root outputs must share fallback parent: {:?}", out);
        }

        // 3. Existing usable SeaMaestroResized directory preserves child-level collision naming.
        let dest_ok = dir.path().join("dest_ok");
        let existing_parent = dest_ok.join("SeaMaestroResized");
        let existing_child = existing_parent.join("tree_Resized");
        fs::create_dir_all(&existing_child).unwrap();
        fs::write(existing_child.join("prior.txt"), b"occupied").unwrap();
        let mut cfg_ok = cfg.clone();
        cfg_ok.output = Some(dest_ok.to_string_lossy().into_owned());
        let mut used_paths3 = HashSet::new();
        let (child_tasks, _) = plan_pool_tasks(&nested_entries, &cfg_ok, &mut used_paths3).unwrap();
        let rel_child = child_tasks[0].1.strip_prefix(&dest_ok).unwrap();
        let child_comps: Vec<String> = rel_child
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        assert_eq!(child_comps[0], "SeaMaestroResized", "usable parent dir must not be timestamped");
        assert!(child_comps[1].starts_with("tree_Resized_"), "occupied child dir must get timestamp fallback: {:?}", child_comps);
        assert_eq!(child_comps[2], "sub_Resized");
        assert_eq!(child_comps[3], "x.png");
    }

    #[test]
    #[cfg(windows)]
    fn dev11_single_clip_and_photo_use_the_same_volume_rule() {
        let tmp = TestDir::new("clip_route");
        let downloads = desktop::removable_dir().unwrap();
        assert!(downloads.is_absolute() && downloads.ends_with("SeaMaestro"));
        let mut cfg = config_default();
        cfg.format = ImageFormat::WebP;
        for name in ["still.png", "movie.gif", "animated.png", "clip.webp", "screen.mp4"] {
            let source = [InputEntry {
                file: tmp.path().join(name), root: tmp.path().to_owned(), direct_file: true,
            }];
            for removable in [false, true] {
                let (jobs, base) = plan_pool_tasks_inner(
                    &source, &cfg, &mut HashSet::new(), &mut HashSet::new(),
                    |_| removable, desktop::removable_dir,
                ).unwrap();
                assert_eq!(jobs.len(), 1);
                assert_eq!(jobs[0].1.parent(), Some(base.as_path()));
                if removable {
                    assert_eq!(base.parent(), Some(downloads.as_path()));
                } else {
                    assert_eq!(base, tmp.path());
                }
            }
        }
    }

    #[test]
    fn f04_removable_drive_relocation_preserves_layout_under_output_dir() {
        let dir = TestDir::new("f04_removable_synthetic");
        let dest = dir.path().join("dest");
        fs::create_dir_all(&dest).unwrap();

        let mut cfg = config_default();
        cfg.format = ImageFormat::Png;
        cfg.output = Some(dest.to_string_lossy().into_owned());
        cfg.output_is_dir = true;

        // 1. Single removable file -> dest/SeaMaestroResized/photo.png (retains SeaMaestroResized).
        let single = vec![InputEntry {
            file: PathBuf::from(r"Z:\photo.png"),
            root: PathBuf::from(r"Z:\"),
            direct_file: true,
        }];
        let mut up1 = HashSet::new();
        let mut ud1 = HashSet::new();
        let (t1, b1) =
            plan_pool_tasks_inner(&single, &cfg, &mut up1, &mut ud1, |_| true, desktop::removable_dir).unwrap();
        assert_eq!(t1[0].1, dest.join("SeaMaestroResized").join("photo.png"));
        assert_eq!(b1, dest.join("SeaMaestroResized"));

        // 1b. Single removable file with explicit single-file target -> exact file target.
        let mut cfg_file = config_default();
        cfg_file.format = ImageFormat::Png;
        let explicit = dest.join("exact_out.png");
        cfg_file.output = Some(explicit.to_string_lossy().into_owned());
        cfg_file.output_is_dir = false;
        let mut up1b = HashSet::new();
        let mut ud1b = HashSet::new();
        let (t1b, _) =
            plan_pool_tasks_inner(&single, &cfg_file, &mut up1b, &mut ud1b, |_| true, desktop::removable_dir)
                .unwrap();
        assert_eq!(t1b[0].1, explicit);

        // 2. Flat removable folder -> dest/SeaMaestroResized/Trip_Resized/shot.png (retains suffixed folder).
        let flat_folder = vec![InputEntry {
            file: PathBuf::from(r"Z:\Trip\shot.png"),
            root: PathBuf::from(r"Z:\Trip"),
            direct_file: false,
        }];
        let mut up2 = HashSet::new();
        let mut ud2 = HashSet::new();
        let (t2, b2) =
            plan_pool_tasks_inner(&flat_folder, &cfg, &mut up2, &mut ud2, |_| true, desktop::removable_dir)
                .unwrap();
        assert_eq!(
            t2[0].1,
            dest.join("SeaMaestroResized").join("Trip_Resized").join("shot.png")
        );
        assert_eq!(b2, dest.join("SeaMaestroResized").join("Trip_Resized"));

        // 3. Loose removable files -> dest/SeaMaestroResized/{a,b}.png.
        let loose = vec![
            InputEntry {
                file: PathBuf::from(r"Z:\a.png"),
                root: PathBuf::from(r"Z:\"),
                direct_file: true,
            },
            InputEntry {
                file: PathBuf::from(r"Z:\b.png"),
                root: PathBuf::from(r"Z:\"),
                direct_file: true,
            },
        ];
        let mut up3 = HashSet::new();
        let mut ud3 = HashSet::new();
        let (t3, b3) =
            plan_pool_tasks_inner(&loose, &cfg, &mut up3, &mut ud3, |_| true, desktop::removable_dir).unwrap();
        assert_eq!(b3, dest.join("SeaMaestroResized"));
        let out3: HashSet<PathBuf> = t3.into_iter().map(|(_, p)| p).collect();
        assert!(out3.contains(&dest.join("SeaMaestroResized").join("a.png")));
        assert!(out3.contains(&dest.join("SeaMaestroResized").join("b.png")));

        // 4. Nested removable folder with obstructed dest/SeaMaestroResized regular file.
        let dest_obs = dir.path().join("dest_obs");
        fs::create_dir_all(&dest_obs).unwrap();
        let obs_file = dest_obs.join("SeaMaestroResized");
        fs::write(&obs_file, b"FILE").unwrap();
        let mut cfg_obs = cfg.clone();
        cfg_obs.output = Some(dest_obs.to_string_lossy().into_owned());
        let nested_rem = vec![InputEntry {
            file: PathBuf::from(r"Z:\Trip\Day1\shot.png"),
            root: PathBuf::from(r"Z:\Trip"),
            direct_file: false,
        }];
        let mut up4 = HashSet::new();
        let mut ud4 = HashSet::new();
        let (t4, _) =
            plan_pool_tasks_inner(&nested_rem, &cfg_obs, &mut up4, &mut ud4, |_| true, desktop::removable_dir)
                .unwrap();
        let rel4: Vec<String> = t4[0]
            .1
            .strip_prefix(&dest_obs)
            .unwrap()
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        assert_eq!(rel4.len(), 4);
        assert!(rel4[0].starts_with("SeaMaestroResized_"));
        assert_eq!(rel4[1], "Trip_Resized");
        assert_eq!(rel4[2], "Day1_Resized");
        assert_eq!(rel4[3], "shot.png");
    }

    #[test]
    fn f04_removable_distinct_loose_roots_share_destination_with_and_without_output() {
        let dir = TestDir::new("f04_removable_distinct_loose");
        let fake_exe = dir.path().join("exe_home");
        let dest_out = dir.path().join("dest_out");
        let dest_occ = dir.path().join("dest_occ");
        let dest_mix = dir.path().join("dest_mix");
        let dest_pools = dir.path().join("dest_pools");
        fs::create_dir_all(&fake_exe).unwrap();
        fs::create_dir_all(&dest_out).unwrap();
        fs::create_dir_all(dest_occ.join("SeaMaestroResized")).unwrap();
        fs::write(dest_occ.join("SeaMaestroResized").join("prior.txt"), b"busy").unwrap();
        fs::create_dir_all(&dest_mix).unwrap();
        fs::create_dir_all(&dest_pools).unwrap();

        let distinct_loose = vec![
            InputEntry {
                file: PathBuf::from(r"Z:\A\a.png"),
                root: PathBuf::from(r"Z:\A"),
                direct_file: true,
            },
            InputEntry {
                file: PathBuf::from(r"Z:\B\b.png"),
                root: PathBuf::from(r"Z:\B"),
                direct_file: true,
            },
        ];
        let colliding_loose = vec![
            InputEntry {
                file: PathBuf::from(r"Z:\A\dup.png"),
                root: PathBuf::from(r"Z:\A"),
                direct_file: true,
            },
            InputEntry {
                file: PathBuf::from(r"Z:\B\dup.png"),
                root: PathBuf::from(r"Z:\B"),
                direct_file: true,
            },
        ];

        // 1. Without --output (default removable routing under the injected anchor):
        //    distinct loose roots share one SeaMaestroResized directory and output_base.
        let mut cfg_default = config_default();
        cfg_default.format = ImageFormat::Png;
        let mut up = HashSet::new();
        let mut ud = HashSet::new();
        let (t_def, b_def) = plan_pool_tasks_inner(
            &distinct_loose,
            &cfg_default,
            &mut up,
            &mut ud,
            |_| true,
            || Ok(fake_exe.clone()),
        )
        .unwrap();
        let expected_def = fake_exe.join("SeaMaestroResized");
        assert_eq!(b_def, expected_def);
        let out_def: HashSet<PathBuf> = t_def.into_iter().map(|(_, p)| p).collect();
        assert_eq!(
            out_def,
            HashSet::from([expected_def.join("a.png"), expected_def.join("b.png")])
        );

        // 1b. Without --output, same filename from distinct loose roots resolves collision in shared dir.
        let mut up_c = HashSet::new();
        let mut ud_c = HashSet::new();
        let (t_col, b_col) = plan_pool_tasks_inner(
            &colliding_loose,
            &cfg_default,
            &mut up_c,
            &mut ud_c,
            |_| true,
            || Ok(fake_exe.clone()),
        )
        .unwrap();
        assert_eq!(b_col, expected_def);
        let out_col: HashSet<PathBuf> = t_col.into_iter().map(|(_, p)| p).collect();
        assert_eq!(
            out_col,
            HashSet::from([expected_def.join("dup.png"), expected_def.join("dup_1.png")])
        );

        // 2. With directory --output: distinct loose roots share dest_out/SeaMaestroResized
        //    and preserve filename collision handling.
        let mut cfg_out = config_default();
        cfg_out.format = ImageFormat::Png;
        cfg_out.output = Some(dest_out.to_string_lossy().into_owned());
        cfg_out.output_is_dir = true;

        let mut up2 = HashSet::new();
        let mut ud2 = HashSet::new();
        let (t_out, b_out) = plan_pool_tasks_inner(
            &distinct_loose,
            &cfg_out,
            &mut up2,
            &mut ud2,
            |_| true,
            || Ok(fake_exe.clone()),
        )
        .unwrap();
        let expected_out = dest_out.join("SeaMaestroResized");
        assert_eq!(b_out, expected_out);
        let out_rel: HashSet<PathBuf> = t_out.into_iter().map(|(_, p)| p).collect();
        assert_eq!(
            out_rel,
            HashSet::from([expected_out.join("a.png"), expected_out.join("b.png")])
        );

        let mut up2c = HashSet::new();
        let mut ud2c = HashSet::new();
        let (t_out_col, b_out_col) = plan_pool_tasks_inner(
            &colliding_loose,
            &cfg_out,
            &mut up2c,
            &mut ud2c,
            |_| true,
            || Ok(fake_exe.clone()),
        )
        .unwrap();
        assert_eq!(b_out_col, expected_out);
        let out_rel_col: HashSet<PathBuf> = t_out_col.into_iter().map(|(_, p)| p).collect();
        assert_eq!(
            out_rel_col,
            HashSet::from([expected_out.join("dup.png"), expected_out.join("dup_1.png")])
        );

        // 3. Occupied SeaMaestroResized: distinct loose roots still share ONE timestamped sibling.
        let mut cfg_occ = cfg_out.clone();
        cfg_occ.output = Some(dest_occ.to_string_lossy().into_owned());
        let mut up3 = HashSet::new();
        let mut ud3 = HashSet::new();
        let (t_occ, b_occ) = plan_pool_tasks_inner(
            &distinct_loose,
            &cfg_occ,
            &mut up3,
            &mut ud3,
            |_| true,
            || Ok(fake_exe.clone()),
        )
        .unwrap();
        assert!(b_occ
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("SeaMaestroResized_"));
        assert_eq!(b_occ.parent().unwrap(), dest_occ.as_path());
        let out_occ: HashSet<PathBuf> = t_occ.into_iter().map(|(_, p)| p).collect();
        assert_eq!(
            out_occ,
            HashSet::from([b_occ.join("a.png"), b_occ.join("b.png")])
        );

        // 4. Mixed loose + folder roots on one removable drive share one SeaMaestroResized base
        //    when clean, and preserve independent occupied-parent + child-collision behavior.
        let mixed = vec![
            InputEntry {
                file: PathBuf::from(r"Z:\A\a.png"),
                root: PathBuf::from(r"Z:\A"),
                direct_file: true,
            },
            InputEntry {
                file: PathBuf::from(r"Z:\Trip\shot.png"),
                root: PathBuf::from(r"Z:\Trip"),
                direct_file: false,
            },
        ];
        let mixed_multi_loose = vec![
            InputEntry {
                file: PathBuf::from(r"Z:\A\a.png"),
                root: PathBuf::from(r"Z:\A"),
                direct_file: true,
            },
            InputEntry {
                file: PathBuf::from(r"Z:\B\b.png"),
                root: PathBuf::from(r"Z:\B"),
                direct_file: true,
            },
            InputEntry {
                file: PathBuf::from(r"Z:\Trip\shot.png"),
                root: PathBuf::from(r"Z:\Trip"),
                direct_file: false,
            },
        ];
        let mut cfg_mix = cfg_out.clone();
        cfg_mix.output = Some(dest_mix.to_string_lossy().into_owned());
        let mut up4 = HashSet::new();
        let mut ud4 = HashSet::new();
        let (t_mix, b_mix) = plan_pool_tasks_inner(
            &mixed,
            &cfg_mix,
            &mut up4,
            &mut ud4,
            |_| true,
            || Ok(fake_exe.clone()),
        )
        .unwrap();
        let expected_mix = dest_mix.join("SeaMaestroResized");
        assert_eq!(b_mix, expected_mix);
        let out_mix: HashSet<PathBuf> = t_mix.into_iter().map(|(_, p)| p).collect();
        assert_eq!(
            out_mix,
            HashSet::from([
                expected_mix.join("a.png"),
                expected_mix.join("Trip_Resized").join("shot.png"),
            ])
        );

        // 4b. Mixed loose + folder with occupied SeaMaestroResized\prior.txt, WITHOUT --output:
        //     loose roots share one timestamped SeaMaestroResized_<STAMP>, while folder keeps
        //     SeaMaestroResized\Trip_Resized\shot.png when that child is available (and timestamps
        //     only the child if Trip_Resized itself is occupied).
        let fake_exe_occ = dir.path().join("exe_home_occ");
        fs::create_dir_all(fake_exe_occ.join("SeaMaestroResized")).unwrap();
        fs::write(fake_exe_occ.join("SeaMaestroResized").join("prior.txt"), b"busy").unwrap();
        let mut up4b = HashSet::new();
        let mut ud4b = HashSet::new();
        let (t_mix_occ_def, b_mix_occ_def) = plan_pool_tasks_inner(
            &mixed_multi_loose,
            &cfg_default,
            &mut up4b,
            &mut ud4b,
            |_| true,
            || Ok(fake_exe_occ.clone()),
        )
        .unwrap();
        let exe_occ_parent = fake_exe_occ.join("SeaMaestroResized");
        assert_eq!(b_mix_occ_def, exe_occ_parent);
        let out_map_def: HashMap<PathBuf, PathBuf> = t_mix_occ_def.into_iter().collect();
        let a_def = &out_map_def[&PathBuf::from(r"Z:\A\a.png")];
        let b_def_path = &out_map_def[&PathBuf::from(r"Z:\B\b.png")];
        let shot_def = &out_map_def[&PathBuf::from(r"Z:\Trip\shot.png")];
        let loose_dir_def = a_def.parent().unwrap();
        assert_eq!(b_def_path.parent().unwrap(), loose_dir_def);
        assert_eq!(loose_dir_def.parent().unwrap(), fake_exe_occ.as_path());
        assert!(loose_dir_def
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("SeaMaestroResized_"));
        assert_eq!(shot_def, &exe_occ_parent.join("Trip_Resized").join("shot.png"));

        // Occupied child Trip_Resized inside readable SeaMaestroResized -> child-level timestamp.
        fs::create_dir_all(exe_occ_parent.join("Trip_Resized")).unwrap();
        fs::write(exe_occ_parent.join("Trip_Resized").join("old.png"), b"old").unwrap();
        let mut up4b_c = HashSet::new();
        let mut ud4b_c = HashSet::new();
        let (t_mix_occ_def_c, _) = plan_pool_tasks_inner(
            &mixed,
            &cfg_default,
            &mut up4b_c,
            &mut ud4b_c,
            |_| true,
            || Ok(fake_exe_occ.clone()),
        )
        .unwrap();
        let out_map_def_c: HashMap<PathBuf, PathBuf> = t_mix_occ_def_c.into_iter().collect();
        let shot_def_c = &out_map_def_c[&PathBuf::from(r"Z:\Trip\shot.png")];
        assert_eq!(shot_def_c.parent().unwrap().parent().unwrap(), exe_occ_parent.as_path());
        assert!(shot_def_c
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("Trip_Resized_"));

        // 4c. Mixed loose + folder with occupied SeaMaestroResized\prior.txt, WITH directory --output:
        //     loose roots share dest_mix_occ\SeaMaestroResized_<STAMP>, while folder keeps
        //     dest_mix_occ\SeaMaestroResized\Trip_Resized\shot.png (and child-timestamps if occupied).
        let dest_mix_occ = dir.path().join("dest_mix_occ");
        fs::create_dir_all(dest_mix_occ.join("SeaMaestroResized")).unwrap();
        fs::write(dest_mix_occ.join("SeaMaestroResized").join("prior.txt"), b"busy").unwrap();
        let mut cfg_mix_occ = cfg_out.clone();
        cfg_mix_occ.output = Some(dest_mix_occ.to_string_lossy().into_owned());
        let mut up4c = HashSet::new();
        let mut ud4c = HashSet::new();
        let (t_mix_occ_out, b_mix_occ_out) = plan_pool_tasks_inner(
            &mixed_multi_loose,
            &cfg_mix_occ,
            &mut up4c,
            &mut ud4c,
            |_| true,
            || Ok(fake_exe.clone()),
        )
        .unwrap();
        let out_occ_parent = dest_mix_occ.join("SeaMaestroResized");
        assert_eq!(b_mix_occ_out, out_occ_parent);
        let out_map_out: HashMap<PathBuf, PathBuf> = t_mix_occ_out.into_iter().collect();
        let a_out = &out_map_out[&PathBuf::from(r"Z:\A\a.png")];
        let b_out_path = &out_map_out[&PathBuf::from(r"Z:\B\b.png")];
        let shot_out = &out_map_out[&PathBuf::from(r"Z:\Trip\shot.png")];
        let loose_dir_out = a_out.parent().unwrap();
        assert_eq!(b_out_path.parent().unwrap(), loose_dir_out);
        assert_eq!(loose_dir_out.parent().unwrap(), dest_mix_occ.as_path());
        assert!(loose_dir_out
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("SeaMaestroResized_"));
        assert_eq!(shot_out, &out_occ_parent.join("Trip_Resized").join("shot.png"));

        fs::create_dir_all(out_occ_parent.join("Trip_Resized")).unwrap();
        fs::write(out_occ_parent.join("Trip_Resized").join("old.png"), b"old").unwrap();
        let mut up4c_c = HashSet::new();
        let mut ud4c_c = HashSet::new();
        let (t_mix_occ_out_c, _) = plan_pool_tasks_inner(
            &mixed,
            &cfg_mix_occ,
            &mut up4c_c,
            &mut ud4c_c,
            |_| true,
            || Ok(fake_exe.clone()),
        )
        .unwrap();
        let out_map_out_c: HashMap<PathBuf, PathBuf> = t_mix_occ_out_c.into_iter().collect();
        let shot_out_c = &out_map_out_c[&PathBuf::from(r"Z:\Trip\shot.png")];
        assert_eq!(shot_out_c.parent().unwrap().parent().unwrap(), out_occ_parent.as_path());
        assert!(shot_out_c
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("Trip_Resized_"));

        // 4d. Mixed loose + folder when SeaMaestroResized itself is an obstructed regular file:
        //     both loose and folder fall back cleanly to the same timestamped directory.
        let dest_mix_file = dir.path().join("dest_mix_file");
        fs::create_dir_all(&dest_mix_file).unwrap();
        fs::write(dest_mix_file.join("SeaMaestroResized"), b"blocker-file").unwrap();
        let mut cfg_mix_file = cfg_out.clone();
        cfg_mix_file.output = Some(dest_mix_file.to_string_lossy().into_owned());
        let mut up4d = HashSet::new();
        let mut ud4d = HashSet::new();
        let (t_mix_file, b_mix_file) = plan_pool_tasks_inner(
            &mixed,
            &cfg_mix_file,
            &mut up4d,
            &mut ud4d,
            |_| true,
            || Ok(fake_exe.clone()),
        )
        .unwrap();
        assert!(b_mix_file
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("SeaMaestroResized_"));
        let out_mix_file: HashSet<PathBuf> = t_mix_file.into_iter().map(|(_, p)| p).collect();
        assert_eq!(
            out_mix_file,
            HashSet::from([
                b_mix_file.join("a.png"),
                b_mix_file.join("Trip_Resized").join("shot.png"),
            ])
        );

        // 5. Two separate removable-drive pools sharing used_out_dirs stay separated per pool,
        //    while each pool keeps its own distinct loose roots grouped together.
        let pool_y = vec![
            InputEntry {
                file: PathBuf::from(r"Y:\C\c.png"),
                root: PathBuf::from(r"Y:\C"),
                direct_file: true,
            },
            InputEntry {
                file: PathBuf::from(r"Y:\D\d.png"),
                root: PathBuf::from(r"Y:\D"),
                direct_file: true,
            },
        ];
        let mut cfg_pools = cfg_out.clone();
        cfg_pools.output = Some(dest_pools.to_string_lossy().into_owned());
        let mut up_p = HashSet::new();
        let mut ud_p = HashSet::new();
        let (tp1, bp1) = plan_pool_tasks_inner(
            &distinct_loose,
            &cfg_pools,
            &mut up_p,
            &mut ud_p,
            |_| true,
            || Ok(fake_exe.clone()),
        )
        .unwrap();
        let (tp2, bp2) = plan_pool_tasks_inner(
            &pool_y,
            &cfg_pools,
            &mut up_p,
            &mut ud_p,
            |_| true,
            || Ok(fake_exe.clone()),
        )
        .unwrap();
        assert_eq!(bp1, dest_pools.join("SeaMaestroResized"));
        assert_ne!(bp1, bp2);
        assert!(bp2
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("SeaMaestroResized_"));
        let out_p1: HashSet<PathBuf> = tp1.into_iter().map(|(_, p)| p).collect();
        let out_p2: HashSet<PathBuf> = tp2.into_iter().map(|(_, p)| p).collect();
        assert_eq!(out_p1, HashSet::from([bp1.join("a.png"), bp1.join("b.png")]));
        assert_eq!(out_p2, HashSet::from([bp2.join("c.png"), bp2.join("d.png")]));
    }

    #[test]
    fn dev14_short_probe_preserves_small_non_animation_formats() {
        let dir = TestDir::new("short_probe");
        for (name, bytes, rejected) in [
            ("header.gif", &b"GIF87a"[..], true),
            ("header.png", b"\x89PNG\r\n\x1a\n", true),
            ("header.webp", b"RIFF\x08\0\0\0", true),
            ("empty.jpg", b"", true),
            ("small.pbm", b"P1\n1 1\n0\n", false),
            ("small.svg", b"<svg/>", false),
        ] {
            let file = dir.path().join(name);
            fs::write(&file, bytes).unwrap();
            let result = animation::clip_summary(&file);
            assert_eq!(result.is_err(), rejected, "{name}");
            if !rejected {
                assert!(result.unwrap().is_none());
            }
        }
    }

    #[test]
    fn f06_collect_input_files_flags_missing_and_ignores_unsupported_in_dir() {
        let dir = TestDir::new("f06_collect");
        let sub = dir.path().join("folder");
        write_tiny_png(&sub.join("good.png"), [10, 20, 30]);
        fs::write(sub.join("notes.txt"), b"ignore me").unwrap();

        let ok = collect_input_files(&[sub.to_string_lossy().into_owned()], &mut config_default()).unwrap();
        assert!(ok.error_count == 0, "unsupported files inside dir must not flag errors");
        assert!(ok.any_dir_supplied);
        assert_eq!(ok.entries.len(), 1);

        let mixed = collect_input_files(&[
            sub.join("good.png").to_string_lossy().into_owned(),
            dir.path().join("does_not_exist.jpg").to_string_lossy().into_owned(),
        ], &mut config_default()).unwrap();
        assert!(mixed.error_count == 1, "missing explicit path must set had_errors");
        assert_eq!(mixed.supplied_count, 2);
        assert_eq!(mixed.entries.len(), 1);
    }

    #[test]
    fn f06_jwalk_read_children_error_and_err_channel_report_and_continue() {
        let dir = TestDir::new("f06_jwalk_err");
        let root = dir.path().join("tree");
        let good_dir = root.join("good");
        let bad_dir = root.join("unreadable_sub");
        write_tiny_png(&good_dir.join("ok.png"), [12, 34, 56]);
        fs::create_dir_all(&bad_dir).unwrap();

        // 1. Trigger jwalk 0.8.1's Ok(entry) + read_children_error channel deterministically
        //    by pointing bad_dir's read_children_path to an unenumerable missing path.
        let missing_target: Arc<Path> = Arc::from(dir.path().join("definitely_missing_subtree"));
        let walk = jwalk::WalkDir::new(&root)
            .skip_hidden(false)
            .process_read_dir(move |_depth, _path, _state, children| {
                for entry in children.iter_mut().flatten() {
                    if entry.file_name == std::ffi::OsStr::new("unreadable_sub") {
                        entry.read_children_path = Some(missing_target.clone());
                    }
                }
            });
        let mut entries = Vec::new();
        let mut errors = 0;
        let root_error = collect_jwalk_entries(
            &root,
            &root,
            &root.to_string_lossy(),
            walk,
            SUPPORTED_INPUT_EXTS,
            &mut entries,
            &mut errors,
        );
        assert!(root_error.is_none());
        assert!(
            errors == 1,
            "jwalk Ok(entry) with read_children_error must set had_errors"
        );
        assert_eq!(entries.len(), 1, "valid sibling image must still be collected");
        assert!(same_path(&entries[0].file, &good_dir.join("ok.png")));

        // 2. Trigger jwalk's Err(err) channel deterministically.
        let missing_root = dir.path().join("missing_walk_root");
        let mut err_entries = Vec::new();
        let mut had_walk_err = 0;
        let root_error = collect_jwalk_entries(
            &missing_root,
            &missing_root,
            &missing_root.to_string_lossy(),
            jwalk::WalkDir::new(&missing_root).skip_hidden(false),
            SUPPORTED_INPUT_EXTS,
            &mut err_entries,
            &mut had_walk_err,
        );
        assert!(root_error.is_some());
        assert!(had_walk_err == 1, "jwalk Err item must set had_errors");
        assert!(err_entries.is_empty());
    }

    #[test]
    fn f05_f11_cli_dispatch_and_lang_separator_precedence() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();

        assert!(!should_use_cli(&s(&["SeaMaestro.exe"])));
        assert!(!should_use_cli(&s(&["SeaMaestro_w800_webp.exe", "photo.jpg"])));
        assert!(!should_use_cli(&s(&["C:\\--dir\\SeaMaestro.exe", "photo.jpg"])));
        assert!(should_use_cli(&s(&["SeaMaestro.exe", "-h"])));
        assert!(should_use_cli(&s(&["SeaMaestro.exe", "-V"])));
        assert!(should_use_cli(&s(&["SeaMaestro.exe", "--help"])));
        assert!(should_use_cli(&s(&["SeaMaestro.exe", "--version"])));
        assert!(should_use_cli(&s(&["SeaMaestro.exe", "--", "--weird.png"])));
        assert!(should_use_cli(&s(&["SeaMaestro.exe", "--", "-h"])));

        assert_eq!(detect_cli_lang(&s(&["SeaMaestro.exe", "--lang", "ru", "a.png"])), Some(lang::Lang::Ru));
        assert_eq!(detect_cli_lang(&s(&["SeaMaestro.exe", "--lang=de", "a.png"])), Some(lang::Lang::De));
        assert_eq!(detect_cli_lang(&s(&["SeaMaestro.exe", "--lang", "xx", "a.png"])), None);
        assert_eq!(
            detect_cli_lang(&s(&["SeaMaestro.exe", "--", "--lang", "ru"])),
            None,
            "detect_cli_lang must stop at -- separator"
        );
        assert_eq!(
            detect_cli_lang(&s(&["SeaMaestro.exe", "--", "--lang=fr"])),
            None,
            "detect_cli_lang must ignore --lang= after -- separator"
        );
        assert_eq!(
            detect_cli_lang(&s(&["SeaMaestro.exe", "--lang", "uk", "--", "--lang", "de"])),
            Some(lang::Lang::Uk)
        );
    }

    #[test]
    fn i18n_new_output_and_input_messages_keep_placeholder_parity() {
        let en = lang::messages(lang::Lang::En);
        let all = [
            lang::Lang::En,
            lang::Lang::Ru,
            lang::Lang::Uk,
            lang::Lang::De,
            lang::Lang::Es,
            lang::Lang::Fr,
            lang::Lang::El,
            lang::Lang::Fil,
        ];
        for l in all {
            let m = lang::messages(l);
            assert!(!m.output_help.is_empty());
            assert_eq!(m.err_output_not_dir.matches("{}").count(), en.err_output_not_dir.matches("{}").count());
            assert_eq!(m.err_output_unresolved.matches("{}").count(), en.err_output_unresolved.matches("{}").count());
            assert_eq!(m.err_input_access.matches("{}").count(), en.err_input_access.matches("{}").count());
            assert_eq!(m.err_output_not_dir.matches("{}").count(), 1);
            assert_eq!(m.err_output_unresolved.matches("{}").count(), 1);
            assert_eq!(m.err_input_access.matches("{}").count(), 1);
        }
    }
}

#[cfg(test)]
mod audit2_regressions {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sm_audit2_{}_{}_{}",
            tag,
            std::process::id(),
            fastrand::u32(..)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn base64_encode(bytes: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for c in bytes.chunks(3) {
            let b0 = c[0] as u32;
            let b1 = if c.len() > 1 { c[1] as u32 } else { 0 };
            let b2 = if c.len() > 2 { c[2] as u32 } else { 0 };
            let n = (b0 << 16) | (b1 << 8) | b2;
            s.push(T[((n >> 18) & 63) as usize] as char);
            s.push(T[((n >> 12) & 63) as usize] as char);
            s.push(if c.len() > 1 { T[((n >> 6) & 63) as usize] as char } else { '=' });
            s.push(if c.len() > 2 { T[(n & 63) as usize] as char } else { '=' });
        }
        s
    }

    fn make_exif_with_make_and_orient(make: &[u8], orient: u16) -> Vec<u8> {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II\x2a\x00");
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        // Make (0x010F) at offset 38
        tiff.extend_from_slice(&0x010Fu16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&(make.len() as u32).to_le_bytes());
        tiff.extend_from_slice(&38u32.to_le_bytes());
        // Orientation (0x0112)
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&orient.to_le_bytes());
        tiff.extend_from_slice(&0u16.to_le_bytes());
        // Next IFD
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(make);
        tiff
    }

    #[test]
    fn passthrough_jpeg_pdf_rejects_truncated_stream_with_keep_exif_and_in_merge() {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(24, 16, |x, y| {
            image::Rgb([(x * 9) as u8, (y * 11) as u8, 70])
        }));
        let mut base = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut base), image::ImageFormat::Jpeg)
            .unwrap();
        assert_eq!(jpeg_sof_info(&base), Some((24, 16, false)));

        // Inject valid EXIF (Orientation=1) so keep_exif path is genuinely exercised.
        let exif = make_exif_with_make_and_orient(b"KEEPME\0", 1);
        let mut complete = Vec::with_capacity(base.len() + 10 + exif.len());
        complete.extend_from_slice(&base[..2]);
        let app1_len = (2 + 6 + exif.len()) as u16;
        complete.extend_from_slice(&[0xFF, 0xE1]);
        complete.extend_from_slice(&app1_len.to_be_bytes());
        complete.extend_from_slice(b"Exif\0\0");
        complete.extend_from_slice(&exif);
        complete.extend_from_slice(&base[2..]);

        // Truncate right after SOF0 (readable baseline header, missing SOS/EOI) and mid-scan (missing EOI).
        let sos_pos = complete
            .windows(2)
            .position(|w| w == [0xFF, 0xDA])
            .expect("SOS marker");
        let trunc_before_sos = &complete[..sos_pos];
        let trunc_mid_scan = &complete[..complete.len() - 6];
        assert!(jpeg_sof_info(trunc_before_sos).is_some());
        assert!(jpeg_sof_info(trunc_mid_scan).is_some());

        // Malformed synthetic JPEG: fill byte before SOF0 + bogus SOS length 00 02 + empty scan.
        let bad_sos_stream: &[u8] = &[
            0xFF, 0xD8, 0xFF, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x01, 0x00, 0x01, 0x01, 0x01,
            0x11, 0x00, 0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xD9,
        ];
        // Valid DQT + valid SOF0 + valid SOS header, but zero entropy-coded scan bytes before EOI.
        let mut empty_scan_stream = vec![0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x43, 0x00];
        empty_scan_stream.extend_from_slice(&[16u8; 64]);
        empty_scan_stream.extend_from_slice(&[
            0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x01, 0x00, 0x01, 0x01, 0x01, 0x11, 0x00, 0xFF,
            0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0xFF, 0xD9,
        ]);

        // Valid baseline JPEG with a legal 0xFF fill byte before SOF0 must still pass through.
        let sof_pos = complete.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        let mut complete_with_fill = Vec::with_capacity(complete.len() + 1);
        complete_with_fill.extend_from_slice(&complete[..sof_pos]);
        complete_with_fill.push(0xFF);
        complete_with_fill.extend_from_slice(&complete[sof_pos..]);

        for (lossless, quality) in [(true, 85), (false, 100)] {
            for keep_exif in [false, true] {
                let mut cfg = config_default();
                cfg.merge = true;
                cfg.format = ImageFormat::Pdf;
                cfg.lossless = lossless;
                cfg.quality = quality;
                cfg.keep_exif = keep_exif;

                assert!(
                    passthrough_jpeg_pdf(&complete, &cfg).is_some(),
                    "complete upright baseline JPEG must pass through (lossless={lossless} keep_exif={keep_exif})"
                );
                assert!(
                    passthrough_jpeg_pdf(&complete_with_fill, &cfg).is_some(),
                    "valid JPEG with 0xFF fill byte before SOF0 must pass through (lossless={lossless} keep_exif={keep_exif})"
                );
                assert!(
                    passthrough_jpeg_pdf(trunc_before_sos, &cfg).is_none(),
                    "JPEG truncated before SOS must not pass through (lossless={lossless} keep_exif={keep_exif})"
                );
                assert!(
                    passthrough_jpeg_pdf(trunc_mid_scan, &cfg).is_none(),
                    "JPEG truncated mid-scan must not pass through (lossless={lossless} keep_exif={keep_exif})"
                );
                assert!(
                    passthrough_jpeg_pdf(bad_sos_stream, &cfg).is_none(),
                    "malformed SOS length 00 02 must not pass through (lossless={lossless} keep_exif={keep_exif})"
                );
                assert!(
                    passthrough_jpeg_pdf(&empty_scan_stream, &cfg).is_none(),
                    "empty entropy scan must not pass through (lossless={lossless} keep_exif={keep_exif})"
                );
            }
        }

        // Genuine multi-input merge path (`merge_groups_to_pdfs`) with valid + truncated + malformed
        // JPEGs under `--merge --lossless --exif` and `--merge --quality 100 --exif`:
        // valid pages merge via DCT passthrough while invalid inputs fail cleanly instead of
        // embedding corrupt DCT streams into the PDF.
        let dir = temp_dir("trunc_merge");
        let in_dir = dir.join("album");
        let out_dir = dir.join("out");
        fs::create_dir_all(&in_dir).unwrap();
        fs::create_dir_all(&out_dir).unwrap();
        let p_ok1 = in_dir.join("01_ok.jpg");
        let p_trunc = in_dir.join("02_trunc.jpg");
        let p_bad_sos = in_dir.join("03_bad_sos.jpg");
        let p_empty_scan = in_dir.join("04_empty_scan.jpg");
        let p_ok2 = in_dir.join("05_ok2.jpg");
        fs::write(&p_ok1, &complete).unwrap();
        fs::write(&p_trunc, trunc_before_sos).unwrap();
        fs::write(&p_bad_sos, bad_sos_stream).unwrap();
        fs::write(&p_empty_scan, &empty_scan_stream).unwrap();
        fs::write(&p_ok2, &complete_with_fill).unwrap();

        let entries: Vec<InputEntry> = [p_ok1, p_trunc, p_bad_sos, p_empty_scan, p_ok2]
            .into_iter()
            .map(|file| InputEntry {
                file,
                root: in_dir.clone(),
                direct_file: false,
            })
            .collect();

        for (tag, lossless, quality) in [("lossless", true, 85), ("q100", false, 100)] {
            let mut cfg = config_default();
            cfg.merge = true;
            cfg.format = ImageFormat::Pdf;
            cfg.lossless = lossless;
            cfg.quality = quality;
            cfg.keep_exif = true;

            let out_file = out_dir.join(format!("merged_{tag}.pdf"));
            let planned = vec![PlannedMergeGroup {
                out_file: out_file.clone(),
                out_name: format!("merged_{tag}.pdf"),
                ordered: entries.iter().collect(),
            }];
            let progress = AtomicUsize::new(0);
            let stat_in = AtomicU64::new(0);
            let stat_out = AtomicU64::new(0);
            let mut error_list = Vec::new();

            let saved = merge_groups_to_pdfs(
                &planned,
                &cfg,
                &None,
                &progress,
                &stat_in,
                &stat_out,
                entries.len(),
                &mut error_list,
            );
            assert_eq!((saved.documents, saved.pages), (1, 2));
            assert!(saved.failed, "malformed inputs in merge ({tag}) must report errors");
            assert_eq!(progress.load(Ordering::Relaxed), 5);
            assert_eq!(
                error_list.len(),
                3,
                "expected exactly 3 invalid JPEG errors in merge ({tag}), got {error_list:?}"
            );
            assert!(!out_file.exists());
            let partial = out_dir.join(format!("merged_{tag}_INCOMPLETE_2-of-5.pdf"));
            let pdf_bytes = fs::read(partial).expect("merged PDF must exist for valid pages");
            assert!(pdf_bytes.starts_with(b"%PDF-"));
            assert!(pdf_bytes.ends_with(b"%%EOF\n"));
            let pdf_text = String::from_utf8_lossy(&pdf_bytes);
            assert!(
                pdf_text.contains("/Count 2"),
                "merged PDF ({tag}) must contain only the 2 valid pages"
            );
            assert!(
                pdf_text.contains("/DCTDecode"),
                "valid upright JPEGs in merge ({tag}) must retain fast /DCTDecode passthrough"
            );
            assert!(
                pdf_bytes.windows(b"KEEPME\0".len()).any(|w| w == b"KEEPME\0"),
                "valid passed-through pages with --exif ({tag}) must retain EXIF"
            );
            assert!(
                !pdf_bytes.windows(bad_sos_stream.len()).any(|w| w == bad_sos_stream),
                "malformed SOS stream must never be embedded in merged PDF ({tag})"
            );
        }

        // Zero-height SOF0 and wrong SOF0 component-dependent length must be rejected by jpeg_sof_info.
        let mut zero_h = base.clone();
        let sof0 = zero_h.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        zero_h[sof0 + 5] = 0;
        zero_h[sof0 + 6] = 0;
        assert!(jpeg_sof_info(&zero_h).is_none());

        let mut bad_sof_len = base.clone();
        bad_sof_len[sof0 + 3] = 16; // Nf=3 requires 17, not 16
        assert!(jpeg_sof_info(&bad_sof_len).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn passthrough_jpeg_pdf_and_merge_reject_invalid_sampling_factors_and_oversized_mcu() {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(16, 16, |x, y| {
            image::Rgb([(x * 15) as u8, (y * 15) as u8, 90])
        }));
        let mut raw_base = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut raw_base), image::ImageFormat::Jpeg)
            .unwrap();
        let exif = make_exif_with_make_and_orient(b"SAMP_OK\0", 1);
        let mut valid_base = Vec::with_capacity(raw_base.len() + 10 + exif.len());
        valid_base.extend_from_slice(&raw_base[..2]);
        let app1_len = (2 + 6 + exif.len()) as u16;
        valid_base.extend_from_slice(&[0xFF, 0xE1]);
        valid_base.extend_from_slice(&app1_len.to_be_bytes());
        valid_base.extend_from_slice(b"Exif\0\0");
        valid_base.extend_from_slice(&exif);
        valid_base.extend_from_slice(&raw_base[2..]);
        let sof0 = valid_base
            .windows(2)
            .position(|w| w == [0xFF, 0xC0])
            .expect("baseline SOF0");
        // Insert 0xFF fill byte immediately before SOF0 (mirrors the Reviewer reproduction).
        let mut valid_with_fill = Vec::with_capacity(valid_base.len() + 1);
        valid_with_fill.extend_from_slice(&valid_base[..sof0]);
        valid_with_fill.push(0xFF);
        valid_with_fill.extend_from_slice(&valid_base[sof0..]);
        let samp_idx = sof0 + 2 + 10;
        assert_eq!(valid_with_fill[samp_idx], 0x11, "expected baseline first component sampling byte 0x11");

        let mut bad_51 = valid_with_fill.clone();
        bad_51[samp_idx] = 0x51; // H=5 > 4
        let mut bad_15 = valid_with_fill.clone();
        bad_15[samp_idx] = 0x15; // V=5 > 4
        let mut bad_33 = valid_with_fill.clone();
        bad_33[samp_idx] = 0x33; // 3*3 + 1*1 + 1*1 = 11 blocks in interleaved scan (> 10)

        assert!(jpeg_sof_info(&valid_with_fill).is_some());
        assert!(jpeg_sof_info(&bad_51).is_none());
        assert!(jpeg_sof_info(&bad_15).is_none());
        // 0x33 is legal in SOF0 for noninterleaved scans, so rejection happens at interleaved SOS.
        assert!(jpeg_sof_info(&bad_33).is_some());

        // Valid noninterleaved 3-scan baseline stream with 0x33/0x11/0x11 must remain accepted.
        let mut dqt = vec![0xFF, 0xDB, 0x00, 0x43, 0x00];
        dqt.extend_from_slice(&[16u8; 64]);
        let mut valid_noninterleaved = vec![0xFF, 0xD8];
        valid_noninterleaved.extend_from_slice(&dqt);
        valid_noninterleaved.extend_from_slice(&[
            0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x10, 0x00, 0x10, 0x03,
            0x01, 0x33, 0x00,
            0x02, 0x11, 0x00,
            0x03, 0x11, 0x00,
        ]);
        for cid in [1u8, 2, 3] {
            valid_noninterleaved.extend_from_slice(&[
                0xFF, 0xDA, 0x00, 0x08, 0x01, cid, 0x00, 0x00, 0x3F, 0x00, 0x7F,
            ]);
        }
        valid_noninterleaved.extend_from_slice(&[0xFF, 0xD9]);

        for (lossless, quality) in [(true, 85), (false, 100)] {
            for keep_exif in [false, true] {
                let mut cfg = config_default();
                cfg.merge = true;
                cfg.format = ImageFormat::Pdf;
                cfg.lossless = lossless;
                cfg.quality = quality;
                cfg.keep_exif = keep_exif;

                assert!(passthrough_jpeg_pdf(&valid_with_fill, &cfg).is_some());
                assert!(passthrough_jpeg_pdf(&valid_noninterleaved, &cfg).is_some());
                assert!(
                    passthrough_jpeg_pdf(&bad_51, &cfg).is_none(),
                    "0x51 sampling factor must not pass through (lossless={lossless} keep_exif={keep_exif})"
                );
                assert!(
                    passthrough_jpeg_pdf(&bad_15, &cfg).is_none(),
                    "0x15 sampling factor must not pass through (lossless={lossless} keep_exif={keep_exif})"
                );
                assert!(
                    passthrough_jpeg_pdf(&bad_33, &cfg).is_none(),
                    "0x33 interleaved 11-block MCU must not pass through (lossless={lossless} keep_exif={keep_exif})"
                );
            }
        }

        // Genuine multi-input merge with 2 valid + 3 invalid sampling/MCU JPEGs under
        // --merge --lossless --exif and --merge --quality 100 --exif.
        let dir = temp_dir("sampling_merge");
        let in_dir = dir.join("album");
        let out_dir = dir.join("out");
        fs::create_dir_all(&in_dir).unwrap();
        fs::create_dir_all(&out_dir).unwrap();
        let p_ok1 = in_dir.join("01_ok.jpg");
        let p_51 = in_dir.join("02_bad_51.jpg");
        let p_15 = in_dir.join("03_bad_15.jpg");
        let p_33 = in_dir.join("04_bad_33.jpg");
        let p_ok2 = in_dir.join("05_ok_fill.jpg");
        fs::write(&p_ok1, &valid_base).unwrap();
        fs::write(&p_51, &bad_51).unwrap();
        fs::write(&p_15, &bad_15).unwrap();
        fs::write(&p_33, &bad_33).unwrap();
        fs::write(&p_ok2, &valid_with_fill).unwrap();

        let entries: Vec<InputEntry> = [p_ok1, p_51, p_15, p_33, p_ok2]
            .into_iter()
            .map(|file| InputEntry {
                file,
                root: in_dir.clone(),
                direct_file: false,
            })
            .collect();

        for (tag, lossless, quality) in [("lossless", true, 85), ("q100", false, 100)] {
            let mut cfg = config_default();
            cfg.merge = true;
            cfg.format = ImageFormat::Pdf;
            cfg.lossless = lossless;
            cfg.quality = quality;
            cfg.keep_exif = true;

            let out_file = out_dir.join(format!("merged_{tag}.pdf"));
            let planned = vec![PlannedMergeGroup {
                out_file: out_file.clone(),
                out_name: format!("merged_{tag}.pdf"),
                ordered: entries.iter().collect(),
            }];
            let progress = AtomicUsize::new(0);
            let stat_in = AtomicU64::new(0);
            let stat_out = AtomicU64::new(0);
            let mut error_list = Vec::new();

            let saved = merge_groups_to_pdfs(
                &planned,
                &cfg,
                &None,
                &progress,
                &stat_in,
                &stat_out,
                entries.len(),
                &mut error_list,
            );
            assert_eq!((saved.documents, saved.pages), (1, 2));
            assert!(saved.failed, "invalid sampling/MCU inputs ({tag}) must report errors");
            assert_eq!(progress.load(Ordering::Relaxed), 5);
            assert_eq!(
                error_list.len(),
                3,
                "expected exactly 3 invalid sampling/MCU errors ({tag}), got {error_list:?}"
            );
            assert!(!out_file.exists());
            let partial = out_dir.join(format!("merged_{tag}_INCOMPLETE_2-of-5.pdf"));
            let pdf_bytes = fs::read(partial).expect("merged PDF must exist for valid pages");
            assert!(pdf_bytes.starts_with(b"%PDF-"));
            assert!(pdf_bytes.ends_with(b"%%EOF\n"));
            let pdf_text = String::from_utf8_lossy(&pdf_bytes);
            assert!(pdf_text.contains("/Count 2"));
            assert!(pdf_text.contains("/DCTDecode"));
            assert!(pdf_bytes.windows(b"SAMP_OK\0".len()).any(|w| w == b"SAMP_OK\0"));
            assert!(!pdf_bytes.windows(bad_51.len()).any(|w| w == bad_51.as_slice()));
            assert!(!pdf_bytes.windows(bad_15.len()).any(|w| w == bad_15.as_slice()));
            assert!(!pdf_bytes.windows(bad_33.len()).any(|w| w == bad_33.as_slice()));
        }

        // SVG embedded JPEG with invalid sampling factors / oversized interleaved MCU must not
        // pass through as /DCTDecode in vector PDF (falls back to raster / returns None).
        // Use valid_base (no extra fill byte) so usvg retains the ImageKind::JPEG node and
        // hands it to svg_pdf::emit_image -> metadata::strip_jpeg_metadata(..., false).
        let svg_ok = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><image width="16" height="16" href="data:image/jpeg;base64,{}"/></svg>"#,
            base64_encode(&valid_base)
        );
        let parsed_ok = crate::decode::parse_svg(svg_ok.as_bytes(), None).expect("valid SVG parses");
        let vpage_ok = crate::svg_pdf::build_vector_page(&parsed_ok.tree, 16, 16, false)
            .expect("valid embedded JPEG must emit vector page");
        assert_eq!(vpage_ok.images.len(), 1);
        assert!(vpage_ok.images[0].dct);

        let base_samp_idx = sof0 + 1 + 10;
        assert_eq!(valid_base[base_samp_idx], 0x11);
        for bad_hv in [0x51u8, 0x15, 0x33] {
            let mut bad_svg_jpg = valid_base.clone();
            bad_svg_jpg[base_samp_idx] = bad_hv;
            let b64 = base64_encode(&bad_svg_jpg);
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><image width="16" height="16" href="data:image/jpeg;base64,{b64}"/></svg>"#
            );
            let parsed = crate::decode::parse_svg(svg.as_bytes(), None).expect("SVG parses");
            assert!(
                parsed.tree.root().has_children(),
                "usvg must retain the embedded JPEG node so svg_pdf::emit_image is exercised (0x{bad_hv:02X})"
            );
            assert!(
                crate::svg_pdf::build_vector_page(&parsed.tree, 16, 16, false).is_none(),
                "SVG with invalid embedded JPEG sampling/MCU 0x{bad_hv:02X} must reject vector DCT passthrough"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn svg_embedded_jpeg_exif_is_stripped_across_single_staged_and_merge_paths() {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            16,
            12,
            image::Rgb([40, 120, 200]),
        ));
        let sentinel = b"SECRET_SVG_EXIF_SENTINEL\0";
        let tiff = make_exif_with_make_and_orient(sentinel, 1);
        let mut jcfg = config_default();
        jcfg.format = ImageFormat::Jpeg;
        jcfg.keep_exif = true;
        let emb_jpg = encode_to_vec(&img, &jcfg, None, Some(&tiff)).unwrap();
        assert!(emb_jpg.windows(sentinel.len()).any(|w| w == sentinel));

        let b64 = base64_encode(&emb_jpg);
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="12"><image width="16" height="12" href="data:image/jpeg;base64,{b64}"/></svg>"#
        );

        let dir = temp_dir("svg_exif_strip");
        let svg_path = dir.join("embedded.svg");
        fs::write(&svg_path, svg.as_bytes()).unwrap();

        // 1. Single-file process_image (both default and --exif)
        for keep_exif in [false, true] {
            let mut cfg = config_default();
            cfg.format = ImageFormat::Pdf;
            cfg.keep_exif = keep_exif;
            let out_pdf = dir.join(format!("single_{keep_exif}.pdf"));
            let (published, _) = process_image(&svg_path, &cfg, &out_pdf, None).unwrap();
            let pdf_bytes = fs::read(&published).unwrap();
            assert!(
                String::from_utf8_lossy(&pdf_bytes).contains("/DCTDecode"),
                "vector SVG with embedded JPEG must keep /DCTDecode"
            );
            assert!(
                !pdf_bytes.windows(sentinel.len()).any(|w| w == sentinel),
                "single vector PDF must strip embedded JPEG EXIF (keep_exif={keep_exif})"
            );
        }

        // 2. Staged (--max) process_image_staged
        let mut staged_cfg = config_default();
        staged_cfg.format = ImageFormat::Pdf;
        staged_cfg.max_bytes = Some(1_000_000);
        let staged_out = dir.join("staged.pdf");
        let staged_final = dir.join("staged_final.pdf");
        let entry =
            process_image_staged(&svg_path, &staged_final, &staged_out, &staged_cfg, None).unwrap();
        assert!(entry.is_vector_pdf);
        let staged_bytes = fs::read(&entry.staged_path).unwrap();
        assert!(!staged_bytes.windows(sentinel.len()).any(|w| w == sentinel));

        // 3. Merge process_one_to_pdf_path
        let mut merge_cfg = config_default();
        merge_cfg.merge = true;
        merge_cfg.format = ImageFormat::Pdf;
        let (page, _) = process_one_to_pdf_path(&svg_path, &merge_cfg).unwrap();
        let merge_pdf = crate::pdf::page_pdf(page).unwrap();
        assert!(String::from_utf8_lossy(&merge_pdf).contains("/DCTDecode"));
        assert!(!merge_pdf.windows(sentinel.len()).any(|w| w == sentinel));

        // 4. Grayscale (--bw) SVG stays vector and strips EXIF
        let mut bw_cfg = config_default();
        bw_cfg.format = ImageFormat::Pdf;
        bw_cfg.grayscale = true;
        let (bw_page, _) = process_one_to_pdf_path(&svg_path, &bw_cfg).unwrap();
        let bw_pdf = crate::pdf::page_pdf(bw_page).unwrap();
        assert!(!bw_pdf.windows(sentinel.len()).any(|w| w == sentinel));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn avif_with_mif1_brand_orients_once_through_full_pipeline_and_normalizes_exif() {
        if !crate::encode::avx2_available() {
            return;
        }
        let orient6_exif = make_exif_with_make_and_orient(b"AvifCam\0", 6);
        let mut raw_rgb = image::RgbImage::from_pixel(32, 16, image::Rgb([15, 25, 220]));
        for y in 0..8 {
            for x in 0..8 {
                raw_rgb.put_pixel(x, y, image::Rgb([230, 20, 20]));
            }
        }
        let avif_bytes = unsafe {
            use libavif_sys::*;
            let enc = avifEncoderCreate();
            (*enc).codecChoice = avifCodecChoice_AVIF_CODEC_CHOICE_SVT;
            (*enc).speed = 8;
            (*enc).quality = 90;
            let aimg = avifImageCreate(32, 16, 8, avifPixelFormat_AVIF_PIXEL_FORMAT_YUV420);
            (*aimg).yuvRange = avifRange_AVIF_RANGE_FULL;
            assert_eq!(
                avifImageSetMetadataExif(aimg, orient6_exif.as_ptr(), orient6_exif.len()),
                avifResult_AVIF_RESULT_OK
            );
            let mut rgb = std::mem::zeroed::<avifRGBImage>();
            avifRGBImageSetDefaults(&mut rgb, aimg);
            rgb.format = avifRGBFormat_AVIF_RGB_FORMAT_RGB;
            rgb.depth = 8;
            rgb.pixels = raw_rgb.as_raw().as_ptr().cast_mut();
            rgb.rowBytes = 32 * 3;
            assert_eq!(avifImageRGBToYUV(aimg, &rgb), avifResult_AVIF_RESULT_OK);
            assert_eq!(
                avifEncoderAddImage(enc, aimg, 1, avifAddImageFlag_AVIF_ADD_IMAGE_FLAG_SINGLE as u32),
                avifResult_AVIF_RESULT_OK
            );
            let mut out = std::mem::zeroed::<avifRWData>();
            assert_eq!(avifEncoderFinish(enc, &mut out), avifResult_AVIF_RESULT_OK);
            let bytes = std::slice::from_raw_parts(out.data, out.size).to_vec();
            avifRWDataFree(&mut out);
            avifImageDestroy(aimg);
            avifEncoderDestroy(enc);
            bytes
        };

        assert!(is_avif(&avif_bytes));
        assert!(is_heif(&avif_bytes));

        let mut cfg = config_default();
        cfg.format = ImageFormat::Png;
        cfg.keep_exif = true;
        let (decoded, _) = run_pipeline(&avif_bytes, &cfg, None, None, None, None).unwrap();
        assert_eq!(
            (decoded.img.width(), decoded.img.height()),
            (16, 32),
            "AVIF with mif1 compatible brand must orient once to 16x32"
        );
        let px_tr = decoded.img.to_rgb8().get_pixel(12, 4).0;
        assert!(px_tr[0] > 180 && px_tr[2] < 80, "red quadrant must land top-right, got {px_tr:?}");

        let png = encode_to_vec(&decoded.img, &cfg, decoded.icc.as_deref(), decoded.exif.as_deref()).unwrap();
        let parsed = exif::Reader::new()
            .read_from_container(&mut std::io::Cursor::new(&png))
            .expect("output PNG EXIF must be readable");
        assert_eq!(
            parsed
                .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
                .and_then(|f| f.value.get_uint(0)),
            Some(1),
            "output EXIF Orientation must be normalized to 1 after auto-rotation"
        );
    }

    #[test]
    fn audit2_flag_compatibility_contract_preserved() {
        // --cut + --max rejected
        let mut c = config_default();
        c.cut = true;
        c.max_bytes = Some(17_000_000);
        assert!(validate_max_config(&c).is_err());

        // --merge --max 17MB --scan accepted
        let mut c = config_default();
        c.merge = true;
        c.format = ImageFormat::Pdf;
        c.scan = true;
        c.max_bytes = Some(17_000_000);
        assert!(validate_max_config(&c).is_ok());

        // --merge --max 17MB --lossless rejected
        c.lossless = true;
        assert!(validate_max_config(&c).is_err());

        // --size w20cm + --max rejected
        let mut c = config_default();
        c.print_w_cm = Some(20.0);
        c.max_bytes = Some(17_000_000);
        assert!(validate_max_config(&c).is_err());
    }
}


