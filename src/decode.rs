use anyhow::{Context, Result};
use std::io::Read;
use std::path::Path;
use std::sync::{Condvar, Mutex, OnceLock};

use flate2::read::GzDecoder;
use image::ImageDecoder;
use libavif_sys::*;
use libjxl_sys::*;

use crate::encode::avif_threads;
use crate::msg;
use crate::usable_ram;
use crate::util::{read16, read32};

use resvg::{tiny_skia, usvg};

const GIB: u64 = 1024 * 1024 * 1024;
const HARD_CAP: u64 = 8 * GIB;
const RAM_FRACTION: f64 = 0.6;

struct RuntimeLimits {
    max_alloc: u64,
    #[allow(dead_code)]
    budget: u64,
}

fn runtime_limits() -> &'static RuntimeLimits {
    static LIMITS: OnceLock<RuntimeLimits> = OnceLock::new();
    LIMITS.get_or_init(|| {
        let usable = ((usable_ram() as f64 * RAM_FRACTION) as u64).max(256 * 1024 * 1024);
        RuntimeLimits {
            max_alloc: usable.min(HARD_CAP),
            budget: usable,
        }
    })
}

pub(crate) struct MemBudget {
    total: u64,
    used: Mutex<u64>,
    cv: Condvar,
}

pub(crate) struct MemPermit<'a> {
    pub(crate) budget: &'a MemBudget,
    pub(crate) need: u64,
}

pub(crate) enum PermitUpgrade<'a> {
    Kept(MemPermit<'a>),
    Reacquired(MemPermit<'a>),
    TooLarge,
}

impl MemPermit<'_> {
    pub(crate) fn shrink_to(&mut self, new_need: u64) {
        if new_need < self.need {
            let delta = self.need - new_need;
            self.need = new_need;
            self.budget.release(delta);
        }
    }

    pub(crate) fn try_grow_to_with_evict(
        &mut self,
        new_need: u64,
        evict_one: impl FnMut() -> bool,
    ) -> bool {
        if new_need <= self.need {
            return true;
        }
        let add = new_need - self.need;
        if self.budget.try_acquire_with_evict(add, evict_one) {
            self.need = new_need;
            true
        } else {
            false
        }
    }
}

impl Drop for MemPermit<'_> {
    fn drop(&mut self) {
        if self.need > 0 {
            self.budget.release(self.need);
        }
    }
}

impl MemBudget {
    #[cfg(test)]
    pub(crate) fn new_for_test(total: u64) -> Self {
        Self {
            total,
            used: Mutex::new(0),
            cv: Condvar::new(),
        }
    }

    pub(crate) fn total(&self) -> u64 {
        self.total
    }

    #[cfg(test)]
    pub(crate) fn used(&self) -> u64 {
        *self.used.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn notify_waiters(&self) {
        let _used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        self.cv.notify_all();
    }

    pub(crate) fn acquire(&self, need: u64) -> bool {
        self.acquire_with_evict(need, || 0, || false)
    }

    fn room_for(&self, need: u64) -> bool {
        need <= self.total && (need < 1024 * 1024 || need <= crate::live_headroom())
    }

    pub(crate) fn acquire_with_evict(
        &self,
        need: u64,
        mut cache_gen: impl FnMut() -> u64,
        mut evict_one: impl FnMut() -> bool,
    ) -> bool {
        if need > self.total {
            return false;
        }
        let mut pressure_since = None;
        loop {
            let gen_before = cache_gen();
            if self.try_acquire(need) { return true; }
            if evict_one() { continue; }
            let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
            if cache_gen() != gen_before { continue; }
            if used.saturating_add(need) > self.total {
                // In-process pressure: a permit release will wake us.
                pressure_since = None;
                drop(self.cv.wait(used).unwrap_or_else(|e| e.into_inner()));
            } else if self.room_for(need) {
                *used += need;
                return true;
            } else {
                // Another application won't signal our condition variable.
                let start = pressure_since.get_or_insert_with(std::time::Instant::now);
                if start.elapsed() >= std::time::Duration::from_secs(3) { return false; }
                drop(self.cv.wait_timeout(used, std::time::Duration::from_millis(100))
                    .unwrap_or_else(|e| e.into_inner()));
            }
        }
    }

    pub(crate) fn try_acquire(&self, need: u64) -> bool {
        if !self.room_for(need) {
            return false;
        }
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        if used.saturating_add(need) > self.total {
            return false;
        }
        *used += need;
        true
    }

    pub(crate) fn try_acquire_with_evict(
        &self,
        need: u64,
        mut evict_one: impl FnMut() -> bool,
    ) -> bool {
        if need > self.total {
            return false;
        }
        loop {
            if self.try_acquire(need) {
                return true;
            }
            if !evict_one() {
                return false;
            }
        }
    }

    /// Two-step permit upgrade without single-thread or multi-thread deadlock:
    /// - Rejects `full_need > self.total` immediately without waiting.
    /// - Fast path: tries non-blocking `try_acquire_with_evict` for the delta while keeping `held`.
    /// - Slow path: calls `on_release()` (so the caller drops its raw buffer), drops `held`, and
    ///   then acquires `full_need` atomically while holding zero permits.
    pub(crate) fn upgrade_permit_with_evict<'a>(
        &'a self,
        mut held: MemPermit<'a>,
        full_need: u64,
        on_release: impl FnOnce(),
        mut cache_gen: impl FnMut() -> u64,
        mut evict_one: impl FnMut() -> bool,
    ) -> PermitUpgrade<'a> {
        if full_need > self.total {
            drop(held);
            return PermitUpgrade::TooLarge;
        }
        if full_need <= held.need {
            held.shrink_to(full_need);
            return PermitUpgrade::Kept(held);
        }
        let add = full_need - held.need;
        if self.try_acquire_with_evict(add, &mut evict_one) {
            held.need = full_need;
            return PermitUpgrade::Kept(held);
        }
        on_release();
        drop(held);
        if self.acquire_with_evict(full_need, &mut cache_gen, &mut evict_one) {
            PermitUpgrade::Reacquired(MemPermit {
                budget: self,
                need: full_need,
            })
        } else {
            PermitUpgrade::TooLarge
        }
    }

    fn release(&self, need: u64) {
        let need = need.min(self.total.max(1));
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        *used = used.saturating_sub(need);
        self.cv.notify_all();
    }
}

pub(crate) fn mem_budget() -> &'static MemBudget {
    static BUDGET: OnceLock<MemBudget> = OnceLock::new();
    BUDGET.get_or_init(|| MemBudget {
        total: runtime_limits().budget,
        used: Mutex::new(0),
        cv: Condvar::new(),
    })
}

pub(crate) fn budget_total() -> u64 {
    runtime_limits().budget
}

pub(crate) fn max_alloc() -> u64 {
    runtime_limits().max_alloc
}

// Header probes also run before the per-file panic boundary (Cut and JXL
// worker selection). Keep an unwinding codec local to the affected input.
fn guard_decoder<T>(decode: impl FnOnce() -> Option<T> + std::panic::UnwindSafe) -> Option<T> {
    std::panic::catch_unwind(decode).ok().flatten()
}

pub(crate) fn probe_dims(raw: &[u8]) -> Option<(u32, u32)> {
    guard_decoder(|| probe_dims_inner(raw))
}

fn probe_dims_inner(raw: &[u8]) -> Option<(u32, u32)> {
    if looks_like_svg(raw) {
        return probe_svg_dims(raw);
    }
    if raw.len() >= 24 && raw.starts_with(b"\x89PNG\r\n\x1a\n") {
        let w = u32::from_be_bytes([raw[16], raw[17], raw[18], raw[19]]);
        let h = u32::from_be_bytes([raw[20], raw[21], raw[22], raw[23]]);
        return Some((w, h));
    }
    if raw.len() >= 10 && (raw.starts_with(b"GIF87a") || raw.starts_with(b"GIF89a")) {
        let w = u16::from_le_bytes([raw[6], raw[7]]) as u32;
        let h = u16::from_le_bytes([raw[8], raw[9]]) as u32;
        return Some((w, h));
    }
    if raw.starts_with(b"BM") {
        let header = if raw.len() >= 18 {
            u32::from_le_bytes([raw[14], raw[15], raw[16], raw[17]])
        } else {
            0
        };
        if header == 12 && raw.len() >= 22 {
            let w = u16::from_le_bytes([raw[18], raw[19]]) as u32;
            let h = u16::from_le_bytes([raw[20], raw[21]]) as u32;
            return Some((w, h));
        }
        if header >= 40 && raw.len() >= 26 {
            let w = i32::from_le_bytes([raw[18], raw[19], raw[20], raw[21]]).unsigned_abs();
            let h = i32::from_le_bytes([raw[22], raw[23], raw[24], raw[25]]).unsigned_abs();
            return Some((w, h));
        }
        return None;
    }
    if raw.len() >= 14 && raw.starts_with(b"qoif") {
        let w = u32::from_be_bytes([raw[4], raw[5], raw[6], raw[7]]);
        let h = u32::from_be_bytes([raw[8], raw[9], raw[10], raw[11]]);
        return Some((w, h));
    }
    if raw.len() >= 3 && raw[0] == 0xFF && raw[1] == 0xD8 && raw[2] == 0xFF {
        return jpeg_dims(raw);
    }
    if raw.len() >= 30 && raw.starts_with(b"RIFF") && &raw[8..12] == b"WEBP" {
        return webp_dims(raw);
    }
    if is_jxl(raw) {
        if let Some(d) = probe_jxl_dims(raw) {
            return Some(d);
        }
    }
    if raw.len() >= 12 && &raw[4..12] == b"ftypcrx " {
        return bmff_tkhd_dims(raw);
    }
    if is_avif(raw) {
        if let Some(d) = probe_avif_dims(raw) {
            return Some(d);
        }
    }
    if raw.len() >= 12 && &raw[4..8] == b"ftyp" {
        if let Ok(ctx) = libheif_rs::HeifContext::read_from_bytes(raw) {
            if let Ok(handle) = ctx.primary_image_handle() {
                return Some((handle.width(), handle.height()));
            }
        }
    }
    if raw.len() >= 8 && (raw.starts_with(b"II*\0") || raw.starts_with(b"MM\0*")) {
        if camera_tiff(raw) {
            if let Some(d) = probe_raw_dims(raw).or_else(|| tiff_max_ifd_dims(raw)) {
                return Some(d);
            }
        }
        return tiff_dims(raw);
    }
    if is_raw_bytes(raw) {
        return probe_raw_dims(raw);
    }
    if raw.len() >= 6 && raw[0..4] == [0, 0, 1, 0] {
        return largest_icon(raw).map(|entry| entry.dims);
    }
    if let Ok(reader) = image::ImageReader::new(std::io::Cursor::new(raw)).with_guessed_format() {
        if let Ok((w, h)) = reader.into_dimensions() {
            if w > 0 && h > 0 {
                return Some((w, h));
            }
        }
    }
    None
}

fn jpeg_dims(raw: &[u8]) -> Option<(u32, u32)> {
    guard_decoder(|| jpeg_dims_inner(raw))
}

fn jpeg_dims_inner(raw: &[u8]) -> Option<(u32, u32)> {
    if let Some((marker @ (0xC3 | 0xC9 | 0xCA), body)) = crate::jpeg_frame_body(raw) {
        let sof = crate::metadata::parse_jpeg_sof_body(marker, body, None)?;
        return Some((sof.width, sof.height));
    }
    use zune_core::bytestream::ZCursor;
    use zune_core::options::DecoderOptions;
    use zune_jpeg::JpegDecoder;

    let mut decoder = JpegDecoder::new(ZCursor::new(raw));
    decoder.set_options(
        DecoderOptions::new_fast()
            .set_max_width(65535)
            .set_max_height(65535),
    );
    decoder.decode_headers().ok()?;
    let info = decoder.info()?;
    Some((u32::from(info.width), u32::from(info.height)))
}

fn webp_dims(raw: &[u8]) -> Option<(u32, u32)> {
    match &raw[12..16] {
        b"VP8X" if raw.len() >= 30 => {
            let w = 1 + u32::from_le_bytes([raw[24], raw[25], raw[26], 0]);
            let h = 1 + u32::from_le_bytes([raw[27], raw[28], raw[29], 0]);
            Some((w, h))
        }
        b"VP8L" if raw.len() >= 25 => {
            let v = u32::from_le_bytes([raw[21], raw[22], raw[23], raw[24]]);
            Some(((v & 0x3FFF) + 1, ((v >> 14) & 0x3FFF) + 1))
        }
        b"VP8 " if raw.len() >= 30 && raw[23..26] == [0x9D, 0x01, 0x2A] => {
            let w = u16::from_le_bytes([raw[26], raw[27]]) & 0x3FFF;
            let h = u16::from_le_bytes([raw[28], raw[29]]) & 0x3FFF;
            Some((w as u32, h as u32))
        }
        _ => None,
    }
}

fn first_tiff_profile(raw: &[u8]) -> Option<Vec<u8>> {
    let little = tiff_endian(raw)?;
    let dir = raw.get(read32(raw, 4, little)? as usize..)?;
    let count = read16(dir, 0, little)? as usize;
    let entry = dir.get(2..2 + 12 * count)?.as_chunks::<12>().0.iter()
        .find(|&e| read16(e, 0, little) == Some(0x8773))?;
    if !matches!(read16(entry, 2, little)?, 1 | 7) {
        return None;
    }
    let size = read32(entry, 4, little)? as usize;
    if !(128..=crate::svg_pdf::ICC_LIMIT).contains(&size) {
        return None;
    }
    let bytes = raw.get(read32(entry, 8, little)? as usize..)?.get(..size)?;
    if bytes[36..40] != *b"acsp" || read32(bytes, 0, false)? as usize != size {
        return None;
    }
    Some(bytes.to_vec())
}

// A scalar SHORT occupies the first two bytes of the inline value, also
// in big-endian files. Never treat an array offset as a tag value.
fn tiff_scalar(tag: &[u8], le: bool) -> Option<u32> {
    if read32(tag, 4, le)? != 1 { return None; }
    match read16(tag, 2, le)? {
        3 => read16(tag, 8, le).map(u32::from),
        4 => read32(tag, 8, le),
        _ => None,
    }
}

fn tiff_dims(raw: &[u8]) -> Option<(u32, u32)> {
    let little = raw.starts_with(b"II*\0");
    let ifd0 = read32(raw, 4, little)? as usize;
    let n = read16(raw, ifd0, little)? as usize;
    let mut w = None;
    let mut h = None;
    for i in 0..n {
        let e = ifd0 + 2 + i * 12;
        if e + 12 > raw.len() { break; }
        let tag = read16(raw, e, little)?;
        if tag == 0x0100 || tag == 0x0101 {
            let val = tiff_scalar(&raw[e..e+12], little)?;
            if tag == 0x0100 { w = Some(val); } else { h = Some(val); }
        }
    }
    Some((w?, h?))
}

fn probe_raw_dims(raw: &[u8]) -> Option<(u32, u32)> {
    match libraw(raw, None) {
        Ok(dims) => Some(dims),
        Err(rc) if can_try_rawler(raw, rc) => probe_rawler(raw),
        Err(_) => None,
    }
}

fn probe_rawler(raw: &[u8]) -> Option<(u32, u32)> {
    let source = rawler::rawsource::RawSource::new_from_slice(raw);
    let rawimage = rawler::decode_dummy(&source).ok()?;
    rawler_dims(rawimage.width, rawimage.height, rawimage.cpp, max_alloc())
}

// Match the native pixel and side limits. Rawler can hold a four-channel
// float intermediate and a 16-bit output at the same time. This matches
// the 6 * raster_need reservation used for RAW in compute_need_inner.
fn rawler_dims(w: usize, h: usize, cpp: usize, limit: u64) -> Option<(u32, u32)> {
    let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
    if !(1..=32768).contains(&w) || !(1..=32768).contains(&h) || !(1..=4).contains(&cpp) {
        return None;
    }
    let pixels = u64::from(w) * u64::from(h);
    (pixels <= 125_000_000 && pixels * 24 <= limit).then_some((w, h))
}

struct IconEntry<'a> {
    dims: (u32, u32),
    header: &'a [u8],
    data: &'a [u8],
}

// Select once by area, then color depth. Never allocate from an unchecked ICO offset/length.
fn largest_icon(raw: &[u8]) -> Option<IconEntry<'_>> {
    let count = usize::from(read16(raw, 4, true)?);
    let end = 6 + count * 16;
    let side = |byte: u8| if byte == 0 { 256 } else { u32::from(byte) };
    let header = raw.get(6..end)?.as_chunks::<16>().0.iter().max_by_key(|e| {
        (side(e[0]) * side(e[1]), u16::from_le_bytes([e[6], e[7]]))
    })?;
    let len = read32(header, 8, true)? as usize;
    let off = read32(header, 12, true)? as usize;
    if off < end || len < 8 { return None; }
    Some(IconEntry {
        dims: (side(header[0]), side(header[1])),
        header,
        data: raw.get(off..off.checked_add(len)?)?,
    })
}

fn decode_icon(raw: &[u8]) -> image::ImageResult<(image::DynamicImage, Option<Vec<u8>>)> {
    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid ICO entry");
    let entry = largest_icon(raw).ok_or_else(invalid)?;
    if entry.data.starts_with(b"\x89PNG\r\n\x1a\n") {
        // Older files may contain RGB or indexed PNGs, which the strict ICO decoder rejects.
        if read32(entry.data, 16, false) != Some(entry.dims.0)
            || read32(entry.data, 20, false) != Some(entry.dims.1)
        {
            return Err(invalid().into());
        }
        return decode_with_limits_fmt(entry.data, Some(image::ImageFormat::Png));
    }
    // Keep the ICO decoder's DIB palette and AND-mask treatment, with only the chosen entry.
    if entry.data.len() > 1024 * 1024 { return Err(invalid().into()); }
    let mut single = Vec::with_capacity(22 + entry.data.len());
    single.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
    // The payload is a checked slice of exactly the advertised length.
    single.extend_from_slice(&entry.header[..8]);
    single.extend_from_slice(&u32::try_from(entry.data.len()).map_err(|_| invalid())?.to_le_bytes());
    single.extend_from_slice(&22u32.to_le_bytes());
    single.extend_from_slice(entry.data);
    decode_with_limits_fmt(&single, Some(image::ImageFormat::Ico))
}

fn bmff_tkhd_dims(raw: &[u8]) -> Option<(u32, u32)> {
    let mut best: Option<(u32, u32)> = None;
    bmff_tkhd_scan(raw, 0, raw.len() as u64, 0, &mut best);
    best
}

fn bmff_tkhd_scan(
    raw: &[u8],
    start: u64,
    end: u64,
    depth: u32,
    best: &mut Option<(u32, u32)>,
) {
    if depth > 8 {
        return;
    }
    let mut off = start;
    while off + 8 <= end {
        let size32 = match raw.get(off as usize..off as usize + 4) {
            Some(s) => u32::from_be_bytes([s[0], s[1], s[2], s[3]]),
            None => return,
        };
        let ftype = match raw.get(off as usize + 4..off as usize + 8) {
            Some(s) => s,
            None => return,
        };
        let (hdr, size) = if size32 == 1 {
            let ls = match raw.get(off as usize + 8..off as usize + 16) {
                Some(s) => u64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]),
                None => return,
            };
            (16u64, ls)
        } else if size32 == 0 {
            (8u64, end - off)
        } else {
            (8u64, size32 as u64)
        };
        let Some(box_end) = off.checked_add(size) else { return; };
        if size < hdr || box_end > end {
            return;
        }
        let payload = off + hdr;

        if ftype == b"tkhd" && payload < box_end {
            let ver = raw[payload as usize];
            let woff = if ver == 1 { payload + 88 } else { payload + 76 };
            if woff + 8 <= box_end {
                let wf = u32::from_be_bytes([
                    raw[woff as usize],
                    raw[woff as usize + 1],
                    raw[woff as usize + 2],
                    raw[woff as usize + 3],
                ]);
                let hf = u32::from_be_bytes([
                    raw[woff as usize + 4],
                    raw[woff as usize + 5],
                    raw[woff as usize + 6],
                    raw[woff as usize + 7],
                ]);
                let (w, h) = (wf >> 16, hf >> 16);
                if bmff_sides_allowed(w, h) {
                    let area = (w as u64) * (h as u64);
                    let better = match *best {
                        Some((bw, bh)) => (bw as u64) * (bh as u64) < area,
                        None => true,
                    };
                    if better {
                        *best = Some((w, h));
                    }
                }
            }
        }

        if is_bmff_container(ftype) {
            let child = if ftype == b"meta" { payload + 4 } else { payload };
            if child <= box_end {
                bmff_tkhd_scan(raw, child, box_end, depth + 1, best);
            }
        }
        off = box_end;
    }
}

fn is_bmff_container(ftype: &[u8]) -> bool {
    const CONTAINERS: [&[u8]; 18] = [
        b"moov", b"trak", b"mdia", b"minf", b"stbl", b"edts", b"udta",
        b"moof", b"traf", b"mfra", b"meta", b"iprp", b"ipco", b"dinf",
        b"wave", b"ilst", b"ipro", b"keys",
    ];
    CONTAINERS.contains(&ftype)
}

fn jpeg_exif(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() < 4 {
        return None;
    }
    let mut i = 2usize;
    while i + 4 <= raw.len() {
        if raw[i] != 0xFF {
            return None;
        }
        let marker = raw[i + 1];
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        if marker == 0xD9 || marker == 0xDA {
            return None;
        }
        if marker == 0xFF {
            i += 1;
            continue;
        }
        let len = u16::from_be_bytes([raw[i + 2], raw[i + 3]]) as usize;
        if len < 2 || i + 2 + len > raw.len() {
            return None;
        }
        if marker == 0xE1 && len >= 8 && &raw[i + 4..i + 10] == b"Exif\0\0" {
            return Some(raw[i + 10..i + 2 + len].to_vec());
        }
        i += 2 + len;
    }
    None
}

fn png_exif(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() < 8 || &raw[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let mut i = 8usize;
    while i + 12 <= raw.len() {
        let len = u32::from_be_bytes([raw[i], raw[i + 1], raw[i + 2], raw[i + 3]]) as usize;
        let data_end = i.checked_add(8)?.checked_add(len)?;
        let chunk_end = data_end.checked_add(4)?;
        if chunk_end > raw.len() {
            return None;
        }
        if &raw[i + 4..i + 8] == b"eXIf" {
            return Some(raw[i + 8..data_end].to_vec());
        }
        i = chunk_end;
    }
    None
}

fn webp_exif(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() < 20 || &raw[0..4] != b"RIFF" || &raw[8..12] != b"WEBP" {
        return None;
    }
    let mut i = 12usize;
    while i + 8 <= raw.len() {
        let fourcc = &raw[i..i + 4];
        let size = u32::from_le_bytes([raw[i + 4], raw[i + 5], raw[i + 6], raw[i + 7]]) as usize;
        let start = i.checked_add(8)?;
        let end = start.checked_add(size)?;
        if end > raw.len() {
            return None;
        }
        if fourcc == b"EXIF" {
            return Some(raw[start..end].to_vec());
        }
        i = end + (size & 1);
    }
    None
}

fn probe_jxl_dims(raw: &[u8]) -> Option<(u32, u32)> {
    unsafe {
        let dec = JxlDecoderCreate(std::ptr::null());
        if dec.is_null() {
            return None;
        }
        let res = JxlDecoderSubscribeEvents(dec, JxlDecoderStatus_JXL_DEC_BASIC_INFO);
        if res != JxlDecoderStatus_JXL_DEC_SUCCESS {
            JxlDecoderDestroy(dec);
            return None;
        }
        let res = JxlDecoderSetInput(dec, raw.as_ptr(), raw.len());
        if res != JxlDecoderStatus_JXL_DEC_SUCCESS {
            JxlDecoderDestroy(dec);
            return None;
        }
        JxlDecoderCloseInput(dec);
        let mut info = std::mem::zeroed::<JxlBasicInfo>();
        let mut got_info = false;
        let mut last_status = i32::MIN;
        let mut stalled = 0u32;
        loop {
            let status = JxlDecoderProcessInput(dec);
            if status == JxlDecoderStatus_JXL_DEC_ERROR
                || status == JxlDecoderStatus_JXL_DEC_NEED_MORE_INPUT
            {
                JxlDecoderDestroy(dec);
                return None;
            }
            if status == JxlDecoderStatus_JXL_DEC_BASIC_INFO {
                if JxlDecoderGetBasicInfo(dec, &mut info) == JxlDecoderStatus_JXL_DEC_SUCCESS {
                    got_info = true;
                }
                break;
            }
            if status == JxlDecoderStatus_JXL_DEC_SUCCESS {
                break;
            }
            if status == last_status {
                stalled += 1;
                if stalled > 64 {
                    break;
                }
            } else {
                last_status = status;
                stalled = 0;
            }
        }
        let w = info.xsize;
        let h = info.ysize;
        JxlDecoderDestroy(dec);
        if !got_info || w == 0 || h == 0 {
            return None;
        }
        Some((w, h))
    }
}

// Included in compute_need_inner before decoding. The box is not
// decompressed: its contents cannot be longer than the input container.
pub(crate) const JXL_EXIF_LIMIT: u64 = 256 * 1024 * 1024;

pub(crate) fn jxl_exif(raw: &[u8]) -> Option<Vec<u8>> {
    use libjxl_sys::{JxlDecoderStatus_JXL_DEC_BOX as BOX, JxlDecoderStatus_JXL_DEC_BOX_COMPLETE as COMPLETE};
    let mut acc = Vec::<u8>::new();
    unsafe {
        let dec = JxlDecoderCreate(std::ptr::null());
        if dec.is_null() {
            return None;
        }
        // Drop the decoder before the buffer on every exit.
        let _guard = JxlDecoderGuard(dec);
        let events = JxlDecoderStatus_JXL_DEC_BOX | JxlDecoderStatus_JXL_DEC_BOX_COMPLETE;
        if JxlDecoderSubscribeEvents(dec, events) != JxlDecoderStatus_JXL_DEC_SUCCESS
            || JxlDecoderSetInput(dec, raw.as_ptr(), raw.len()) != JxlDecoderStatus_JXL_DEC_SUCCESS
        {
            return None;
        }
        JxlDecoderCloseInput(dec);

        let exif_type: [libc::c_char; 4] = [
            b'E' as libc::c_char,
            b'x' as libc::c_char,
            b'i' as libc::c_char,
            b'f' as libc::c_char,
        ];

        // A finite input has at most one box header per eight bytes.
        for _ in 0..=raw.len() / 8 {
            match JxlDecoderProcessInput(dec) {
                BOX if acc.is_empty() => {
                    let mut kind = [0; 4];
                    if JxlDecoderGetBoxType(dec, &mut kind, JXL_FALSE as libc::c_int)
                        != JxlDecoderStatus_JXL_DEC_SUCCESS || kind != exif_type
                    {
                        continue;
                    }
                    let mut size = 0;
                    if JxlDecoderGetBoxSizeContents(dec, &mut size) != JxlDecoderStatus_JXL_DEC_SUCCESS
                        || !(4..=JXL_EXIF_LIMIT.min(raw.len() as u64).min(max_alloc())).contains(&size)
                    {
                        return None;
                    }
                    let len = usize::try_from(size).ok()?;
                    acc.try_reserve_exact(len).ok()?;
                    acc.resize(len, 0);
                    if JxlDecoderSetBoxBuffer(dec, acc.as_mut_ptr(), len) != JxlDecoderStatus_JXL_DEC_SUCCESS {
                        return None;
                    }
                }
                COMPLETE if acc.is_empty() => continue,
                COMPLETE => {
                    if JxlDecoderReleaseBoxBuffer(dec) != 0 { return None; }
                    let off = u32::from_be_bytes(acc[..4].try_into().ok()?) as usize;
                    let start = 4usize.checked_add(off)?;
                    if start > acc.len() { return None; }
                    acc.drain(..start);
                    return Some(acc);
                }
                // The buffer already covers the whole declared uncompressed
                // box. Do not grow beyond it or expose partial EXIF. Pixels
                // are decoded independently of optional metadata.
                status if status == JxlDecoderStatus_JXL_DEC_BOX_NEED_MORE_OUTPUT => return None,
                _ => return None,
            }
        }
        None
    }
}

pub(crate) fn extract_exif(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() >= 3 && raw[0] == 0xFF && raw[1] == 0xD8 && raw[2] == 0xFF {
        return jpeg_exif(raw);
    }
    if raw.len() >= 8 && &raw[0..8] == b"\x89PNG\r\n\x1a\n" {
        return png_exif(raw);
    }
    if raw.len() >= 12 && &raw[0..4] == b"RIFF" && &raw[8..12] == b"WEBP" {
        return webp_exif(raw);
    }
    if is_heif(raw) {
        return heif_exif(raw);
    }
    if (raw.len() >= 8 && &raw[4..8] == b"JXL ") || raw.starts_with(&[0xFF, 0x0A]) {
        return jxl_exif(raw);
    }
    None
}

// ── decode_image ──────────────────────────────────────────────

pub(crate) fn is_jxl(raw: &[u8]) -> bool {
    (raw.len() >= 8 && &raw[4..8] == b"JXL ") || raw.starts_with(&[0xFF, 0x0A])
}

struct JxlDecoderGuard(*mut JxlDecoder);

impl Drop for JxlDecoderGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { JxlDecoderDestroy(self.0) };
        }
    }
}

struct JxlRunnerGuard(*mut libc::c_void);

impl Drop for JxlRunnerGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { JxlThreadParallelRunnerDestroy(self.0) };
        }
    }
}

pub(crate) struct JxlPrepared<'a> {
    raw: &'a [u8],
    w: u32,
    h: u32,
    grayscale: bool,
    alpha: bool,
}

fn jxl_icc_buffer(size: usize, limit: u64) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(size <= crate::svg_pdf::ICC_LIMIT && size as u64 <= limit,
        "JXL ICC profile exceeds memory limit ({size} bytes)");
    let mut buf = Vec::new();
    buf.try_reserve_exact(size)?;
    buf.resize(size, 0);
    Ok(buf)
}

impl<'a> JxlPrepared<'a> {
    pub(crate) fn prepare(raw: &'a [u8]) -> Option<Self> {
        if !is_jxl(raw) {
            return None;
        }
        unsafe {
            let dec = JxlDecoderCreate(std::ptr::null());
            if dec.is_null() {
                return None;
            }
            let res = JxlDecoderSubscribeEvents(dec, JxlDecoderStatus_JXL_DEC_BASIC_INFO);
            if res != JxlDecoderStatus_JXL_DEC_SUCCESS {
                JxlDecoderDestroy(dec);
                return None;
            }
            let res = JxlDecoderSetInput(dec, raw.as_ptr(), raw.len());
            if res != JxlDecoderStatus_JXL_DEC_SUCCESS {
                JxlDecoderDestroy(dec);
                return None;
            }
            JxlDecoderCloseInput(dec);

            let mut info = std::mem::zeroed::<JxlBasicInfo>();
            let mut got_info = false;
            let mut last_status = i32::MIN;
            let mut stalled = 0u32;
            loop {
                let status = JxlDecoderProcessInput(dec);
                if status == JxlDecoderStatus_JXL_DEC_ERROR
                    || status == JxlDecoderStatus_JXL_DEC_NEED_MORE_INPUT
                {
                    JxlDecoderDestroy(dec);
                    return None;
                }
                if status == JxlDecoderStatus_JXL_DEC_BASIC_INFO {
                    if JxlDecoderGetBasicInfo(dec, &mut info) == JxlDecoderStatus_JXL_DEC_SUCCESS {
                        got_info = true;
                    }
                    break;
                }
                if status == JxlDecoderStatus_JXL_DEC_SUCCESS {
                    break;
                }
                if status == last_status {
                    stalled += 1;
                    if stalled > 64 {
                        break;
                    }
                } else {
                    last_status = status;
                    stalled = 0;
                }
            }

            let w = info.xsize;
            let h = info.ysize;
            JxlDecoderDestroy(dec);

            if !got_info || w == 0 || h == 0 || w > 32768 || h > 32768 {
                return None;
            }

            Some(Self {
                raw,
                w,
                h,
                grayscale: info.num_color_channels == 1,
                alpha: info.alpha_bits > 0,
            })
        }
    }

    pub(crate) fn dims(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    #[allow(clippy::type_complexity)]
    pub(crate) fn decode(
        self,
        keep_exif: bool,
    ) -> Result<(image::DynamicImage, Option<Vec<u8>>, Option<Vec<u8>>)> {
        let Self { raw, w, h, grayscale, alpha } = self;
        let exif_blob = if keep_exif { jxl_exif(raw) } else { None };
        unsafe {
            let dec_ptr = JxlDecoderCreate(std::ptr::null());
            if dec_ptr.is_null() {
                anyhow::bail!("JXL decode failed: JxlDecoderCreate returned NULL");
            }
            let runner_ptr = JxlThreadParallelRunnerCreate(std::ptr::null(), avif_threads());
            let runner = JxlRunnerGuard(runner_ptr);
            let dec = JxlDecoderGuard(dec_ptr);
            if !runner.0.is_null() {
                JxlDecoderSetParallelRunner(dec.0, Some(JxlThreadParallelRunner), runner.0);
            }

            let events = JxlDecoderStatus_JXL_DEC_COLOR_ENCODING
                | JxlDecoderStatus_JXL_DEC_FULL_IMAGE;
            let res = JxlDecoderSubscribeEvents(dec.0, events);
            if res != JxlDecoderStatus_JXL_DEC_SUCCESS {
                anyhow::bail!("JXL decode failed: JxlDecoderSubscribeEvents: {}", res);
            }
            let res = JxlDecoderSetUnpremultiplyAlpha(dec.0, JXL_TRUE as i32);
            if res != JxlDecoderStatus_JXL_DEC_SUCCESS {
                anyhow::bail!("JXL decode failed: JxlDecoderSetUnpremultiplyAlpha: {}", res);
            }

            let res = JxlDecoderSetInput(dec.0, raw.as_ptr(), raw.len());
            if res != JxlDecoderStatus_JXL_DEC_SUCCESS {
                anyhow::bail!("JXL decode failed: JxlDecoderSetInput: {}", res);
            }
            JxlDecoderCloseInput(dec.0);

            let channels: u32 = match (grayscale, alpha) {
                (false, false) => 3,
                (false, true) => 4,
                (true, false) => 1,
                (true, true) => 2,
            };
            let format = JxlPixelFormat {
                num_channels: channels,
                data_type: JxlDataType_JXL_TYPE_UINT8,
                endianness: JxlEndianness_JXL_NATIVE_ENDIAN,
                align: 0,
            };

            let mut pixels: Vec<u8> = Vec::new();
            let mut icc: Option<Vec<u8>> = None;

            let mut got_full_image = false;
            let mut last_status = i32::MIN;
            let mut stalled = 0u32;
            loop {
                let status = JxlDecoderProcessInput(dec.0);
                if status == JxlDecoderStatus_JXL_DEC_ERROR
                    || status == JxlDecoderStatus_JXL_DEC_NEED_MORE_INPUT
                {
                    anyhow::bail!("JXL decode failed: JxlDecoderProcessInput: {}", status);
                }
                if status == JxlDecoderStatus_JXL_DEC_SUCCESS {
                    break;
                }
                if status == last_status {
                    stalled += 1;
                    if stalled > 64 {
                        anyhow::bail!("JXL decode stalled on status {}", status);
                    }
                } else {
                    last_status = status;
                    stalled = 0;
                }
                if status == JxlDecoderStatus_JXL_DEC_COLOR_ENCODING {
                    let mut icc_size: usize = 0;
                    if JxlDecoderGetICCProfileSize(
                        dec.0,
                        JxlColorProfileTarget_JXL_COLOR_PROFILE_TARGET_DATA,
                        &mut icc_size,
                    ) == JxlDecoderStatus_JXL_DEC_SUCCESS
                        && icc_size > 0
                    {
                        let mut buf = jxl_icc_buffer(icc_size, max_alloc())?;
                        if JxlDecoderGetColorAsICCProfile(
                            dec.0,
                            JxlColorProfileTarget_JXL_COLOR_PROFILE_TARGET_DATA,
                            buf.as_mut_ptr(),
                            icc_size,
                        ) == JxlDecoderStatus_JXL_DEC_SUCCESS
                        {
                            icc = Some(buf);
                        }
                    }
                }

                if status == JxlDecoderStatus_JXL_DEC_NEED_IMAGE_OUT_BUFFER {
                    let mut size: usize = 0;
                    let sz_res = JxlDecoderImageOutBufferSize(dec.0, &format, &mut size);
                    if sz_res != JxlDecoderStatus_JXL_DEC_SUCCESS
                        || size == 0
                        || (size as u64) > runtime_limits().max_alloc
                    {
                        anyhow::bail!(
                            "JXL decode failed: JxlDecoderImageOutBufferSize: status={} size={}",
                            sz_res,
                            size
                        );
                    }
                    pixels = vec![0u8; size];
                    let res = JxlDecoderSetImageOutBuffer(
                        dec.0,
                        &format,
                        pixels.as_mut_ptr() as *mut libc::c_void,
                        size,
                    );
                    if res != JxlDecoderStatus_JXL_DEC_SUCCESS {
                        anyhow::bail!("JXL decode failed: JxlDecoderSetImageOutBuffer: {}", res);
                    }
                }
                if status == JxlDecoderStatus_JXL_DEC_FULL_IMAGE {
                    got_full_image = true;
                    break;
                }
            }
            if !got_full_image {
                anyhow::bail!("JXL decode failed: no full image frame decoded");
            }

            let exif = exif_blob;

            let img = match (grayscale, alpha) {
                (false, false) => image::RgbImage::from_raw(w, h, pixels)
                    .map(image::DynamicImage::ImageRgb8)
                    .context("JXL buffer size mismatch")?,
                (false, true) => image::RgbaImage::from_raw(w, h, pixels)
                    .map(image::DynamicImage::ImageRgba8)
                    .context("JXL buffer size mismatch")?,
                (true, false) => image::GrayImage::from_raw(w, h, pixels)
                    .map(image::DynamicImage::ImageLuma8)
                    .context("JXL buffer size mismatch")?,
                (true, true) => image::GrayAlphaImage::from_raw(w, h, pixels)
                    .map(image::DynamicImage::ImageLumaA8)
                    .context("JXL buffer size mismatch")?,
            };

            Ok((img, icc, exif))
        }
    }
}

/// The 18-byte TGA header is the only way to recognise a TGA that arrives without a file name (a
/// pipe). It is consulted last and only when there is no name at all, so it can never override a
/// real extension, and its four checks never see a file another format already claimed.
fn looks_like_tga(raw: &[u8]) -> bool {
    if raw.len() < 18 {
        return false;
    }
    matches!(raw[2], 1 | 2 | 3 | 9 | 10 | 11)
        && matches!(raw[16], 8 | 15 | 16 | 24 | 32)
        && u16::from_le_bytes([raw[12], raw[13]]) > 0
        && u16::from_le_bytes([raw[14], raw[15]]) > 0
}

// Pixels, embedded ICC profile and EXIF, in that order.
type DecodedImage = (image::DynamicImage, Option<Vec<u8>>, Option<Vec<u8>>);

pub(crate) fn decode_image(
    raw: &[u8],
    path: Option<&Path>,
    target: Option<(u32, u32)>,
    svg: Option<&usvg::Tree>,
    keep_exif: bool,
) -> Result<DecodedImage> {
    decode_image_profiled(raw, path, target, svg, keep_exif, false)
}

pub(crate) fn decode_image_profiled(
    raw: &[u8],
    path: Option<&Path>,
    target: Option<(u32, u32)>,
    svg: Option<&usvg::Tree>,
    keep_exif: bool,
    profile: bool,
) -> Result<DecodedImage> {
    if let Some(tree) = svg {
        let (tw, th) = match target {
            Some(d) => d,
            None => {
                let size = tree.size();
                (size.width().ceil() as u32, size.height().ceil() as u32)
            }
        };
        let img = decode_svg(tree, tw, th).map_err(anyhow::Error::msg)?;
        return Ok((img, None, None));
    }

    // `avif` goes before `extract_exif` and `heif`: a file whose primary brand is `mif1` with
    // compatible `avif` also matches `is_heif`, while `decode_avif` extracts EXIF itself.
    if is_avif(raw) && !is_raw_bytes(raw) {
        return decode_avif(raw, keep_exif);
    }

    let exif = if keep_exif { extract_exif(raw) } else { None };
    if raw.len() >= 3 && raw[0] == 0xFF && raw[1] == 0xD8 && raw[2] == 0xFF {
        if let Some((img, icc)) = decode_jpeg_fast(raw) {
            return Ok((img, icc, exif));
        }
    }
    // A generic TIFF reader can return the first IFD (an embedded preview).
    // Only full sensor development counts as success for camera files.
    let plain_tiff = tiff_endian(raw).is_some() && !camera_tiff(raw)
        && path.and_then(Path::extension).is_none_or(|e| {
            e.eq_ignore_ascii_case("tif") || e.eq_ignore_ascii_case("tiff")
                || (crate::IMAGE_INPUT_EXTS.iter().any(|name| e.eq_ignore_ascii_case(name))
                    && standalone_tiff(raw))
        });
    if is_raw_bytes(raw) && !plain_tiff {
        return Ok((develop_camera(raw, profile)?, None, exif));
    }
    if is_heif(raw) {
        let img = decode_heif_manual(raw, path)?;
        return Ok((img, None, exif));
    }
    if let Ok((img, icc)) = decode_with_limits(raw) {
        return Ok((img, icc, exif));
    }
    let named_tga = path.is_some_and(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("tga")));
    if path.is_some() && !plain_tiff && !named_tga {
        if let Ok(img) = develop_camera(raw, profile) {
            return Ok((img, None, exif));
        }
    }
    // TGA is the only promised input format with no magic bytes, so content sniffing cannot recognise
    // it. A file name wins: `.tga` is decoded as TGA, and a named `.tga` that fails is *not* retried
    // through the header path (one attempt, one message). Only a nameless stream (a pipe) is allowed
    // to fall back to the header check. Neither path ever touches `probe_dims`, so a random binary is
    // never sized as a TGA container.
    let nameless_tga = path.is_none() && looks_like_tga(raw);
    if named_tga || nameless_tga {
        if let Ok((img, icc)) = decode_with_limits_fmt(raw, Some(image::ImageFormat::Tga)) {
            return Ok((img, icc, exif));
        }
    }
    anyhow::bail!("{}", msg().err_unsupported)
}

pub(crate) fn decode_with_limits(raw: &[u8]) -> image::ImageResult<(image::DynamicImage, Option<Vec<u8>>)> {
    if raw.starts_with(&[0, 0, 1, 0]) {
        return decode_icon(raw);
    }
    decode_with_limits_fmt(raw, None)
}

fn limited_reader(
    raw: &[u8],
    format: Option<image::ImageFormat>,
) -> image::ImageResult<image::ImageReader<std::io::Cursor<&[u8]>>> {
    // `ImageReader::with_format` is an associated function taking the reader first (not a method):
    // see image-0.25.10/src/io/image_reader_type.rs:101.
    let mut reader = match format {
        Some(f) => image::ImageReader::with_format(std::io::Cursor::new(raw), f),
        None => image::ImageReader::new(std::io::Cursor::new(raw)).with_guessed_format()?,
    };
    let mut limits = image::Limits::default();
    let max_side = if reader.format() == Some(image::ImageFormat::Ico) { 256 } else { 32768 };
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(runtime_limits().max_alloc);
    reader.limits(limits);
    Ok(reader)
}

pub(crate) fn high_depth_channels(raw: &[u8]) -> Option<u64> {
    use image::ImageFormat;
    let format = image::guess_format(raw).ok();
    match format {
        Some(ImageFormat::Png) if raw.get(24) == Some(&16) => match raw.get(25)? {
            0 => Some(1),
            2 => Some(3),
            4 => Some(2),
            6 => Some(4),
            _ => None,
        },
        Some(ImageFormat::Tiff) if camera_tiff(raw) => Some(3),
        Some(ImageFormat::Tiff | ImageFormat::Pnm) => {
            let color = limited_reader(raw, format).ok()?.into_decoder().ok()?.color_type();
            let channels = color.channel_count();
            (color.bits_per_pixel() >= 16 * u16::from(channels)).then_some(u64::from(channels))
        }
        Some(ImageFormat::Hdr) => Some(3),
        Some(ImageFormat::OpenExr) => Some(4),
        _ if is_raw_bytes(raw) => Some(3),
        _ => None,
    }
}

fn decode_with_limits_fmt(
    raw: &[u8],
    format: Option<image::ImageFormat>,
) -> image::ImageResult<(image::DynamicImage, Option<Vec<u8>>)> {
    std::panic::catch_unwind(|| decode_with_limits_inner(raw, format)).unwrap_or_else(|_| {
        Err(image::ImageError::Decoding(image::error::DecodingError::new(
            format.map_or(image::error::ImageFormatHint::Unknown, Into::into),
            "Image decoder aborted",
        )))
    })
}

fn decode_with_limits_inner(
    raw: &[u8],
    format: Option<image::ImageFormat>,
) -> image::ImageResult<(image::DynamicImage, Option<Vec<u8>>)> {
    let reader = limited_reader(raw, format)?;
    let is_webp = reader.format() == Some(image::ImageFormat::WebP);
    let mut decoder = reader.into_decoder()?;
    let keep_icc = matches!(
        decoder.original_color_type(),
        image::ExtendedColorType::Rgb8
            | image::ExtendedColorType::Rgba8
            | image::ExtendedColorType::Rgb16
            | image::ExtendedColorType::Rgba16
            | image::ExtendedColorType::Rgb32F
            | image::ExtendedColorType::Rgba32F
            | image::ExtendedColorType::Bgr8
            | image::ExtendedColorType::Bgra8
    );
    let gray = matches!(
        decoder.original_color_type(),
        image::ExtendedColorType::L1 | image::ExtendedColorType::L2 | image::ExtendedColorType::L4
            | image::ExtendedColorType::L8 | image::ExtendedColorType::La8
            | image::ExtendedColorType::L16 | image::ExtendedColorType::La16
    );
    let icc = if keep_icc || gray {
        decoder.icc_profile()?.or_else(|| first_tiff_profile(raw))
            .filter(|p| !gray || (p.len() >= 128 && &p[16..20] == b"GRAY"))
    } else {
        None
    };
    if is_webp {
        if decoder.total_bytes() > runtime_limits().max_alloc {
            return Err(image::ImageError::Limits(image::error::LimitError::from_kind(
                image::error::LimitErrorKind::InsufficientMemory,
            )));
        }
        if let Some(img) = decode_static_webp(raw, decoder.dimensions(), decoder.color_type()) {
            return Ok((img, icc));
        }
    }
    let img = image::DynamicImage::from_decoder(decoder)?;
    Ok((img, icc))
}

// Keep the image reader's limits, metadata and animation handling. Only replace
// the pixel decode when both readers agree on the exact output layout.
fn decode_static_webp(
    raw: &[u8],
    dims: (u32, u32),
    color: image::ColorType,
) -> Option<image::DynamicImage> {
    let features = webp::BitstreamFeatures::new(raw)?;
    let (w, h) = dims;
    if features.has_animation() || (features.width(), features.height()) != dims {
        return None;
    }
    let decode = match (color, features.has_alpha()) {
        (image::ColorType::Rgb8, false) => libwebp_sys::WebPDecodeRGBInto,
        (image::ColorType::Rgba8, true) => libwebp_sys::WebPDecodeRGBAInto,
        _ => return None,
    };
    let stride = w.checked_mul(u32::from(color.bytes_per_pixel()))?;
    let len = usize::try_from(u64::from(stride) * u64::from(h)).ok()?;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(len).ok()?;
    pixels.resize(len, 0);
    // SAFETY: raw and pixels are disjoint, live for the call, and described by
    // their exact byte lengths. The checked stride covers one full RGB(A) row.
    let ptr = unsafe {
        decode(raw.as_ptr(), raw.len(), pixels.as_mut_ptr(), len, i32::try_from(stride).ok()?)
    };
    if ptr != pixels.as_mut_ptr() {
        return None;
    }
    if features.has_alpha() {
        image::RgbaImage::from_raw(w, h, pixels).map(image::DynamicImage::ImageRgba8)
    } else {
        image::RgbImage::from_raw(w, h, pixels).map(image::DynamicImage::ImageRgb8)
    }
}

fn decode_jpeg_fast(raw: &[u8]) -> Option<(image::DynamicImage, Option<Vec<u8>>)> {
    guard_decoder(|| decode_jpeg_fast_inner(raw))
}

fn decode_jpeg_fast_inner(raw: &[u8]) -> Option<(image::DynamicImage, Option<Vec<u8>>)> {
    let (dw, dh) = jpeg_dims(raw)?;
    let worst = (dw as u64).saturating_mul(dh as u64).saturating_mul(4);
    if worst > runtime_limits().max_alloc {
        return None;
    }

    let (marker, body) = crate::jpeg_frame_body(raw)?;
    let frame = crate::metadata::parse_jpeg_sof_body(marker, body, None)?;
    if matches!(marker, 0xC3 | 0xC9 | 0xCA) {
        let img = decode_special_jpeg(raw, marker, body, &frame)?;
        return Some((img, crate::svg_pdf::jpeg_icc(raw)));
    }
    let mut decoder = zune_jpeg::JpegDecoder::new(zune_core::bytestream::ZCursor::new(raw));
    if frame.components == 1 {
        // zune defaults to RGB even when the frame has only one component.
        decoder.set_options(zune_core::options::DecoderOptions::default()
            .jpeg_set_out_colorspace(zune_core::colorspace::ColorSpace::Luma));
    }
    let data = decoder.decode().ok()?;
    let info = decoder.info()?;
    let px = decoder.output_colorspace()?;
    let (w, h) = (info.width as u32, info.height as u32);
    let icc = match px {
        zune_core::colorspace::ColorSpace::Luma
        | zune_core::colorspace::ColorSpace::RGB
        | zune_core::colorspace::ColorSpace::RGBA => decoder.icc_profile().filter(|profile| {
            // Keep the original four-channel profile in the PDF passthrough
            // stream only. This decoder has already converted CMYK to RGB.
            frame.components != 4 || profile.get(16..20) == Some(b"RGB ")
        }),
        _ => None,
    };
    let img = match px {
        zune_core::colorspace::ColorSpace::RGB => {
            image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(w, h, data)?)
        }
        zune_core::colorspace::ColorSpace::Luma => {
            image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(w, h, data)?)
        }
        zune_core::colorspace::ColorSpace::RGBA => {
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w, h, data)?)
        }
        _ => return None,
    };
    Some((img, icc))
}

// Resolve both raster and PDF output against one immutable system font list.
fn svg_fonts() -> &'static std::sync::Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<std::sync::Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        std::sync::Arc::new(db)
    })
}

// A document can reference multiple images. Their encoded bytes survive
// validation, whereas successive decoder workspaces can reuse the same peak.
// Never sleep inside a resolver. Remember a denied peak for a clean retry.
pub(crate) struct SvgSpace<'a>(Mutex<SvgCharge<'a>>);

struct SvgCharge<'a> {
    permit: MemPermit<'a>,
    live: u64,
    denied: u64,
}

impl Default for SvgSpace<'static> {
    fn default() -> Self {
        Self::new(MemPermit { budget: mem_budget(), need: 0 }, 0)
    }
}

impl<'a> SvgSpace<'a> {
    pub(crate) fn new(permit: MemPermit<'a>, live: u64) -> Self {
        Self(Mutex::new(SvgCharge { permit, live, denied: 0 }))
    }

    pub(crate) fn claim(&self, bytes: u64, retain: bool) -> Option<()> {
        let mut state = self.0.lock().ok()?;
        let peak = state.live.checked_add(bytes)?;
        if !state.permit.try_grow_to_with_evict(peak, || false) {
            state.denied = state.denied.max(peak);
            return None;
        }
        if retain { state.live = peak; }
        Some(())
    }

    pub(crate) fn finish(self) -> Result<(MemPermit<'a>, u64)> {
        let state = self.0.into_inner().map_err(|_| anyhow::anyhow!("SVG memory accounting failed"))?;
        if state.denied != 0 { return Err(SvgPressure(state.denied).into()); }
        Ok((state.permit, state.live))
    }
}

// A nested SVGZ shares its parent's accounting. Return only the bytes we
// claimed, even if allocation, decompression or XML validation fails.
struct SvgBufferCharge<'s, 'a> {
    space: &'s SvgSpace<'a>,
    bytes: usize,
}

impl Drop for SvgBufferCharge<'_, '_> {
    fn drop(&mut self) {
        if self.bytes != 0 {
            let mut state = self.space.0.lock().unwrap_or_else(|e| e.into_inner());
            state.live -= self.bytes as u64;
        }
    }
}

#[derive(Debug)]
pub(crate) struct SvgPressure(pub u64);

impl std::fmt::Display for SvgPressure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SVG — {}", msg().err_memory_pressure)
    }
}
impl std::error::Error for SvgPressure {}

// Neither resvg nor every PDF reader can decode arithmetic or lossless
// JPEGs. Normalize these once for both rendering paths. A failed conversion
// must fail the document rather than silently remove an <image> node.
#[derive(Default)]
struct SvgImages {
    space: SvgSpace<'static>,
    failed: std::sync::atomic::AtomicBool,
    reserved: Mutex<u64>,
    cmyk: Mutex<CmykSources>,
    nesting: std::sync::atomic::AtomicUsize,
}

// The raster renderer needs RGB, whereas vector PDF should embed the
// original four-channel JPEG. Keep a per-document association by Arc
// identity (not by pixel values, which can coincide for distinct profiles).
#[derive(Default)]
pub(crate) struct CmykSources(std::collections::BTreeMap<usize, CmykSource>);

struct CmykSource {
    png: std::sync::Arc<Vec<u8>>,
    jpeg: usvg::ImageKind,
}

impl CmykSources {
    pub(crate) fn original<'a>(&'a self, kind: &'a usvg::ImageKind) -> &'a usvg::ImageKind {
        if let usvg::ImageKind::PNG(png) = kind {
            if let Some(source) = self.0.get(&(std::sync::Arc::as_ptr(png) as usize)) {
                if std::sync::Arc::ptr_eq(png, &source.png) {
                    return &source.jpeg;
                }
            }
        }
        kind
    }
}

impl SvgImages {
    fn record(&self, image: Option<usvg::ImageKind>) -> Option<usvg::ImageKind> {
        if image.is_none() {
            self.failed.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        image
    }

    fn resolve(&self, image: usvg::ImageKind) -> Option<usvg::ImageKind> {
        use usvg::ImageKind::*;
        let checked = match image {
            JPEG(data) => self.record(guard_decoder(|| self.checked_jpeg(&data)))?,
            other => other,
        };
        // usvg calls actual_size *after* our resolver returns. Mirror that
        // gate so it cannot silently discard a visible image.
        let (raw, format) = match &checked {
            JPEG(raw) => (raw, image::ImageFormat::Jpeg),
            PNG(raw) => (raw, image::ImageFormat::Png),
            GIF(raw) => (raw, image::ImageFormat::Gif),
            WEBP(raw) => (raw, image::ImageFormat::WebP),
            SVG(_) => return Some(checked),
        };
        let valid = guard_decoder(|| {
            let size = imagesize::blob_size(raw).ok()?;
            let (w, h) = (u32::try_from(size.width).ok()?, u32::try_from(size.height).ok()?);
            if w == 0 || h == 0 { return None; }
            if format != image::ImageFormat::Jpeg {
                let peak = estimate_image_peak(w, h, raw.len())?;
                if peak > vector_peak_cap() { return None; }
                self.space.claim(peak, false)?;
                if format == image::ImageFormat::Png {
                    resvg::tiny_skia::Pixmap::decode_png(raw).ok()?;
                } else {
                    decode_with_limits_fmt(raw, Some(format)).ok()?;
                }
            }
            Some(())
        });
        self.record(valid.map(|_| checked))
    }

    fn resolve_bytes(&self, data: std::sync::Arc<Vec<u8>>, opt: &usvg::Options,
                  res: &usvg::Resolvers) -> Option<usvg::ImageKind> {
        use usvg::ImageKind;
        let image = match image::guess_format(&data).ok() {
            Some(image::ImageFormat::Jpeg) => {
                // Preserve failed references only for structural inspection.
                // resolve records the failure before usvg sees the node.
                return self.resolve(ImageKind::JPEG(data.clone())).or(Some(ImageKind::JPEG(data)));
            }
            Some(image::ImageFormat::Png) => ImageKind::PNG(data),
            Some(image::ImageFormat::Gif) => ImageKind::GIF(data),
            Some(image::ImageFormat::WebP) => ImageKind::WEBP(data),
            _ if data.starts_with(&[0x1f, 0x8b]) || looks_like_svg(&data) => {
                return self.nested_svg(&data, opt, res);
            }
            _ => return None,
        };
        self.resolve(image)
    }

    fn nested_svg(&self, data: &[u8], opt: &usvg::Options, res: &usvg::Resolvers) -> Option<usvg::ImageKind> {
        use std::sync::atomic::Ordering::Relaxed;
        // usvg resolves subimages synchronously in the current document.
        // Refuse excessive nesting before even inflating a child SVGZ.
        if self.nesting.fetch_add(1, Relaxed) >= MAX_SVG_DEPTH {
            self.nesting.fetch_sub(1, Relaxed);
            return None;
        }
        let tree = with_svg_space(data, &self.space, |xml| {
            validate_svg_uris(&svg_xml_document(xml)?, true)?;
            // Retain usvg's prohibition on external references in a subimage.
            usvg::Tree::from_data_nested(xml.as_bytes(), opt, res).context("Invalid nested SVG")
        });
        self.nesting.fetch_sub(1, Relaxed);
        tree.ok().map(usvg::ImageKind::SVG)
    }

    fn checked_jpeg(&self, raw: &std::sync::Arc<Vec<u8>>) -> Option<usvg::ImageKind> {
        use image::ImageEncoder;
        let (marker, body) = crate::jpeg_frame_body(raw)?;
        let sof = crate::metadata::parse_jpeg_sof_body(marker, body, None)?;
        let standard = matches!(marker, 0xC0..=0xC2) && body[0] == 8;
        let cmyk = standard && sof.components == 4;
        if !matches!(sof.components, 1 | 3 | 4) {
            return None;
        }
        let peak = if standard && !cmyk {
            estimate_image_peak(sof.width.next_multiple_of(32), sof.height.next_multiple_of(32), raw.len())?
        } else {
            special_jpeg_peak(&sof, raw.len())
        };
        // Ordinary JPEG scratch is released between images. Only converted
        // images accumulate additional encoded buffers in the parsed tree.
        {
            let mut used = self.reserved.lock().ok()?;
            let total = used.checked_add(peak).filter(|&total| total <= vector_peak_cap())?;
            if !standard || cmyk { *used = total; }
        }
        // Parsing can already hold the input permit. Never wait for another
        // worker here, as it could be holding its own document while parsing.
        self.space.claim(peak, !standard || cmyk)?;
        let normalized = crate::metadata::jpeg_for_svg(raw)?;
        let raw = &normalized;
        if (standard || matches!(marker, 0xC9 | 0xCA)) && !crate::jpeg_dct::complete_coefficients(raw) {
            return None;
        }
        if standard && !cmyk {
            // resvg can omit a failed image without failing the page. Check
            // its actual RGBA decoding path before accepting the document.
            let opts = zune_core::options::DecoderOptions::default()
                .set_strict_mode(true)
                .jpeg_set_out_colorspace(zune_core::colorspace::ColorSpace::RGBA);
            let mut decoder = zune_jpeg::JpegDecoder::new_with_options(
                zune_core::bytestream::ZCursor::new(raw.as_slice()), opts,
            );
            let data = decoder.decode().ok()?;
            if decoder.output_colorspace()? != zune_core::colorspace::ColorSpace::RGBA
                || data.len() as u64 != u64::from(sof.width) * u64::from(sof.height) * 4
            {
                return None;
            }
            // Preserve the original compressed stream for vector PDF.
            return Some(usvg::ImageKind::JPEG(raw.clone()));
        }
        let pixels = if cmyk {
            // zune's four-channel CMYK/YCCK -> RGBA path does not produce
            // reliable alpha. Use its RGB path and an explicitly opaque PNG.
            let rgb = decode_jpeg_fast(raw)?.0;
            if !matches!(rgb, image::DynamicImage::ImageRgb8(_)) { return None; }
            rgb
        } else {
            decode_special_jpeg(raw, marker, body, &sof)?
        };
        let mut png = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
        if !cmyk {
            if let Some(profile) = crate::svg_pdf::jpeg_icc(raw) {
                encoder.set_icc_profile(profile).ok()?;
            }
        }
        pixels.write_with_encoder(encoder).ok()?;
        let png = std::sync::Arc::new(png);
        if cmyk {
            self.cmyk.lock().ok()?.0.insert(std::sync::Arc::as_ptr(&png) as usize,
                CmykSource { png: png.clone(), jpeg: usvg::ImageKind::JPEG(raw.clone()) });
        }
        Some(usvg::ImageKind::PNG(png))
    }
}

fn special_jpeg_peak(sof: &crate::metadata::JpegSofHeader, raw_len: usize) -> u64 {
    // Lossless prediction buffers, component planes, packed pixels and PNG.
    (u64::from(sof.width) * u64::from(sof.height) * 32).saturating_add(raw_len as u64)
}

fn decode_special_jpeg(raw: &[u8], marker: u8, body: &[u8], sof: &crate::metadata::JpegSofHeader) -> Option<image::DynamicImage> {
    if body.first() != Some(&8) || !matches!(sof.components, 1 | 3)
        || special_jpeg_peak(sof, raw.len()) > max_alloc() {
        return None;
    }
    if matches!(marker, 0xC9 | 0xCA) && crate::metadata::is_complete_jpeg_stream(raw, false) {
        return Some(crate::jpeg_dct::decode_scaled_jpeg(raw, 8, 8)?.0);
    }
    if marker != 0xC3 { return None; }
    // Lossless decoding returns component samples. Only accept explicit RGB
    // or monochrome, without subsampling or a point transform.
    let mut components = body[6..].as_chunks::<3>().0.iter();
    if (sof.components == 3 && !components.clone().map(|c| c[0]).eq(*b"RGB"))
        || components.any(|c| c[1] != 0x11) { return None; }
    if !crate::metadata::is_single_lossless_scan(raw) { return None; }
    let (w, h) = (sof.width, sof.height);
    let bytes = std::panic::catch_unwind(|| {
        let mut decoder = jpeg_decoder::Decoder::new(raw);
        decoder.set_max_decoding_buffer_size(w as usize * h as usize * sof.components);
        decoder.decode().ok()
    }).ok()??;
    if sof.components == 1 {
        image::GrayImage::from_raw(w, h, bytes).map(image::DynamicImage::ImageLuma8)
    } else {
        image::RgbImage::from_raw(w, h, bytes).map(image::DynamicImage::ImageRgb8)
    }
}

// Also reject growth after metadata() without allocating an extra buffer.
fn read_svg_resource(mut file: impl Read, len: u64) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    let len = usize::try_from(len).ok()?;
    buf.try_reserve_exact(len).ok()?;
    buf.resize(len, 0);
    file.read_exact(&mut buf).ok()?;
    (file.read(&mut [0]).ok()? == 0).then_some(buf)
}

mod svg_file;

fn svg_resolvers(images: &SvgImages) -> usvg::Resolvers<'_> {
    static RESOLVER: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    usvg::Resolvers {
        font: RESOLVER.get_or_init(|| usvg::FontdbResolver::new(|| svg_fonts().clone())),
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(move |_, data, opt, res| {
                images.record(images.resolve_bytes(data, opt, res))
            }),
            resolve_string: Box::new(move |href, opt, res| {
                // One path for every extension. No fallback to unbounded fs::read.
                let load = || {
                    let file = svg_file::open(opt.resources_dir.as_deref()?, href)?;
                    let meta = file.metadata().ok()?;
                    let len = meta.len();
                    if !meta.is_file() || len > max_alloc().min(crate::MAX_INPUT_SIZE) { return None; }
                    images.space.claim(len, true)?;
                    let buf = read_svg_resource(file, len)?;
                    let image = images.resolve_bytes(std::sync::Arc::new(buf), opt, res)?;
                    // The parsed tree can retain many different external files.
                    let mut used = images.reserved.lock().ok()?;
                    *used = used.checked_add(len).filter(|&n| n <= vector_peak_cap())?;
                    Some(image)
                };
                images.record(load())
            }),
        },
    }
}

// Check the requested face *before* fontdb's best-match and family fallbacks.
// The renderer can only reproduce a missing face using the local substitute.
fn exact_svg_face(font: &usvg::Font) -> bool {
    use usvg::fontdb::{Family, Query, Weight};
    let family = match font.families().first() {
        Some(usvg::FontFamily::Named(n)) => Family::Name(n),
        Some(usvg::FontFamily::Serif) => Family::Serif,
        Some(usvg::FontFamily::SansSerif) => Family::SansSerif,
        Some(usvg::FontFamily::Monospace) => Family::Monospace,
        Some(usvg::FontFamily::Cursive) => Family::Cursive,
        Some(usvg::FontFamily::Fantasy) => Family::Fantasy,
        None => return false,
    };
    let query = Query {
        families: &[family],
        weight: Weight(font.weight()),
        style: font.style().into(),
        stretch: font.stretch().into(),
    };
    let db = svg_fonts();
    db.query(&query).and_then(|id| db.face(id)).is_some_and(|face| {
        face.weight == query.weight && face.style == query.style && face.stretch == query.stretch
    })
}

// A missing face alone does not require rasterizing a PDF.
fn svg_needs_substitute(group: &usvg::Group, depth: usize) -> bool {
    depth <= MAX_SVG_DEPTH && group.children().iter().any(|node| match node {
        usvg::Node::Group(g) => svg_needs_substitute(g, depth + 1),
        usvg::Node::Text(t) => t.chunks().iter().flat_map(|c| c.spans())
            .any(|span| !exact_svg_face(span.font())),
        _ => false,
    })
}

fn svg_options(path: Option<&Path>) -> usvg::Options {
    usvg::Options {
        resources_dir: path.and_then(|p| p.parent().map(Path::to_path_buf)),
        ..Default::default()
    }
}

fn svg_root(raw: &[u8]) -> Option<bool> {
    let mut head = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    loop {
        head = head.trim_ascii_start();
        if head.starts_with(b"<svg") {
            return Some(head.get(4).is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/')));
        }
        let next = if head.starts_with(b"<?") {
            find_subslice(head, 2, b"?>")? + 2
        } else if head.starts_with(b"<!--") {
            find_subslice(head, 4, b"-->")? + 3
        } else if head.starts_with(b"<!DOCTYPE") {
            skip_tag(head, 9)?
        } else {
            return Some(false);
        };
        head = &head[next..];
    }
}

pub(crate) fn looks_like_svg(raw: &[u8]) -> bool {
    if !raw.starts_with(&[0x1f, 0x8b]) {
        return svg_root(raw) == Some(true);
    }
    const PROBE: u64 = 256 * 1024;
    let mut head = Vec::new();
    let mut stream = GzDecoder::new(raw).take(PROBE);
    stream.read_to_end(&mut head).is_ok() && svg_root(&head) == Some(true)
}

pub(crate) fn raster_need(w: u32, h: u32) -> u64 {
    (w as u64)
        .saturating_mul(h as u64)
        .saturating_mul(4)
        .clamp(1, runtime_limits().max_alloc)
}

fn estimate_image_peak(w: u32, h: u32, raw_len: usize) -> Option<u64> {
    let px = (w as u64).checked_mul(h as u64)?;
    px.checked_mul(12)?.checked_add(raw_len as u64)
}

pub(crate) const MAX_SVG_DEPTH: usize = 32;

fn collect_raster_images(group: &usvg::Group, depth: usize, out: &mut Vec<(u32, u32, usize, bool)>) -> Option<()> {
    if depth > MAX_SVG_DEPTH {
        return None;
    }
    for node in group.children() {
        collect_node_raster_images(node, depth + 1, out)?;
    }
    Some(())
}

fn collect_node_raster_images(node: &usvg::Node, depth: usize, out: &mut Vec<(u32, u32, usize, bool)>) -> Option<()> {
    if depth > MAX_SVG_DEPTH {
        return None;
    }
    if let usvg::Node::Image(img) = node {
        let w = img.size().width().ceil().max(1.0) as u32;
        let h = img.size().height().ceil().max(1.0) as u32;
        match img.kind() {
            usvg::ImageKind::JPEG(raw) => {
                out.push((w, h, raw.len(), true));
            }
            usvg::ImageKind::PNG(raw)
            | usvg::ImageKind::GIF(raw)
            | usvg::ImageKind::WEBP(raw) => {
                out.push((w, h, raw.len(), false));
            }
            usvg::ImageKind::SVG(tree) => {
                collect_raster_images(tree.root(), depth + 1, out)?;
            }
        }
    }
    if let usvg::Node::Group(g) = node {
        if let Some(clip) = g.clip_path() {
            collect_raster_images(clip.root(), depth + 1, out)?;
            if let Some(sub) = clip.clip_path() {
                collect_raster_images(sub.root(), depth + 1, out)?;
            }
        }
        if let Some(mask) = g.mask() {
            collect_raster_images(mask.root(), depth + 1, out)?;
        }
        collect_raster_images(g, depth + 1, out)?;
    }
    let mut ok = true;
    node.subroots(|sub| {
        if ok
            && collect_raster_images(sub, depth + 1, out).is_none() {
                ok = false;
            }
    });
    if ok { Some(()) } else { None }
}

pub(crate) fn vector_peak_cap() -> u64 {
    runtime_limits().max_alloc.saturating_mul(3) / 4
}

pub(crate) fn vector_peak_estimate(tree: &usvg::Tree, grayscale: bool) -> Option<u64> {
    let mut images = Vec::new();
    collect_raster_images(tree.root(), 0, &mut images)?;
    let mut sum = 0u64;
    for (w, h, raw_len, is_jpeg) in images {
        let est = if is_jpeg && !grayscale {
            u64::try_from(raw_len).ok()?
        } else {
            estimate_image_peak(w, h, raw_len)?
        };
        sum = sum.checked_add(est)?;
    }
    Some(sum)
}

pub(crate) fn max_raster_image_peak(tree: &usvg::Tree) -> Option<u64> {
    let mut images = Vec::new();
    collect_raster_images(tree.root(), 0, &mut images)?;
    let mut max = 0u64;
    for (w, h, raw_len, _) in images {
        let est = estimate_image_peak(w, h, raw_len)?;
        max = max.max(est);
    }
    Some(max)
}

pub(crate) struct ParsedSvg {
    pub retained: u64,
    pub images_valid: bool,
    pub cmyk: CmykSources,
    pub tree: usvg::Tree,
    pub width: u32,
    pub height: u32,
}

impl ParsedSvg {
    pub(crate) fn validate_images(&self) -> Result<()> {
        anyhow::ensure!(self.images_valid, "Missing, invalid, unsupported or oversized SVG image resource");
        Ok(())
    }
}

fn find_subslice(hay: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    hay.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

fn skip_tag(raw: &[u8], mut i: usize) -> Option<usize> {
    let n = raw.len();
    let mut quote: Option<u8> = None;
    while i < n {
        let b = raw[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

fn skip_open_tag(raw: &[u8], from: usize) -> Option<(usize, bool)> {
    let close = skip_tag(raw, from)?;
    let self_closing = close > from + 1 && raw[close - 2] == b'/';
    Some((close, self_closing))
}

fn svg_xml_max_depth(raw: &[u8]) -> Option<usize> {
    let mut depth = 0usize;
    let mut max = 0usize;
    let mut i = 0usize;
    let n = raw.len();
    while i < n {
        if raw[i] != b'<' {
            i += 1;
            continue;
        }
        if i + 1 >= n {
            return None;
        }
        match raw[i + 1] {
            b'?' => {
                let close = find_subslice(raw, i + 2, b"?>")?;
                i = close + 2;
            }
            b'!' => {
                if raw[i..].starts_with(b"<!--") {
                    let close = find_subslice(raw, i + 4, b"-->")?;
                    i = close + 3;
                } else if raw[i..].starts_with(b"<![CDATA[") {
                    let close = find_subslice(raw, i + 9, b"]]>")?;
                    i = close + 3;
                } else {
                    i = skip_tag(raw, i + 2)?;
                }
            }
            b'/' => {
                i = skip_tag(raw, i + 2)?;
                depth = depth.checked_sub(1)?;
            }
            _ => {
                let (close, self_closing) = skip_open_tag(raw, i + 1)?;
                if self_closing {
                    max = max.max(depth.saturating_add(1));
                } else {
                    depth = depth.checked_add(1)?;
                    max = max.max(depth);
                }
                i = close;
            }
        }
    }
    if depth != 0 {
        return None;
    }
    Some(max)
}

const MAX_SVG_DECOMPRESSED: u64 = 256 * 1024 * 1024;

// Parsing already holds the input. Do not wait on another worker with a
// partly decompressed document. Charge both buffers during a reallocation.
#[cfg(test)]
fn with_svg_xml<T>(
    raw: &[u8], budget: &MemBudget, parse: impl FnOnce(&str) -> Result<T>,
) -> Result<T> {
    with_svg_space(raw, &SvgSpace::new(MemPermit { budget, need: 0 }, 0), parse)
}

fn with_svg_space<T>(
    raw: &[u8], space: &SvgSpace<'_>, parse: impl FnOnce(&str) -> Result<T>,
) -> Result<T> {
    let mut charge = SvgBufferCharge { space, bytes: 0 };
    let mut buf = Vec::new();
    let bytes = if raw.starts_with(&[0x1f, 0x8b]) {
        let mut decoder = GzDecoder::new(raw);
        let mut chunk = [0u8; 16 * 1024];
        loop {
            let n = decoder.read(&mut chunk).context("SVG decompression failed")?;
            if n == 0 { break; }
            let next = buf.len() + n;
            anyhow::ensure!(next as u64 <= MAX_SVG_DECOMPRESSED, "SVG decompression limit exceeded");
            if next > charge.bytes {
                let cap = next.next_power_of_two();
                anyhow::ensure!(space.claim(cap as u64, true).is_some(),
                    "SVG decompression exceeds available memory limit");
                let replacement = SvgBufferCharge { space, bytes: cap };
                buf.try_reserve_exact(cap - buf.len()).context("SVG decompression allocation failed")?;
                charge = replacement; // Release the old charge only after the buffer grew.
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        buf.as_slice()
    } else {
        raw
    };
    let depth = svg_xml_max_depth(bytes).context("Malformed SVG markup")?;
    anyhow::ensure!(depth <= MAX_SVG_DEPTH, "SVG nesting too deep (limit {})", MAX_SVG_DEPTH);
    parse(std::str::from_utf8(bytes).context("Invalid SVG encoding")?)
}

fn svg_xml_document(xml: &str) -> anyhow::Result<usvg::roxmltree::Document<'_>> {
    use usvg::roxmltree::{Document, ParsingOptions};
    Document::parse_with_options(xml, ParsingOptions { allow_dtd: true, ..Default::default() })
        .context("Invalid SVG XML")
}

// usvg decodes data URIs before invoking the callback. Validate the encoding
// without allocating a second copy. Nested SVGs cannot load external images.
fn validate_svg_uris(doc: &usvg::roxmltree::Document<'_>, nested: bool) -> anyhow::Result<()> {
    for node in doc.descendants().filter(|n| matches!(n.tag_name().name(), "image" | "feImage")) {
        for attr in node.attributes().filter(|a| a.name() == "href") {
            let href = attr.value().trim();
            if let Ok(url) = data_url::DataUrl::process(href) {
                anyhow::ensure!(url.decode(|_| Ok::<_, ()>(())).is_ok(), "Invalid SVG image data URI");
            } else {
                anyhow::ensure!(!nested || href.starts_with('#'), "External image in nested SVG");
            }
        }
    }
    Ok(())
}

fn parse_svg_structure(raw: &[u8], path: Option<&Path>) -> anyhow::Result<ParsedSvg> {
    let permit = MemPermit { budget: mem_budget(), need: 0 };
    parse_svg_charged(raw, path, permit, 0).map(|(svg, _)| svg)
}

pub(crate) fn parse_svg_charged(
    raw: &[u8], path: Option<&Path>, permit: MemPermit<'static>, input: u64,
) -> Result<(ParsedSvg, MemPermit<'static>)> {
    let images = SvgImages { space: SvgSpace::new(permit, input), ..Default::default() };
    let tree = with_svg_space(raw, &images.space, |xml| {
        let doc = svg_xml_document(xml)?;
        validate_svg_uris(&doc, false)?;
        usvg::Tree::from_xmltree(&doc, &svg_options(path), &svg_resolvers(&images))
            .map_err(|_| anyhow::anyhow!("SVG parse failed"))
    });
    let (permit, live) = images.space.finish()?;
    let tree = tree?;
    let size = tree.size();
    if size.width() <= 0.0 || size.height() <= 0.0 {
        anyhow::bail!("SVG has invalid size");
    }
    if let Some(name) = path.and_then(Path::file_name) {
        if svg_needs_substitute(tree.root(), 0) {
            eprintln!("  {} — {}", name.to_string_lossy(), crate::msg().note_svg_font);
        }
    }
    Ok((ParsedSvg {
        retained: live.saturating_sub(input),
        images_valid: !images.failed.load(std::sync::atomic::Ordering::Relaxed),
        cmyk: images.cmyk.into_inner().map_err(|_| anyhow::anyhow!("SVG image mapping failed"))?,
        tree,
        width: size.width().ceil() as u32,
        height: size.height().ceil() as u32,
    }, permit))
}

/// Tests inspect the intermediate syntax tree even for rejected documents.
#[cfg(test)]
pub(crate) fn parse_svg(raw: &[u8], path: Option<&Path>) -> anyhow::Result<ParsedSvg> {
    parse_svg_structure(raw, path)
}

/// A structural parse alone is insufficient for raster or vector export.
/// Apply the same image validation to probing, single files, batches and animations.
pub(crate) fn parse_svg_for_render(raw: &[u8], path: Option<&Path>) -> anyhow::Result<ParsedSvg> {
    let svg = parse_svg_structure(raw, path)?;
    svg.validate_images()?;
    Ok(svg)
}

// Only for scheduling workers. On a fixed viewport we need no image
// decoding or external I/O. The actual conversion still validates the tree.
pub(crate) fn scheduling_svg_dims(raw: &[u8]) -> Option<(u32, u32)> {
    fn side(value: &str) -> Option<u32> {
        let value = value.trim();
        let n = value.strip_suffix("px").unwrap_or(value).parse::<f32>().ok()?;
        (n.is_finite() && n > 0.0).then_some(n.ceil() as u32)
    }
    let fixed = || {
        if svg_xml_max_depth(raw)? > MAX_SVG_DEPTH { return None; }
        let doc = svg_xml_document(std::str::from_utf8(raw).ok()?).ok()?;
        let root = doc.root_element();
        Some((side(root.attribute("width")?)?, side(root.attribute("height")?)?))
    };
    guard_decoder(fixed).or_else(|| probe_dims(raw))
}

pub(crate) fn probe_svg_dims(raw: &[u8]) -> Option<(u32, u32)> {
    parse_svg_for_render(raw, None).ok().map(|s| (s.width, s.height))
}

pub fn decode_svg(
    tree: &usvg::Tree,
    target_w: u32,
    target_h: u32,
) -> Result<image::DynamicImage, String> {
    let size = tree.size();
    let src_w = size.width();
    let src_h = size.height();
    if src_w <= 0.0 || src_h <= 0.0 {
        return Err("SVG has invalid size".to_string());
    }

    let tw = target_w.max(1);
    let th = target_h.max(1);
    let worst = (tw as u64).saturating_mul(th as u64).saturating_mul(4);
    if worst > runtime_limits().max_alloc {
        return Err("SVG target size too large".to_string());
    }
    if let Some(peak) = max_raster_image_peak(tree) {
        if peak > vector_peak_cap() {
            return Err(format!("embedded SVG image too large: {} bytes peak", peak));
        }
    } else {
        return Err("embedded SVG image size overflow".to_string());
    }
    let mut pixmap = tiny_skia::Pixmap::new(tw, th)
        .ok_or_else(|| "SVG target size too large".to_string())?;
    let transform = tiny_skia::Transform::from_scale(tw as f32 / src_w, th as f32 / src_h);
    resvg::render(tree, transform, &mut pixmap.as_mut());

    unpremultiply_rgba(pixmap.data_mut());
    let rgba = pixmap.data().to_vec();
    let img = image::RgbaImage::from_raw(tw, th, rgba)
        .ok_or_else(|| "failed to build SVG raster buffer".to_string())?;

    Ok(image::DynamicImage::ImageRgba8(img))
}

#[allow(clippy::manual_checked_ops)]
pub(crate) fn unpremultiply_rgba(buf: &mut [u8]) {
    for px in buf.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else {
            for p in px.iter_mut().take(3) {
                let v = *p as u32;
                *p = ((v * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

// ── HEIF helpers (libheif-rs 2.7 + image feature) ─────────────

/// Brands a `ftyp` box declares: the major brand plus the compatible ones (ISO/IEC 14496-12). A box
/// size of 0 means "extends to the end of the file" — MP4 muxers do write that, so it is honoured
/// instead of swallowing the brand list. A truncated box (a declared size larger than the buffer)
/// yields None instead of a panic, and `as_chunks` ignores a trailing partial brand. `min_len` is
/// the shortest header still trusted: 12 for AVIF, 13 for HEIF — see the predicates.
fn ftyp_brands(raw: &[u8], min_len: usize) -> Option<Vec<[u8; 4]>> {
    if raw.len() < min_len || &raw[4..8] != b"ftyp" {
        return None;
    }
    let declared = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]);
    let size = if declared == 0 { raw.len() } else { declared as usize };
    // The major brand needs 12 bytes; a real box is >= 16, but a size-0 box in a short buffer (and a
    // synthetic header in a test) may stop right after the major brand. A too-small or truncated box
    // yields None, so the brand list is never read out of bounds.
    if size < 12 || size > raw.len() {
        return None;
    }
    let mut out = Vec::with_capacity((size.saturating_sub(16)) / 4 + 1);
    out.push([raw[8], raw[9], raw[10], raw[11]]);
    if size > 16 {
        for c in raw[16..size].as_chunks::<4>().0 {
            out.push(*c);
        }
    }
    Some(out)
}

/// True when the file declares one of `wanted` as its major brand or anywhere in the compatible list.
fn has_brand(raw: &[u8], wanted: &[[u8; 4]], min_len: usize) -> bool {
    ftyp_brands(raw, min_len).is_some_and(|brands| brands.iter().any(|b| wanted.contains(b)))
}

/// True when any declared brand starts with one of `prefixes` (`hei`/`hev` families).
fn has_brand_prefix(raw: &[u8], prefixes: &[[u8; 3]], min_len: usize) -> bool {
    ftyp_brands(raw, min_len).is_some_and(|brands| {
        brands.iter().any(|b| prefixes.iter().any(|p| b[..3] == *p))
    })
}

/// HEIF needs 13 bytes. This is not derived from a principle: it is the contract the existing test
/// `avif_keeps_its_own_decoder` asserts (`a 12-byte header must be refused`), and it is kept on
/// purpose — a short header carries only the major brand, so we simply do not claim it. Changing it
/// without a symptom is not wanted.
pub(crate) fn is_heif(buf: &[u8]) -> bool {
    has_brand(buf, &[*b"mif1", *b"msf1"], 13) || has_brand_prefix(buf, &[*b"hei", *b"hev"], 13)
}

fn heif_exif(raw: &[u8]) -> Option<Vec<u8>> {
    use libheif_rs::HeifContext;
    let ctx = HeifContext::read_from_bytes(raw).ok()?;
    let handle = ctx.primary_image_handle().ok()?;
    for meta in handle.all_metadata() {
        if meta.item_type.to_string() == "Exif" {
            let payload = &meta.raw_data;
            for i in 0..16.min(payload.len().saturating_sub(4)) {
                let s = &payload[i..i + 4];
                if s == b"II*\0" || s == b"MM\0*" {
                    return Some(payload[i..].to_vec());
                }
            }
        }
    }
    None
}

fn pack_heif_rows(data: &[u8], stride: usize, row_size: usize, height: usize) -> Result<Vec<u8>> {
    let expected = row_size.checked_mul(height).context(msg().err_heif_plane)?;
    anyhow::ensure!(stride > 0 && stride >= row_size && expected <= data.len(), "{}", msg().err_heif_plane);
    let mut packed = Vec::new();
    packed.try_reserve_exact(expected).context(msg().err_heif_plane)?;
    for row in data.chunks(stride).take(height) {
        if row.len() < row_size {
            anyhow::bail!("{}", msg().err_heif_plane);
        }
        packed.extend_from_slice(&row[..row_size]);
    }
    if packed.len() != expected {
        anyhow::bail!("{}", msg().err_heif_plane);
    }
    Ok(packed)
}

fn bmff_sides_allowed(w: u32, h: u32) -> bool {
    (1..=32768).contains(&w) && (1..=32768).contains(&h)
}

fn check_bmff_size(width: u32, height: u32, limit: u64) -> Result<()> {
    let need = u64::from(width).saturating_mul(u64::from(height)).saturating_mul(4);
    anyhow::ensure!(bmff_sides_allowed(width, height),
        "AVIF/HEIF · {width}×{height} · 1…32768 px");
    if need > limit { return Err(crate::mem_too_large_err(need, limit)); }
    Ok(())
}

fn decode_heif_manual(buf: &[u8], _path: Option<&Path>) -> Result<image::DynamicImage> {
    use libheif_rs::{HeifContext, LibHeif, ColorSpace, RgbChroma};

    let libheif = LibHeif::new();
    let ctx = HeifContext::read_from_bytes(buf).context(msg().err_heif_read)?;
    let handle = ctx.primary_image_handle().context(msg().err_heif_primary)?;

    check_bmff_size(handle.width(), handle.height(), max_alloc())?;
    let has_alpha = handle.has_alpha_channel();
    let color_space = if has_alpha {
        ColorSpace::Rgb(RgbChroma::Rgba)
    } else {
        ColorSpace::Rgb(RgbChroma::Rgb)
    };

    let heif_img = libheif
        .decode(&handle, color_space, None)
        .context(msg().err_heif_decode)?;

    let planes = heif_img.planes();
    let plane = planes.interleaved.context(msg().err_heif_plane)?;

    let width = plane.width;
    let height = plane.height;
    let stride = plane.stride;
    check_bmff_size(width, height, max_alloc())?;
    let bpp = (plane.storage_bits_per_pixel / 8) as usize;
    anyhow::ensure!(bpp == if has_alpha { 4 } else { 3 }, "{}", msg().err_heif_plane);
    let row_size = width as usize * bpp;

    if stride == 0 || stride < row_size {
        anyhow::bail!("{}", msg().err_heif_plane);
    }

    let packed = pack_heif_rows(plane.data, stride, row_size, height as usize)?;

    let img = match (has_alpha, bpp) {
        (false, 3) => image::RgbImage::from_raw(width, height, packed).map(image::DynamicImage::ImageRgb8),
        (true, 4) => image::RgbaImage::from_raw(width, height, packed).map(image::DynamicImage::ImageRgba8),
        _ => anyhow::bail!("{}", msg().err_heif_decode),
    };

    img.context(msg().err_heif_decode)
}

// ── AVIF helpers (libavif-sys) ────────────────────────────────

// libavif borrows the input until the decoder is destroyed.
struct AvifDecoderGuard<'a>(*mut avifDecoder, std::marker::PhantomData<&'a [u8]>);

impl Drop for AvifDecoderGuard<'_> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { avifDecoderDestroy(self.0) };
        }
    }
}

pub(crate) fn is_avif(buf: &[u8]) -> bool {
    // 12 is the old contract too (`is_avif` accepted a 12-byte header before the brand scan was
    // added), and it is enough for a major brand; the compatible list needs 16 bytes anyway.
    has_brand(buf, &[*b"avif", *b"avis", *b"av01"], 12)
}

fn parse_avif(buf: &[u8]) -> Option<AvifDecoderGuard<'_>> {
    unsafe {
        let ptr = avifDecoderCreate();
        if ptr.is_null() { return None; }
        let decoder = AvifDecoderGuard(ptr, std::marker::PhantomData);
        if avifDecoderSetIOMemory(ptr, buf.as_ptr(), buf.len()) != avifResult_AVIF_RESULT_OK
            || avifDecoderParse(ptr) != avifResult_AVIF_RESULT_OK
            || (*ptr).image.is_null() {
            return None;
        }
        Some(decoder)
    }
}

pub(crate) fn probe_avif_dims(buf: &[u8]) -> Option<(u32, u32)> {
    let decoder = parse_avif(buf)?;
    unsafe {
        let image = (*decoder.0).image;
        let (w, h) = ((*image).width, (*image).height);
        if w == 0 || h == 0 {
            return None;
        }
        let has_irot = ((*image).transformFlags & avifTransformFlag_AVIF_TRANSFORM_IROT as u32) != 0;
        let has_imir = ((*image).transformFlags & avifTransformFlag_AVIF_TRANSFORM_IMIR as u32) != 0;
        let swaps_axes = if has_irot || has_imir {
            has_irot && matches!((*image).irot.angle & 3, 1 | 3)
        } else if (*image).exif.size > 0 && !(*image).exif.data.is_null() {
            let exif_slice = std::slice::from_raw_parts((*image).exif.data, (*image).exif.size);
            avif_exif_orientation(exif_slice).is_some_and(orientation_swaps_axes)
        } else {
            false
        };
        Some(if swaps_axes { (h, w) } else { (w, h) })
    }
}

fn orientation_swaps_axes(orient: image::metadata::Orientation) -> bool {
    matches!(
        orient,
        image::metadata::Orientation::Rotate90
            | image::metadata::Orientation::Rotate270
            | image::metadata::Orientation::Rotate90FlipH
            | image::metadata::Orientation::Rotate270FlipH
    )
}

fn avif_exif_orientation(exif_raw: &[u8]) -> Option<image::metadata::Orientation> {
    image::metadata::Orientation::from_exif_chunk(tiff_header_slice(exif_raw))
}

/// Maps ISO/IEC 23008-12 `irot` (`angle * 90°` anti-clockwise) followed by `imir`
/// (`axis 0` = vertical flip, `axis 1` = horizontal flip) onto a single `Orientation`
/// so `DynamicImage::apply_orientation` performs flips and 180° rotations in-place and
/// 90°/270° + mirror combinations in at most one buffer allocation.
fn avif_container_orientation(
    has_irot: bool,
    irot_angle: u8,
    has_imir: bool,
    imir_axis: u8,
) -> image::metadata::Orientation {
    use image::metadata::Orientation;
    let rot = if has_irot { irot_angle & 3 } else { 0 };
    let mirror = if has_imir && imir_axis <= 1 {
        Some(imir_axis)
    } else {
        None
    };
    match (rot, mirror) {
        (0, None) => Orientation::NoTransforms,
        (1, None) => Orientation::Rotate270,
        (2, None) => Orientation::Rotate180,
        (3, None) => Orientation::Rotate90,
        (0, Some(0)) => Orientation::FlipVertical,
        (1, Some(0)) => Orientation::Rotate90FlipH,
        (2, Some(0)) => Orientation::FlipHorizontal,
        (3, Some(0)) => Orientation::Rotate270FlipH,
        (0, Some(1)) => Orientation::FlipHorizontal,
        (1, Some(1)) => Orientation::Rotate270FlipH,
        (2, Some(1)) => Orientation::FlipVertical,
        (3, Some(1)) => Orientation::Rotate90FlipH,
        _ => unreachable!(),
    }
}

/// Applies ISO/IEC 23008-12 `irot`/`imir` transforms (which libavif surfaces in `transformFlags`
/// without mutating pixel buffers) or, when neither container transform is present, falls back to
/// the EXIF Orientation tag in the decoded Exif item.
fn apply_avif_orientation(
    mut img: image::DynamicImage,
    transform_flags: u32,
    irot_angle: u8,
    imir_axis: u8,
    exif_raw: Option<&[u8]>,
) -> image::DynamicImage {
    let has_irot = (transform_flags & avifTransformFlag_AVIF_TRANSFORM_IROT as u32) != 0;
    let has_imir = (transform_flags & avifTransformFlag_AVIF_TRANSFORM_IMIR as u32) != 0;
    let orient = if has_irot || has_imir {
        Some(avif_container_orientation(has_irot, irot_angle, has_imir, imir_axis))
    } else {
        exif_raw.and_then(avif_exif_orientation)
    };
    if let Some(orient) = orient {
        img.apply_orientation(orient);
    }
    img
}

fn tiff_header_offset(blob: &[u8]) -> usize {
    for i in 0..64.min(blob.len().saturating_sub(4)) {
        let s = &blob[i..i + 4];
        if s == b"II*\0" || s == b"MM\0*" {
            return i;
        }
    }
    0
}

pub(crate) fn tiff_header_slice(blob: &[u8]) -> &[u8] {
    &blob[tiff_header_offset(blob)..]
}

/// An Exif payload can carry a leading field before the TIFF header: HEIF/AVIF items hold a 4-byte
/// offset there (ISO/IEC 23008-12 Annex A — and writers differ: libavif hands us an already-trimmed
/// payload, while items written by other tools arrive with the offset intact), and APP1-style blobs
/// start with `Exif\0\0`. `normalize_exif` expects the TIFF header first, so drop whatever precedes
/// it. The window is 64 bytes because the spec-conformant offset is 0 (TIFF at byte 4) while
/// non-conformant writers put it further along — `exiftool` reads such files, so we do too. Do not
/// "simplify" this to a fixed `blob[4..]` (breaks offset != 4) or to a plain `blob` (breaks every
/// trimmed payload): a false TIFF-magic found in a foreign blob is harmless anyway, because
/// `normalize_exif` validates the structure and returns None for anything that is not real EXIF.
/// `heif_exif` applies the same rule.
#[cfg(test)]
pub(crate) fn trim_to_tiff_header(mut blob: Vec<u8>) -> Vec<u8> {
    let off = tiff_header_offset(&blob);
    if off > 0 {
        blob.drain(..off);
    }
    blob
}

#[allow(clippy::type_complexity)]
pub(crate) fn decode_avif(
    buf: &[u8],
    keep_exif: bool,
) -> Result<(image::DynamicImage, Option<Vec<u8>>, Option<Vec<u8>>)> {
    unsafe {
        let decoder = parse_avif(buf)
            .with_context(|| msg().err_avif_decode.replacen("{}", "AVIF header", 1))?;
        let header = (*decoder.0).image;
        check_bmff_size((*header).width, (*header).height, max_alloc())?;
        // NextImage retains ownership in the decoder. Re-read the pointer
        // after decoding and never separately destroy the borrowed image.
        let res = avifDecoderNextImage(decoder.0);
        let image = (*decoder.0).image;
        if res != avifResult_AVIF_RESULT_OK || image.is_null() {
            anyhow::bail!("{}", msg().err_avif_decode.replacen("{}", &format!("avifDecoderNextImage: {res}"), 1));
        }
        check_bmff_size((*image).width, (*image).height, max_alloc())?;

        let icc = if (*image).icc.size > 0 && !(*image).icc.data.is_null() {
            Some(std::slice::from_raw_parts((*image).icc.data, (*image).icc.size).to_vec())
        } else {
            None
        };

        let exif_slice = if (*image).exif.size > 0 && !(*image).exif.data.is_null() {
            Some(std::slice::from_raw_parts((*image).exif.data, (*image).exif.size))
        } else {
            None
        };
        let exif = if keep_exif {
            exif_slice.map(|s| tiff_header_slice(s).to_vec())
        } else {
            None
        };

        let w = (*image).width;
        let h = (*image).height;
        let has_alpha = !(*image).alphaPlane.is_null();
        let channels: u32 = if has_alpha { 4 } else { 3 };
        let row_bytes = w
            .checked_mul(channels)
            .ok_or_else(|| anyhow::anyhow!("{}", msg().err_avif_decode.replacen("{}", "rowBytes overflow", 1)))?;
        let size = (w as usize)
            .checked_mul(h as usize)
            .and_then(|px| px.checked_mul(channels as usize))
            .ok_or_else(|| anyhow::anyhow!("{}", msg().err_avif_decode.replacen("{}", "buffer size overflow", 1)))?;
        if (size as u64) > runtime_limits().max_alloc {
            anyhow::bail!("{}", msg().err_avif_decode.replacen("{}", "image exceeds memory limit", 1));
        }

        let mut rgb = std::mem::zeroed::<avifRGBImage>();
        avifRGBImageSetDefaults(&mut rgb, image);
        rgb.depth = 8;
        rgb.format = if has_alpha {
            avifRGBFormat_AVIF_RGB_FORMAT_RGBA
        } else {
            avifRGBFormat_AVIF_RGB_FORMAT_RGB
        };
        rgb.rowBytes = row_bytes;

        let mut pixels = vec![0u8; size];
        rgb.pixels = pixels.as_mut_ptr();

        let res = avifImageYUVToRGB(image, &mut rgb);
        if res != avifResult_AVIF_RESULT_OK {
            anyhow::bail!("{}", msg().err_avif_decode.replacen("{}", &format!("avifImageYUVToRGB: {}", res), 1));
        }

        let img = if has_alpha {
            image::RgbaImage::from_raw(w, h, pixels)
                .map(image::DynamicImage::ImageRgba8)
                .context(msg().err_avif_decode)?
        } else {
            image::RgbImage::from_raw(w, h, pixels)
                .map(image::DynamicImage::ImageRgb8)
                .context(msg().err_avif_decode)?
        };
        let img = apply_avif_orientation(
            img,
            (*image).transformFlags,
            (*image).irot.angle,
            (*image).imir.axis,
            exif_slice,
        );
        Ok((img, icc, exif))
    }
}

// ── RAW helpers ───────────────────────────────────────────────

const TIFF_MAX_IFDS: usize = 32;
const TIFF_MAX_ENTRIES_PER_IFD: usize = 512;
const TIFF_MAX_SUBIFDS_PER_TAG: usize = 16;

fn tiff_endian(raw: &[u8]) -> Option<bool> {
    if raw.len() < 8 {
        return None;
    }
    if raw.starts_with(b"II*\0") {
        Some(true)
    } else if raw.starts_with(b"MM\0*") {
        Some(false)
    } else {
        None
    }
}

/// Traverses IFD0, any `SubIFDs` (tag `0x014A`), and chained next-IFD offsets
/// with strict visit/entry bounds and cycle protection.
fn tiff_walk_ifds(raw: &[u8], mut visit_ifd: impl FnMut(usize, usize, bool) -> bool) {
    let Some(little) = tiff_endian(raw) else {
        return;
    };
    let Some(ifd0) = read32(raw, 4, little).map(|v| v as usize) else {
        return;
    };
    let mut queue = vec![ifd0];
    let mut visited: Vec<usize> = Vec::with_capacity(8);

    while let Some(ifd_off) = queue.pop() {
        if visited.len() >= TIFF_MAX_IFDS {
            break;
        }
        if ifd_off == 0 || ifd_off >= raw.len() || visited.contains(&ifd_off) {
            continue;
        }
        let Some(raw_n) = read16(raw, ifd_off, little).map(|v| v as usize) else {
            continue;
        };
        visited.push(ifd_off);
        let n = raw_n.min(TIFF_MAX_ENTRIES_PER_IFD);

        if visit_ifd(ifd_off, n, little) {
            return;
        }

        for i in 0..n {
            let Some(e) = ifd_off.checked_add(2).and_then(|o| o.checked_add(i * 12)) else {
                break;
            };
            if e.saturating_add(12) > raw.len() {
                break;
            }
            let Some(tag) = read16(raw, e, little) else {
                break;
            };
            if tag == 0x014A {
                let Some(typ) = read16(raw, e + 2, little) else {
                    continue;
                };
                let Some(cnt) = read32(raw, e + 4, little) else {
                    continue;
                };
                if !matches!(typ, 4 | 13) || cnt == 0 {
                    continue;
                }
                if cnt == 1 {
                    if let Some(sub) = read32(raw, e + 8, little) {
                        queue.push(sub as usize);
                    }
                } else if let Some(arr_off) = read32(raw, e + 8, little).map(|v| v as usize) {
                    let count = (cnt as usize).min(TIFF_MAX_SUBIFDS_PER_TAG);
                    for j in 0..count {
                        if let Some(sub) = arr_off
                            .checked_add(j * 4)
                            .and_then(|o| read32(raw, o, little))
                        {
                            queue.push(sub as usize);
                        } else {
                            break;
                        }
                    }
                }
            }
        }

        if let Some(next_off) = ifd_off
            .checked_add(2)
            .and_then(|o| o.checked_add(raw_n.saturating_mul(12)))
            .and_then(|o| read32(raw, o, little))
        {
            if next_off != 0 {
                queue.push(next_off as usize);
            }
        }
    }
}

fn tiff_max_ifd_dims(raw: &[u8]) -> Option<(u32, u32)> {
    let mut best: Option<(u32, u32)> = None;
    tiff_walk_ifds(raw, |ifd_off, n, little| {
        let mut w = None;
        let mut h = None;
        for i in 0..n {
            let Some(e) = ifd_off.checked_add(2).and_then(|o| o.checked_add(i * 12)) else {
                break;
            };
            if e.saturating_add(12) > raw.len() {
                break;
            }
            let Some(tag) = read16(raw, e, little) else {
                break;
            };
            if tag != 0x0100 && tag != 0x0101 {
                continue;
            }
            if let Some(v) = tiff_scalar(&raw[e..e+12], little) {
                if tag == 0x0100 {
                    w = Some(v);
                } else {
                    h = Some(v);
                }
            }
        }
        if let (Some(w), Some(h)) = (w, h) {
            if w > 0 && h > 0 {
                let area = (w as u64).saturating_mul(h as u64);
                let better = match best {
                    Some((bw, bh)) => area > (bw as u64).saturating_mul(bh as u64),
                    None => true,
                };
                if better {
                    best = Some((w, h));
                }
            }
        }
        false
    });
    best
}

/// Inspects IFD0 and its `SubIFDs` (`0x014A`) / chained IFDs of a TIFF container for
/// explicit RAW camera tags (`DNGVersion` 0xC612, `CFARepeatPatternDim` 0x828D, `CFAPattern` 0x828E).
pub(crate) fn tiff_has_raw_tags(raw: &[u8]) -> bool {
    let mut found = false;
    tiff_walk_ifds(raw, |ifd_off, n, little| {
        for i in 0..n {
            let Some(e) = ifd_off.checked_add(2).and_then(|o| o.checked_add(i * 12)) else {
                break;
            };
            if e.saturating_add(12) > raw.len() {
                break;
            }
            let Some(tag) = read16(raw, e, little) else {
                break;
            };
            if matches!(tag, 0xC612 | 0x828D | 0x828E) {
                found = true;
                return true;
            }
        }
        false
    });
    found
}

pub(crate) fn is_raw_bytes(raw: &[u8]) -> bool {
    if raw.len() >= 4 && (&raw[0..4] == b"II*\0" || &raw[0..4] == b"MM\0*") {
        return true;
    }
    if raw.len() >= 12 && &raw[4..12] == b"ftypcrx " { return true; }
    if raw.len() >= 15 && &raw[0..15] == b"FUJIFILMCCD-RAW" { return true; }
    if raw.len() >= 4 && (&raw[0..4] == b"IIRO" || &raw[0..4] == b"MMOR") { return true; }
    if raw.len() >= 4 && &raw[0..4] == b"FOVb" { return true; }
    if raw.len() >= 4 && &raw[0..4] == b"\0MRM" { return true; }
    if raw.len() >= 4 && (&raw[0..4] == b"IIII" || &raw[0..4] == b"MMMM") { return true; }
    if raw.len() >= 4 && &raw[0..4] == b"ARRI" { return true; }
    if raw.len() >= 14 && &raw[0..14] == b"II\x1A\0\0\0HEAPCCDR" { return true; }
    if raw.len() >= 4 && &raw[0..4] == b"IIU\0" { return true; }
    false
}

// Only trust a renamed TIFF as an ordinary image when IFD0 is the sole
// image. A reduced-resolution preview is not a successful RAW development.
fn standalone_tiff(raw: &[u8]) -> bool {
    let Some(le) = tiff_endian(raw) else { return false };
    let Some(offset) = read32(raw, 4, le) else { return false };
    let Some(ifd) = raw.get(offset as usize..) else { return false };
    let Some(count) = read16(ifd, 0, le) else { return false };
    let end = 2 + usize::from(count) * 12;
    if count == 0 || read32(ifd, end, le) != Some(0) { return false; }
    for tag in ifd[2..end].as_chunks::<12>().0 {
        match read16(tag, 0, le) {
            Some(0x014a) => return false, // SubIFDs
            Some(0x00fe) if !tiff_scalar(tag, le).is_some_and(|n| n & 1 == 0) => return false,
            Some(0x00ff) if matches!(tiff_scalar(tag, le), None | Some(2)) => return false,
            Some(0x0106) if matches!(tiff_scalar(tag, le), None | Some(32803 | 34892)) => return false,
            _ => {}
        }
    }
    true
}

fn camera_tiff(raw: &[u8]) -> bool {
    raw.get(8..10) == Some(b"CR")
        || matches!(raw.get(8..12), Some(b"IIII" | b"MMMM"))
        || tiff_has_raw_tags(raw)
}

// Only count full developments, after the outer file-memory admission.
// Header probes and files waiting for a permit must not reduce parallelism.
static ACTIVE_LIBRAW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn raw_workers(cpus: usize, active: usize) -> usize {
    (cpus / active.max(1)).clamp(1, 8)
}

// X-Trans stripes read a separate source. Revisit their share of the same
// pool between waves, after other files may have finished developing.
fn raw_wave_width(cpus: usize, active: usize, remaining: usize) -> usize {
    raw_workers(cpus, active).min(remaining)
}

fn reserve_raw_buffers(
    buffers: &mut Vec<Vec<u64>>,
    lanes: usize,
    stride: usize,
    permit: &mut MemPermit<'_>,
) {
    let cost = (stride * 8) as u64;
    while buffers.len() < lanes {
        // Never wait while holding the image or other scratch buffers.
        if !permit.budget.try_acquire(cost) { break; }
        let mut buf = Vec::<u64>::new();
        if buf.try_reserve_exact(stride).is_err() {
            permit.budget.release(cost);
            break;
        }
        permit.need += cost;
        buf.resize(stride, 0);
        buffers.push(buf);
    }
}

// All buffers belong to this invocation. Stages run synchronously. AHD
// alternates even/odd rows and columns to keep read halos disjoint.
// X-Trans reads a separate source, so adjacent stripes can run together.
#[no_mangle]
extern "C" fn sm_raw_parallel(
    ctx: *mut std::ffi::c_void, bytes: usize, nx: usize, ny: usize, step: usize,
    tile: extern "C" fn(*mut std::ffi::c_void, *mut std::ffi::c_void, usize, usize),
) -> i32 {
    use rayon::prelude::*;
    // Only the two layouts defined by sm_parallel_tiles are safe. Its
    // C++ adapter narrows coordinates to int. Return 0 for serial fallback.
    if ctx.is_null() || bytes == 0 || bytes > isize::MAX as usize
        || !(step == 2 || (step == 1 && ny == 1))
        || !(1..=i32::MAX as usize).contains(&nx) || !(1..=i32::MAX as usize).contains(&ny)
        || nx.checked_mul(ny).is_none() { return 0; }
    let budget = mem_budget();
    let cpus = rayon::current_num_threads();
    let tiles = nx.div_ceil(step).saturating_mul(ny.div_ceil(step));
    let active = || ACTIVE_LIBRAW.load(std::sync::atomic::Ordering::Relaxed);
    let lanes = raw_wave_width(cpus, active(), tiles);
    // With a busy pool, a single X-Trans stripe can start now and grow later.
    if lanes < 2 && (step != 1 || cpus < 2 || tiles < 2) { return 0; }
    let stride = bytes.div_ceil(8);
    let cost = (stride * 8) as u64;
    let mut permit = MemPermit { budget, need: 0 };
    let mut buffers = Vec::with_capacity(lanes);
    reserve_raw_buffers(&mut buffers, lanes, stride, &mut permit);
    if buffers.len() < lanes.min(2) { return 0; }
    let addr = ctx as usize;
    for dy in 0..step.min(ny) {
        for dx in 0..step.min(nx) {
            let cols = (nx - dx).div_ceil(step);
            let count = cols * (ny - dy).div_ceil(step);
            let mut first = 0;
            while first < count {
                // A new consumer may have appeared since the previous wave.
                if buffers.len() > 1 && !budget.room_for(cost) {
                    buffers.truncate(1);
                    permit.shrink_to(cost);
                } else if step == 1 && first > 0 {
                    let wanted = raw_wave_width(cpus, active(), count - first);
                    if wanted < buffers.len() {
                        buffers.truncate(wanted);
                        permit.shrink_to(cost * wanted as u64);
                    } else {
                        reserve_raw_buffers(&mut buffers, wanted, stride, &mut permit);
                    }
                }
                let n = buffers.len().min(count - first);
                buffers[..n].par_iter_mut().enumerate().for_each(|(i, buf)| {
                    let j = first + i;
                    tile(addr as *mut _, buf.as_mut_ptr().cast(),
                         dx + step * (j % cols), dy + step * (j / cols));
                });
                first += n;
            }
        }
    }
    1
}

type RawPixels = Vec<u16>;

extern "C" {
    fn sm_libraw(
        data: *const u8, len: usize, limit: u64, pipeline_orientation: i32,
        width: *mut u32, height: *mut u32,
        reserve: extern "C" fn(*mut std::ffi::c_void, usize) -> *mut u16,
        dest: *mut std::ffi::c_void,
    ) -> i32;
}

extern "C" fn allocate_raw(dest: *mut std::ffi::c_void, count: usize) -> *mut u16 {
    // The synchronous C++ call borrows this vector exclusively, once.
    let data = unsafe { &mut *dest.cast::<RawPixels>() };
    if count > 125_000_000 * 3 || count as u64 > max_alloc() / 2 || data.try_reserve_exact(count).is_err() {
        return std::ptr::null_mut();
    }
    data.resize(count, 0);
    data.as_mut_ptr()
}

fn libraw(raw: &[u8], pixels: Option<&mut RawPixels>) -> Result<(u32, u32), i32> {
    let (mut w, mut h) = (0, 0);
    let dest: *mut std::ffi::c_void = pixels.map_or(std::ptr::null_mut(), |p| (p as *mut RawPixels).cast());
    let orient = matches!(crate::exif_orientation(raw), Some(2..=8));
    if !dest.is_null() {
        ACTIVE_LIBRAW.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    // Nothing escapes this call. The native bridge bounds sizes, catches
    // exceptions and writes RGB16 only into the supplied buffer.
    let rc = unsafe {
        sm_libraw(raw.as_ptr(), raw.len(), max_alloc(), i32::from(orient),
                  &mut w, &mut h, allocate_raw, dest)
    };
    if !dest.is_null() {
        ACTIVE_LIBRAW.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
    if rc == 0 { Ok((w, h)) } else { Err(rc) }
}

fn can_try_rawler(raw: &[u8], rc: i32) -> bool {
    // LibRaw_errors in vendor/libraw/libraw/libraw_const.h. Never retry a
    // resource limit, or send X3F to Rawler's memory-intensive TIFF probe.
    const OUT_OF_MEMORY: i32 = -100007;
    const TOO_BIG: i32 = -100012;
    const POOL_OVERFLOW: i32 = -100013;
    !raw.starts_with(b"FOVb") && !matches!(rc, 0 | OUT_OF_MEMORY | TOO_BIG | POOL_OVERFLOW)
}

fn develop_camera(raw: &[u8], profile: bool) -> Result<image::DynamicImage> {
    let mut pixels = Vec::new();
    let (img, engine) = match libraw(raw, Some(&mut pixels)) {
        Ok((w, h)) => {
            let rgb = image::ImageBuffer::from_raw(w, h, pixels).context(msg().err_raw_build)?;
            (image::DynamicImage::ImageRgb16(rgb), "LibRaw")
        }
        Err(rc) => {
            drop(pixels);
            anyhow::ensure!(can_try_rawler(raw, rc), "{} · LibRaw ({rc})", msg().err_raw_decode);
            let img = crate::run_safely(|| decode_raw_bytes(raw))
                .with_context(|| format!("{} · LibRaw ({rc}) / Rawler", msg().err_raw_decode))?;
            (img, "Rawler")
        }
    };
    if profile {
        eprintln!("  RAW · {engine} · {}×{}", img.width(), img.height());
    }
    Ok(img)
}

fn decode_raw_bytes(raw: &[u8]) -> Result<image::DynamicImage> {
    // A TIFF preview probe may have succeeded even when LibRaw cannot
    // develop the sensor image. Check the fallback decoder's own header.
    let expected = probe_rawler(raw).context("RAW dimensions unavailable or exceed memory limit")?;
    let source = rawler::rawsource::RawSource::new_from_slice(raw);
    let rawimage = rawler::decode(&source, &rawler::decoders::RawDecodeParams::default())
        .context(msg().err_raw_decode)?;
    anyhow::ensure!(
        rawler_dims(rawimage.width, rawimage.height, rawimage.cpp, max_alloc()) == Some(expected),
        "RAW size differs from header or exceeds memory limit"
    );
    develop_raw(rawimage)
}

fn develop_raw(rawimage: rawler::RawImage) -> Result<image::DynamicImage> {
    let intermediate = rawler::imgop::develop::RawDevelop::default()
        .develop_intermediate(&rawimage)
        .context(msg().err_raw_decode)?;
    let dims = intermediate.dim();
    rawler_dims(dims.w, dims.h, 4, max_alloc()).context("Developed RAW exceeds memory limit")?;
    intermediate.to_dynamic_image().context(msg().err_raw_build)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev9_svg_scratch_reuses_a_peak_and_releases_before_retry() {
        let budget = MemBudget::new_for_test(1000);
        assert!(budget.try_acquire(500));
        let other = MemPermit { budget: &budget, need: 500 };
        let input = || {
            assert!(budget.try_acquire(100));
            SvgSpace::new(MemPermit { budget: &budget, need: 100 }, 100)
        };
        let first = input();
        first.claim(50, true).unwrap();
        first.claim(200, false).unwrap();
        first.claim(250, false).unwrap();
        assert_eq!(budget.used(), 900);
        assert!(first.claim(450, false).is_none());
        let err = first.finish().err().unwrap();
        assert_eq!(err.downcast_ref::<SvgPressure>().unwrap().0, 600);
        assert_eq!(budget.used(), 500);
        drop(other);
        assert!(budget.try_acquire(600));
        let retry = SvgSpace::new(MemPermit { budget: &budget, need: 600 }, 100);
        retry.claim(50, true).unwrap();
        retry.claim(450, false).unwrap();
        let (permit, live) = retry.finish().unwrap();
        assert_eq!((live, permit.need), (150, 600));
        drop(permit);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn audit4_icc_checks_both_limits_before_allocating() {
        let cap = crate::svg_pdf::ICC_LIMIT;
        assert_eq!(jxl_icc_buffer(cap, cap as u64).unwrap().len(), cap);
        assert!(jxl_icc_buffer(cap + 1, u64::MAX).is_err());
        assert!(jxl_icc_buffer(256, 255).is_err());
        assert!(jxl_icc_buffer(usize::MAX, u64::MAX).is_err());
    }

    #[test]
    fn audit4_unpremultiply_saturates_channels_above_alpha() {
        let mut px = [129, 64, 0, 128, 1, 2, 3, 0];
        unpremultiply_rgba(&mut px);
        assert_eq!(px, [255, 128, 0, 128, 0, 0, 0, 0]);
    }

    #[test]
    fn memory_pressure_after_admission_recovers_without_a_permit_notification() {
        const M: u64 = 1024 * 1024;
        assert_eq!(crate::available_headroom(8192*M, 600*M, 2048*M), 88*M);
        assert_eq!(crate::available_headroom(8192*M, 2048*M, 140*M), 12*M);
        assert_eq!(crate::available_headroom(8192*M, 2048*M, 120*M), 0);
        let budget = MemBudget::new_for_test(1024*M);
        crate::TEST_HEADROOM.with(|h| {
            h.set(Some(1024*M));
            let started = budget.acquire(700*M);
            h.set(Some(4*M));
            let denied = !budget.try_acquire(8*M);
            let held = budget.used();
            let mut polls = 0;
            let resumed = budget.acquire_with_evict(64*M, || {
                polls += 1;
                // Two samples around the first timed condition wait.
                if polls > 2 { h.set(Some(80*M)); }
                0
            }, || false);
            h.set(None);
            assert!(started && denied && resumed);
            assert_eq!(held, 700*M);
            assert_eq!(budget.used(), 764*M);
            assert!(!budget.try_acquire(261*M));
            budget.release(764*M);
        });
    }

    #[test]
    fn dev7_raw_wave_rebalances_with_memory_and_tail_limits() {
        assert_eq!(raw_wave_width(12, 5, 9), 2);
        assert_eq!(raw_wave_width(12, 1, 7), 7);
        assert_eq!(raw_wave_width(12, 8, 7), 1);
        let budget = MemBudget::new_for_test(3072);
        let mut permit = MemPermit { budget: &budget, need: 0 };
        let mut buffers = Vec::new();
        reserve_raw_buffers(&mut buffers, 2, 128, &mut permit);
        assert_eq!(buffers.len(), 2);
        reserve_raw_buffers(&mut buffers, 7, 128, &mut permit);
        assert_eq!(buffers.len(), 3);
        assert_eq!(permit.need, 3072);
        drop(buffers);
        drop(permit);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn raw_scheduler_uses_spare_cores_and_visits_each_tile_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        assert_eq!(raw_workers(12, 1), 8);
        assert_eq!(raw_workers(12, 5), 2);
        assert_eq!(raw_workers(12, 12), 1);
        assert_eq!(raw_workers(1, 1), 1);
        extern "C" fn record(p: *mut std::ffi::c_void, _: *mut std::ffi::c_void, x: usize, y: usize) {
            // The caller joins every task before reading the atomic counters.
            let cells = unsafe { &*p.cast::<[AtomicUsize; 128]>() };
            cells[y*13+x].fetch_add(1, Ordering::Relaxed);
        }
        let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
        for (nx,ny,step) in [(13,9,2), (9,1,1)] {
            let mut cells = [const { AtomicUsize::new(0) }; 128];
            let run = pool.install(|| sm_raw_parallel(
                cells.as_mut_ptr().cast(), 1024, nx, ny, step, record));
            assert_eq!(run, 1);
            for (i,c) in cells.iter().enumerate() {
                assert_eq!(c.load(Ordering::Relaxed), usize::from(i < nx*ny));
            }
        }
        pool.install(|| crate::TEST_HEADROOM.with(|h| {
            h.set(Some(0));
            let mut cells = [const { AtomicUsize::new(0) }; 128];
            let ran = sm_raw_parallel(cells.as_mut_ptr().cast(), 2 << 20, 9, 1, 1, record);
            h.set(None);
            assert_eq!(ran, 0);
        }));
    }

    fn ftyp_header(brand: &[u8]) -> Vec<u8> {
        let mut buf = vec![0u8; 16];
        buf[4..8].copy_from_slice(b"ftyp");
        buf[8..8 + brand.len()].copy_from_slice(brand);
        buf
    }

    #[test]
    fn legacy_icons_choose_largest_then_deepest_and_reject_bad_offsets() {
        use ico::{IconDir, IconDirEntry, IconImage, ResourceType};
        let mut dir = IconDir::new(ResourceType::Icon);
        let add = |dir: &mut IconDir, size: u32, alpha, png| {
            let pixels = [17, 40, 80, alpha].repeat((size * size) as usize);
            let img = IconImage::from_rgba_data(size, size, pixels);
            dir.add_entry(if png { IconDirEntry::encode_as_png(&img) } else { IconDirEntry::encode_as_bmp(&img) }.unwrap());
        };
        let read = |dir: &IconDir| {
            let mut bytes = Vec::new();
            dir.write(&mut bytes).unwrap();
            let got = decode_with_limits(&bytes).unwrap().0.to_rgba8();
            assert_eq!(probe_dims(&bytes), Some(got.dimensions()));
            (bytes, got)
        };
        add(&mut dir, 16, 120, false);
        assert_eq!(read(&dir).1.dimensions(), (16, 16));
        add(&mut dir, 128, 255, true);
        let (mut bytes, got) = read(&dir);
        assert_eq!(got.dimensions(), (128, 128));
        assert_eq!(got.get_pixel(0, 0)[3], 255);
        bytes[34..38].fill(255);
        assert!(decode_with_limits(&bytes).is_err());
        add(&mut dir, 128, 64, true);
        add(&mut dir, 128, 255, true);
        assert_eq!(read(&dir).1.get_pixel(0, 0)[3], 64);
    }

    #[test]
    fn heif_brands_are_recognised_by_their_magic() {
        for brand in ["heic", "heix", "heim", "heis", "hevc", "hevx", "mif1", "msf1"] {
            assert!(
                is_heif(&ftyp_header(brand.as_bytes())),
                "brand {brand} was not recognised as heif"
            );
        }
    }

    #[test]
    fn avif_keeps_its_own_decoder() {
        for brand in ["avif", "avis", "isom"] {
            assert!(
                !is_heif(&ftyp_header(brand.as_bytes())),
                "brand {brand} must not be routed to the heif path"
            );
        }
        assert!(
            !is_heif(&ftyp_header(b"heic")[..12]),
            "a 12-byte header must be refused"
        );
    }

    fn oversized_bmp() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"BM");
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&54u32.to_le_bytes());
        b.extend_from_slice(&40u32.to_le_bytes());
        b.extend_from_slice(&40000i32.to_le_bytes());
        b.extend_from_slice(&40000i32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&24u16.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&0i32.to_le_bytes());
        b.extend_from_slice(&0i32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b
    }

    #[test]
    fn decode_with_limits_rejects_oversized_embeds() {
        let err = decode_with_limits(&oversized_bmp()).expect_err("oversized input must be rejected");
        assert!(matches!(err, image::ImageError::Limits(_)), "expected a limit error, got {err:?}");
    }

    #[test]
    fn decode_with_limits_accepts_a_normal_small_input() {
        let png = include_bytes!("../tests/fixtures/8x8.png");
        assert!(decode_with_limits(png).is_ok());
    }

    fn gzip_bytes(payload: &[u8]) -> Vec<u8> {
        use flate2::write::GzEncoder;
        use std::io::Write;
        let mut enc = GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(payload).unwrap();
        enc.finish().unwrap()
    }

    #[test]
    fn tar_gz_with_angle_bracket_in_name_is_not_svg() {
        let mut tar_header = vec![0u8; 512];
        tar_header[0..13].copy_from_slice(b"<unnamed>.txt");
        let archive = gzip_bytes(&tar_header);
        assert!(
            !looks_like_svg(&archive),
            "a tar header containing '<' must not be routed to the svg path"
        );
    }

    #[test]
    fn plain_gzip_archive_is_not_treated_as_svg() {
        let archive = gzip_bytes(b"not an svg at all, just a plain archive payload");
        assert!(
            !looks_like_svg(&archive),
            "a plain gzip archive must not be reported as svg"
        );
    }

    #[test]
    fn gzipped_svg_stays_on_the_svg_path() {
        let svgz = gzip_bytes(
            b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"/>",
        );
        assert!(looks_like_svg(&svgz), "a gzipped svg must keep its own path");
    }

    #[test]
    fn svg_detection_reads_the_root_not_markup_inside_comments() {
        let prolog = format!("\u{feff}<?xml version=\"1.0\"?><!-- {} -->\n<!DOCTYPE svg>", "a".repeat(9000));
        for (root, expected) in [("<svg/>", true), ("<svgx/>", false), ("<!--<svg/>--><x/>", false)] {
            let input = format!("{prolog}{root}");
            assert_eq!(looks_like_svg(input.as_bytes()), expected);
            assert_eq!(looks_like_svg(&gzip_bytes(input.as_bytes())), expected);
        }
    }

    fn tga_bytes() -> Vec<u8> {
        let mut b = vec![0u8; 18];
        b[2] = 2;
        b[12] = 4;
        b[14] = 4;
        b[16] = 24;
        b[17] = 32;
        b.extend(vec![0x40u8; 4 * 4 * 3]);
        b
    }

    #[test]
    fn tga_is_dispatched_by_name_or_header_for_a_pipe() {
        let bytes = tga_bytes();
        let ok = decode_image(&bytes, Some(Path::new("tiny.tga")), None, None, false);
        assert!(
            ok.is_ok(),
            "a valid .tga must decode by extension, got {:?}",
            ok.err().map(|e| e.to_string())
        );
        let wrong = decode_image(&bytes, Some(Path::new("tiny.png")), None, None, false);
        assert!(wrong.is_err(), "the same bytes named .png must stay unsupported");
        let piped = decode_image(&bytes, None, None, None, false);
        assert!(
            piped.is_ok(),
            "a nameless stream is recognised by its TGA header, got {:?}",
            piped.err().map(|e| e.to_string())
        );
        let mut garbage = vec![0u8; 64];
        garbage[2] = 0x7F;
        assert!(
            decode_image(&garbage, None, None, None, false).is_err(),
            "a nameless stream that is not a TGA header must still be refused"
        );
    }

    #[test]
    fn mif1_with_a_compatible_avif_brand_is_recognised() {
        let mut raw = vec![0u8; 32];
        raw[4..8].copy_from_slice(b"ftyp");
        raw[8..12].copy_from_slice(b"mif1");
        raw[16..20].copy_from_slice(b"avif");
        raw[20..24].copy_from_slice(b"miaf");
        assert!(is_avif(&raw), "avif in the compatible list must be seen");
        assert!(is_heif(&raw), "mif1 as the major brand is a heif claim as well");
    }

    #[test]
    fn a_zero_ftyp_size_means_to_the_end_of_the_file() {
        let mut raw = vec![0u8; 24];
        raw[4..8].copy_from_slice(b"ftyp");
        raw[8..12].copy_from_slice(b"mif1");
        raw[16..20].copy_from_slice(b"avif");
        assert!(is_avif(&raw), "size 0 means 'to the end of file', as mp4 muxers write");
        raw[0..4].copy_from_slice(&12u32.to_be_bytes());
        assert!(!is_avif(&raw), "a too-small ftyp box must not be trusted");
    }

    #[test]
    fn bmff_limits_cover_both_dimensions_and_the_output() {
        assert!(super::check_bmff_size(32768, 1, 131072).is_ok());
        for (w, h) in [(0,1), (1,0), (1,32769), (32769,1), (1024,1024)] {
            assert!(super::check_bmff_size(w, h, 131072).is_err());
        }
    }

    #[test]
    fn exif_payload_is_trimmed_to_its_tiff_header() {
        let tiff = b"II*\0\x08\0\0\0rest of the ifd".to_vec();
        assert_eq!(
            trim_to_tiff_header(tiff.clone()),
            tiff,
            "an already trimmed payload must stay as it is"
        );
        let mut with_offset = vec![0u8; 4];
        with_offset.extend_from_slice(&tiff);
        assert_eq!(
            trim_to_tiff_header(with_offset),
            tiff,
            "the 4-byte item offset must be dropped"
        );
        let mut non_conformant = vec![0u8; 20];
        non_conformant.extend_from_slice(&tiff);
        assert_eq!(
            trim_to_tiff_header(non_conformant),
            tiff,
            "an offset beyond the spec (20) must be dropped too - exiftool reads such files"
        );
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        assert_eq!(
            trim_to_tiff_header(app1),
            tiff,
            "the app1 marker must be dropped"
        );
        assert_eq!(
            trim_to_tiff_header(vec![1, 2, 3]),
            vec![1, 2, 3],
            "a short blob is returned untouched"
        );
    }

    #[test]
    fn avif_is_recognised_by_every_primary_brand_encoders_write() {
        for brand in ["avif", "avis", "av01"] {
            let mut raw = vec![0u8; 16];
            raw[4..8].copy_from_slice(b"ftyp");
            raw[8..12].copy_from_slice(brand.as_bytes());
            assert!(is_avif(&raw), "brand {brand} must reach the avif decoder");
        }
        let mut raw = vec![0u8; 16];
        raw[4..8].copy_from_slice(b"ftyp");
        raw[8..12].copy_from_slice(b"heic");
        assert!(!is_avif(&raw), "heic must not be routed to the avif decoder");
    }

    #[test]
    fn static_webp_pixels_match_the_reader_for_odd_rgb_and_rgba() {
        let rgb: Vec<u8> = (0..17 * 13 * 3).map(|i| (i * 131) as u8).collect();
        let rgba: Vec<u8> = (0..17 * 13 * 4).map(|i| (i * 137) as u8).collect();
        for encoder in [
            webp::Encoder::from_rgb(&rgb, 17, 13),
            webp::Encoder::from_rgba(&rgba, 17, 13),
        ] {
            for raw in [encoder.encode(85.0), encoder.encode_lossless()] {
                let expected = image::load_from_memory_with_format(&raw, image::ImageFormat::WebP).unwrap();
                let fast = decode_static_webp(&raw, (17, 13), expected.color()).unwrap();
                assert_eq!(fast, expected);
                assert_eq!(decode_with_limits(&raw).unwrap().0, expected);
                assert!(decode_static_webp(&raw, (13, 17), expected.color()).is_none());
                assert!(decode_static_webp(&raw[..raw.len() / 2], (17, 13), expected.color()).is_none());
            }
        }
    }

    #[test]
    fn webp_with_an_unknown_chunk_has_no_guessed_size() {
        let mut raw = vec![0u8; 32];
        raw[0..4].copy_from_slice(b"RIFF");
        raw[8..12].copy_from_slice(b"WEBP");
        raw[12..16].copy_from_slice(b"XXXX");
        assert!(
            probe_dims(&raw).is_none(),
            "an unreadable webp header must not invent a 16383x16383 size"
        );
    }

    #[test]
    fn os2_core_header_bmp_reports_its_real_size() {
        let mut raw = vec![0u8; 74];
        raw[0..2].copy_from_slice(b"BM");
        raw[14..18].copy_from_slice(&12u32.to_le_bytes());
        raw[18..20].copy_from_slice(&4u16.to_le_bytes());
        raw[20..22].copy_from_slice(&4u16.to_le_bytes());
        assert_eq!(probe_dims(&raw), Some((4, 4)));
    }

    #[test]
    fn gzipped_svg_bomb_is_refused() {
        use flate2::write::GzEncoder;
        use std::io::Write;
        let mut enc = GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let block = vec![b'a'; 1024 * 1024];
        for _ in 0..300 {
            enc.write_all(&block).unwrap();
        }
        let bomb = enc.finish().unwrap();
        let err = parse_svg(&bomb, None).err().expect("a decompression bomb must be refused");
        assert!(err.to_string().contains("limit"), "unexpected error: {err}");
    }

    #[test]
    fn guardtest_codec_unwind_is_local_to_one_attempt() {
        let failure: Option<u32> = guard_decoder(|| panic!("simulated decoder unwind"));
        assert!(failure.is_none());
        assert_eq!(guard_decoder(|| Some(17)), Some(17));
    }

    #[test]
    fn audit3_tiff_flags_follow_type_count_and_byte_order() {
        for le in [true, false] {
            let short = |x: u16| if le { x.to_le_bytes() } else { x.to_be_bytes() };
            let long = |x: u32| if le { x.to_le_bytes() } else { x.to_be_bytes() };
            for kind in [3, 4] {
                for (id, valid, rejected) in [(0xfe, 0, 1), (0xff, 1, 2), (0x106, 2, 32803), (0x106, 2, 34892)] {
                    let mut data = if le { *b"II*\0" } else { *b"MM\0*" }.to_vec();
                    data.extend(long(8));
                    data.extend(short(1));
                    data.extend(short(id));
                    data.extend(short(kind));
                    data.extend(long(1));
                    data.resize(26, 0);
                    for (value, allowed) in [(rejected, false), (valid, true)] {
                        if kind == 3 {
                            data[18..20].copy_from_slice(&short(value));
                        } else {
                            data[18..22].copy_from_slice(&long(u32::from(value)));
                        }
                        assert_eq!(standalone_tiff(&data), allowed, "le={le}, {kind}, {id}, {value}");
                    }
                    for count in [0, 2, u32::MAX] {
                        data[14..18].copy_from_slice(&long(count));
                        assert!(!standalone_tiff(&data));
                    }
                    data[14..18].copy_from_slice(&long(1));
                    data[12..14].copy_from_slice(&short(5));
                    assert!(!standalone_tiff(&data));
                }
            }
        }
    }

    #[test]
    fn audit3_image_errors_invalidate_svg_before_export() {
        for href in ["data:image/jpeg;base64,!!", "data:image/jpeg;base64,/9j/",
                     "data:image/png;base64", // Missing comma must not silently drop the image.
                     "data:image/png;base64,iVBORw0KGgo=", "data:image/unknown,abc",
                     "data:image/gif;base64,R0lGODlhAQAB", "data:image/webp;base64,UklGRgAAAABXRUJQ"] {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="17.5px" height="9">
                <image width="16" height="8" href="{href}"/></svg>"#);
            assert_eq!(scheduling_svg_dims(svg.as_bytes()), Some((18, 9)));
            assert!(parse_svg_for_render(svg.as_bytes(), None).is_err(), "{href}");
            assert!(probe_dims(svg.as_bytes()).is_none());
        }
    }

    #[test]
    fn audit3_resource_length_change_is_refused() {
        let data = &b"1234"[..];
        assert_eq!(read_svg_resource(data, 4).unwrap(), data);
        assert!(read_svg_resource(data, 3).is_none());
        assert!(read_svg_resource(data, 5).is_none());
        assert!(read_svg_resource(data, u64::MAX).is_none());
    }

    #[test]
    fn audit4_memory_svg_cannot_read_from_working_directory() {
        // This resource exists and decodes. Only the caller-provided base
        // may grant access to it.
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8">
            <image width="16" height="8" href="./tests/fixtures/cmyk-bars.jpg"/></svg>"#;
        assert!(parse_svg_for_render(svg, Some(Path::new("page.svg"))).is_ok());
        assert!(parse_svg_for_render(svg, None).is_err());
    }

    #[test]
    fn file3_svg_links_are_bounded_and_detected_by_content() {
        use std::io::{Cursor, Write};
        let dir = std::env::temp_dir();
        let svg_path = dir.join("page.svg");
        let parse = |href: &str| {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8">
                <image width="16" height="8" href="{href}"/></svg>"#);
            parse_svg_for_render(svg.as_bytes(), Some(&svg_path))
        };
        let (guard, mut file) = crate::create_exclusive_temp_near(&svg_path).unwrap();
        let name = guard.path().file_name().unwrap().to_str().unwrap().to_owned();
        let mut samples = Vec::new();
        for fmt in [image::ImageFormat::Jpeg, image::ImageFormat::Png,
                    image::ImageFormat::Gif, image::ImageFormat::WebP] {
            let pixels = image::RgbImage::from_pixel(16, 8, image::Rgb([22, 198, 45]));
            let mut buf = Cursor::new(Vec::new());
            pixels.write_to(&mut buf, fmt).unwrap();
            samples.push(buf.into_inner());
        }
        let nested = br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8">
            <rect width="16" height="8" fill="rgb(22,198,45)"/></svg>"#;
        samples.push(nested.to_vec());
        samples.push(gzip_bytes(nested));
        for raw in samples {
            use std::io::Seek;
            file.rewind().unwrap();
            file.set_len(0).unwrap();
            file.write_all(&raw).unwrap();
            file.flush().unwrap();
            let parsed = parse(&name).unwrap();
            let pixels = decode_svg(&parsed.tree, 16, 8).unwrap().to_rgba8();
            let [r, g, b, a] = pixels.get_pixel(8, 4).0;
            assert!(r < 40 && g > 180 && b < 65 && a == 255);
        }
        file.set_len(2).unwrap();
        assert!(parse(&name).is_err());
        drop(file);
        drop(guard);
        assert!(parse(&name).is_err());
    }

    #[test]
    fn audit3_rejects_unsupported_tile_layouts_and_sizes() {
        extern "C" fn unused(_: *mut std::ffi::c_void, _: *mut std::ffi::c_void, _: usize, _: usize) {}
        let mut cell = 0u8;
        let ctx = std::ptr::addr_of_mut!(cell).cast();
        for (bytes, nx, ny, step) in [(0, 8, 8, 2), (1024, 8, 2, 1), (1024, 8, 8, 3),
                                       (usize::MAX, 8, 8, 2), (8, usize::MAX, 2, 2)] {
            assert_eq!(sm_raw_parallel(ctx, bytes, nx, ny, step, unused), 0);
        }
    }

    #[test]
    fn audit3_track_probe_respects_bmff_side_limit() {
        let mut raw = vec![0u8; 92];
        raw[..4].copy_from_slice(&92u32.to_be_bytes());
        raw[4..8].copy_from_slice(b"tkhd");
        raw[88..].copy_from_slice(&(77u32 << 16).to_be_bytes());
        for w in [32768u32, 32769, 65535] {
            raw[84..88].copy_from_slice(&(w << 16).to_be_bytes());
            assert_eq!(bmff_tkhd_dims(&raw), (w == 32768).then_some((w, 77)));
        }
    }

    #[test]
    fn bmff_large_boxes_stay_inside_the_parent() {
        let mut raw = ftyp_header(b"crx ");
        raw[..4].copy_from_slice(&16u32.to_be_bytes());
        let offset = raw.len();
        raw.extend_from_slice(&1u32.to_be_bytes());
        raw.extend_from_slice(b"tkhd");
        raw.extend_from_slice(&100u64.to_be_bytes());
        raw.resize(offset + 100, 0);
        raw[offset+92..offset+96].copy_from_slice(&(640u32 << 16).to_be_bytes());
        raw[offset+96..].copy_from_slice(&(480u32 << 16).to_be_bytes());
        assert_eq!(bmff_tkhd_dims(&raw), Some((640, 480)));
        for len in [15, 101, u64::MAX] {
            raw[offset+8..offset+16].copy_from_slice(&len.to_be_bytes());
            assert_eq!(bmff_tkhd_dims(&raw), None);
        }
    }

    #[test]
    fn heif_row_packing_rejects_bad_layout_before_allocation() {
        for (stride, row, height) in [(0, 3, 1), (2, 3, 1), (4, 3, usize::MAX), (4, 3, 3)] {
            assert!(pack_heif_rows(&[0; 8], stride, row, height).is_err());
        }
    }

    #[test]
    fn heif_row_packing_keeps_the_last_unpadded_row() {
        let data = [1u8, 2, 3, 0, 4, 5, 6];
        assert_eq!(pack_heif_rows(&data, 4, 3, 2).unwrap(), vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn heif_row_packing_rejects_a_short_row() {
        let data = [1u8, 2];
        assert!(pack_heif_rows(&data, 4, 3, 2).is_err());
    }

    #[test]
    fn a_growing_permit_keeps_holding_the_budget() {
        use std::sync::{Condvar, Mutex};
        let budget = MemBudget { total: 4, used: Mutex::new(0), cv: Condvar::new() };
        let mut permit = MemPermit { budget: &budget, need: 0 };
        assert!(budget.try_acquire(3));
        permit.need += 3;
        assert!(!budget.try_acquire(2));
        assert!(budget.try_acquire(1));
        permit.need += 1;
        assert_eq!(*budget.used.lock().unwrap(), 4);
        drop(permit);
        assert_eq!(*budget.used.lock().unwrap(), 0);
    }

    #[test]
    fn permit_shrink_to_releases_excess_and_ignores_larger_values() {
        use std::sync::{Condvar, Mutex};
        let budget = MemBudget { total: 100, used: Mutex::new(0), cv: Condvar::new() };
        assert!(budget.acquire(80));
        let mut permit = MemPermit { budget: &budget, need: 80 };
        assert!(!budget.try_acquire(30));

        permit.shrink_to(95);
        assert_eq!(permit.need, 80);
        assert_eq!(*budget.used.lock().unwrap(), 80);

        permit.shrink_to(30);
        assert_eq!(permit.need, 30);
        assert_eq!(*budget.used.lock().unwrap(), 30);

        assert!(budget.try_acquire(60));
        let other = MemPermit { budget: &budget, need: 60 };
        assert_eq!(*budget.used.lock().unwrap(), 90);

        permit.shrink_to(0);
        assert_eq!(permit.need, 0);
        assert_eq!(*budget.used.lock().unwrap(), 60);

        drop(permit);
        assert_eq!(*budget.used.lock().unwrap(), 60);
        drop(other);
        assert_eq!(*budget.used.lock().unwrap(), 0);
    }

    #[test]
    fn decode_image_decodes_valid_tiff_directly_and_respects_keep_exif() {
        let rgb = image::RgbImage::from_pixel(4, 4, image::Rgb([12, 34, 56]));
        let tiff_bytes = crate::metadata::encode_tiff::<tiff::encoder::colortype::RGB8>(4, 4, rgb.as_raw(), None, None).unwrap();
        let (img, _, exif) = decode_image(
            &tiff_bytes,
            Some(Path::new("nonexistent_in_memory.tiff")),
            None,
            None,
            false,
        )
        .expect("valid TIFF must decode from memory without touching disk");
        assert_eq!((img.width(), img.height()), (4, 4));
        assert!(exif.is_none());

        let mut cfg = crate::config_default();
        cfg.format = crate::ImageFormat::Jpeg;
        cfg.keep_exif = true;
        let dyn_img = image::DynamicImage::ImageRgb8(rgb);
        let sample_exif = crate::metadata::minimal_dpi_exif(300);
        let jpeg_bytes =
            crate::encode::encode_to_vec(&dyn_img, &cfg, None, Some(&sample_exif)).unwrap();

        let (_, _, exif_off) = decode_image(&jpeg_bytes, None, None, None, false).unwrap();
        assert!(exif_off.is_none(), "keep_exif=false must skip EXIF extraction");

        let (_, _, exif_on) = decode_image(&jpeg_bytes, None, None, None, true).unwrap();
        assert!(exif_on.is_some(), "keep_exif=true must extract EXIF");
    }

    #[test]
    fn mem_permit_two_step_upgrade_rejects_oversized_immediately_without_self_deadlock() {
        let budget = MemBudget::new_for_test(100);
        assert!(budget.acquire(40));
        let held = MemPermit { budget: &budget, need: 40 };

        // full_need = 110 > total (100), even though additional_need = 70 <= total (100).
        // Must return TooLarge immediately instead of blocking forever on itself.
        let mut released = false;
        let res = budget.upgrade_permit_with_evict(
            held,
            110,
            || {
                released = true;
            },
            || 0,
            || false,
        );
        assert!(matches!(res, PermitUpgrade::TooLarge));
        assert!(!released, "TooLarge should return before slow-path release");
        assert_eq!(budget.used(), 0, "old held permit must be released on TooLarge");
    }

    #[test]
    fn mem_permit_two_step_upgrade_two_threads_on_tight_budget_without_deadlock() {
        use std::sync::{Arc, Barrier};
        use std::sync::atomic::{AtomicUsize, Ordering};

        // Two threads each hold 40 out of 100 and both need full_need = 90 (delta 50).
        // Holding 40 + 40 = 80 leaves only 20 free, so naive blocking acquire(50) deadlocks.
        // With upgrade_permit_with_evict, both release their 40-byte permit and acquire 90 cleanly.
        let budget = MemBudget::new_for_test(100);
        let barrier = Arc::new(Barrier::new(2));
        let reacquired_count = Arc::new(AtomicUsize::new(0));
        let completed = Arc::new(AtomicUsize::new(0));

        std::thread::scope(|s| {
            for _ in 0..2 {
                let budget_ref = &budget;
                let barrier = Arc::clone(&barrier);
                let reacquired_count = Arc::clone(&reacquired_count);
                let completed = Arc::clone(&completed);
                s.spawn(move || {
                    assert!(budget_ref.acquire(40));
                    let held = MemPermit { budget: budget_ref, need: 40 };
                    // Wait until BOTH threads hold their 40-byte file permits simultaneously.
                    barrier.wait();

                    let mut dropped_raw = false;
                    let permit = match budget_ref.upgrade_permit_with_evict(
                        held,
                        90,
                        || {
                            dropped_raw = true;
                        },
                        || 0,
                        || false,
                    ) {
                        PermitUpgrade::Kept(p) => p,
                        PermitUpgrade::Reacquired(p) => {
                            assert!(dropped_raw, "slow path must drop raw buffer before waiting");
                            reacquired_count.fetch_add(1, Ordering::SeqCst);
                            p
                        }
                        PermitUpgrade::TooLarge => panic!("90 <= 100 must not be TooLarge"),
                    };
                    assert_eq!(permit.need, 90);
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    drop(permit);
                    completed.fetch_add(1, Ordering::SeqCst);
                });
            }
        });

        assert_eq!(completed.load(Ordering::SeqCst), 2, "both threads must finish without deadlock");
        assert!(
            reacquired_count.load(Ordering::SeqCst) >= 1,
            "at least one thread must take the release-and-reacquire path"
        );
        assert_eq!(budget.used(), 0, "all permits must be released after threads exit");
    }

    // Four RGB bars generated with TurboJPEG (8-bit, no subsampling).
    fn check_embedded_bars(bytes: &[u8], marker: u8) {
        let (sof, body) = crate::jpeg_frame_body(bytes).unwrap();
        assert_eq!(sof, marker);
        assert!(crate::metadata::is_complete_jpeg_stream(bytes, false));
        let frame = crate::metadata::parse_jpeg_sof_body(sof, body, None).unwrap();
        if marker == 0xC3 {
            assert!(crate::metadata::is_single_lossless_scan(bytes));
            assert!(decode_special_jpeg(bytes, marker, body, &frame).is_some(), "lossless decode");
        } else {
            assert!(crate::jpeg_dct::decode_scaled_jpeg(bytes, 8, 8).is_some(), "arithmetic decode");
        }
        let images = SvgImages::default();
        let usvg::ImageKind::PNG(png) = images.resolve(usvg::ImageKind::JPEG(
            std::sync::Arc::new(bytes.to_vec()))).expect("normalize JPEG for SVG") else {
            panic!("unexpected DCT passthrough")
        };
        let img = image::load_from_memory(&png).unwrap().into_rgb8();
        for (channel, x) in [20, 60, 100].into_iter().enumerate() {
            let rgb = img.get_pixel(x, 40);
            assert!(rgb[channel] >= 245 && rgb[(channel + 1) % 3] <= 10 && rgb[(channel + 2) % 3] <= 10);
        }
    }

    #[test]
    fn revision_renamed_tiff_keeps_pixels_but_never_accepts_a_camera_preview() {
        let rgb = image::RgbImage::from_pixel(15, 11, image::Rgb([17, 133, 45]));
        let input = crate::metadata::encode_tiff::<tiff::encoder::colortype::RGB8>(
            15, 11, rgb.as_raw(), None, None,
        ).unwrap();
        for name in ["image.JPG", "image.png", "image.tiff"] {
            let (img, _, _) = decode_image(&input, Some(Path::new(name)), None, None, false).unwrap();
            assert_eq!(img.into_rgb8(), rgb);
        }
        for name in ["sensor.CR2", "sensor.nef", "sensor.iiq", "sensor.dng"] {
            assert!(decode_image(&input, Some(Path::new(name)), None, None, false).is_err());
        }
        let mut multi = input.clone();
        let le = tiff_endian(&multi).unwrap();
        let off = read32(&multi, 4, le).unwrap() as usize;
        let next = off + 2 + 12 * read16(&multi, off, le).unwrap() as usize;
        multi[next..next + 4].fill(1);
        assert!(!standalone_tiff(&multi));
    }

    #[test]
    fn revision_rawler_geometry_is_checked_before_conversion() {
        assert_eq!(rawler_dims(80, 55, 1, 105600), Some((80, 55)));
        assert_eq!(rawler_dims(80, 55, 1, 105599), None);
        for (w, h, cpp) in [(0, 32, 3), (32769, 4, 1), (16000, 8000, 1),
                             (4, usize::MAX, 1), (1, 1, 0), (1, 1, 5)] {
            assert!(rawler_dims(w, h, cpp, u64::MAX).is_none());
        }
    }

    #[test]
    fn svgz_releases_only_its_buffer_in_shared_space() {
        let budget = MemBudget::new_for_test(512 * 1024);
        let space = SvgSpace::new(MemPermit { budget: &budget, need: 0 }, 0);
        space.claim(123, true).unwrap(); // The parent already owns some bytes.
        let xml = format!("<svg><!--{}--></svg>", "x".repeat(90_000));
        let gz = gzip_bytes(xml.as_bytes());
        with_svg_space(&gz, &space, |text| {
            assert_eq!(text, xml);
            space.claim(456, true).unwrap(); // A resource survives the callback.
            Ok(())
        }).unwrap();
        let live = || space.0.lock().unwrap().live;
        assert_eq!(live(), 123 + 456);
        let truncated = &gz[..gz.len() - 4];
        assert!(with_svg_space::<()>(truncated, &space, |_| panic!("bad gzip trailer")).is_err());
        assert_eq!(live(), 123 + 456);
        assert!(with_svg_space::<()>(&gzip_bytes(b"<svg>"), &space, |_| panic!("bad XML")).is_err());
        assert_eq!(space.finish().unwrap().1, 123 + 456);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn revision_svgz_charges_live_bytes_and_releases_on_failure() {
        use std::io::Write;
        use flate2::write::GzEncoder;
        let content = format!("<svg><!--{}--></svg>", "x".repeat(90_000));
        let mut encoder = GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(content.as_bytes()).unwrap();
        let gz = encoder.finish().unwrap();
        let budget = MemBudget::new_for_test(240 * 1024);
        with_svg_xml(&gz, &budget, |text| {
            assert_eq!(text, content);
            assert!(budget.used() >= text.len() as u64);
            // A second extraction must not wait while the first holds a permit.
            assert!(with_svg_xml(&gz, &budget, |_| Ok(())).is_err());
            Ok(())
        }).unwrap();
        assert_eq!(budget.used(), 0);
        assert!(with_svg_xml(&gz[..gz.len() - 4], &budget, |_| Ok(())).is_err());
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn revision_unbalanced_or_too_deep_xml_never_reaches_parser() {
        for xml in ["<svg><g></svg>".to_string(),
                    format!("<svg>{}{}</svg>", "<g>".repeat(MAX_SVG_DEPTH), "</g>".repeat(MAX_SVG_DEPTH))] {
            let result = with_svg_xml::<()>(xml.as_bytes(), mem_budget(), |_| panic!("must refuse"));
            assert!(result.is_err());
        }
        let xml = b"<svg><!--</g>--><g data-v='>'/><![CDATA[</g>]]></svg>";
        assert_eq!(svg_xml_max_depth(xml), Some(2));
    }

    #[test]
    fn review_lossless_jpeg_in_svg() {
        check_embedded_bars(include_bytes!("../tests/fixtures/lossless-rgb-bars.jpg"), 0xC3);
    }

    #[test]
    fn review_arithmetic_jpeg_in_svg() {
        check_embedded_bars(include_bytes!("../tests/fixtures/arithmetic-rgb-bars.jpg"), 0xC9);
    }

    #[test]
    fn review_special_jpeg_limits_and_truncation() {
        for original in [include_bytes!("../tests/fixtures/arithmetic-rgb-bars.jpg").as_slice(),
                         include_bytes!("../tests/fixtures/lossless-rgb-bars.jpg").as_slice()] {
            let (marker, body) = crate::jpeg_frame_body(original).unwrap();
            let offset = body.as_ptr() as usize - original.as_ptr() as usize;
            let mut oversized = original.to_vec();
            oversized[offset + 1..offset + 5].fill(255);
            for invalid in [oversized, original[..original.len() - 2].to_vec()] {
                assert_eq!(crate::jpeg_frame_body(&invalid).unwrap().0, marker);
                let resolver = SvgImages::default();
                assert!(resolver.resolve(usvg::ImageKind::JPEG(std::sync::Arc::new(invalid))).is_none());
                assert!(resolver.failed.load(std::sync::atomic::Ordering::Relaxed));
            }
        }
    }

    #[test]
    fn probe_dims_recognises_binary_ppm_without_decoding_pixels() {
        let mut ppm = b"P6\n16 12\n255\n".to_vec();
        ppm.extend(vec![128u8; 16 * 12 * 3]);
        assert_eq!(probe_dims(&ppm), Some((16, 12)));
    }

    #[test]
    fn rawler_is_reserved_for_decoder_failures_and_respects_limits() {
        let camera = b"ARRI";
        assert!(can_try_rawler(camera, -2)); // File unsupported
        assert!(can_try_rawler(camera, -8)); // Output layout unsupported
        for rc in [0, -100007, -100012, -100013] {
            assert!(!can_try_rawler(camera, rc));
        }
        assert!(!can_try_rawler(b"FOVb", -2));
    }

    #[test]
    fn camera_files_cannot_succeed_by_decoding_an_embedded_tiff_preview() {
        let rgb = image::RgbImage::from_pixel(12, 8, image::Rgb([17, 15, 20]));
        let preview = crate::metadata::encode_tiff::<tiff::encoder::colortype::RGB8>(
            12, 8, rgb.as_raw(), None, None,
        ).unwrap();
        assert!(decode_image(&preview, Some(Path::new("ordinary.tif")), None, None, false).is_ok());
        assert!(decode_image(&preview, None, None, None, false).is_ok());
        assert!(decode_image(&preview, Some(Path::new("sensor.IIQ")), None, None, false).is_err());
        let broken = b"FOVb\x02\0\x02\0truncated";
        assert!(probe_dims(broken).is_none());
        assert!(decode_image(broken, Some(Path::new("broken.x3f")), None, None, false).is_err());
    }

    #[test]
    fn tiff_has_raw_tags_distinguishes_plain_tiff_from_dng_and_cfa() {
        let rgb = image::RgbImage::from_pixel(4, 4, image::Rgb([10, 20, 30]));
        let plain = crate::metadata::encode_tiff::<tiff::encoder::colortype::RGB8>(4, 4, rgb.as_raw(), None, None).unwrap();
        assert!(!tiff_has_raw_tags(&plain), "plain RGB TIFF must not be flagged as RAW");

        // Minimal little-endian TIFF with 1 IFD0 entry carrying a RAW tag.
        for tag in [0xC612u16, 0x828Du16, 0x828Eu16] {
            let mut raw = Vec::new();
            raw.extend_from_slice(b"II*\0");
            raw.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset = 8
            raw.extend_from_slice(&1u16.to_le_bytes()); // 1 entry
            raw.extend_from_slice(&tag.to_le_bytes());
            raw.extend_from_slice(&1u16.to_le_bytes()); // BYTE
            raw.extend_from_slice(&4u32.to_le_bytes()); // count
            raw.extend_from_slice(&[1, 4, 0, 0]);       // inline value
            raw.extend_from_slice(&0u32.to_le_bytes()); // next IFD
            assert!(tiff_has_raw_tags(&raw), "TIFF with IFD0 tag 0x{tag:04X} must be flagged as RAW");
        }
    }

    #[test]
    fn small_tiff_profile_is_bounded_to_first_directory_and_file() {
        let mut bytes = b"MM\0*\0\0\0\x08\0\x01\x87\x73\0\x07\0\0\0\x80\0\0\0\x1a\0\0\0\0".to_vec();
        bytes.resize(26 + 128, 0);
        bytes[29] = 128;
        bytes[62..66].copy_from_slice(b"acsp");
        assert_eq!(super::first_tiff_profile(&bytes).unwrap(), &bytes[26..]);
        for n in 0..bytes.len() {
            assert!(super::first_tiff_profile(&bytes[..n]).is_none());
        }
        for range in [4..8, 8..10, 10..12, 12..14, 14..18, 18..22, 26..30, 62..66] {
            let mut bad = bytes.clone();
            bad[range].fill(0xff);
            assert!(super::first_tiff_profile(&bad).is_none());
        }
    }

    #[test]
    fn tiff_subifd_raw_tags_and_probe_dims_find_full_frame_and_handle_cycles() {
        // Helper to push a 12-byte little-endian IFD entry.
        fn push_entry(buf: &mut Vec<u8>, tag: u16, typ: u16, count: u32, val: u32) {
            buf.extend_from_slice(&tag.to_le_bytes());
            buf.extend_from_slice(&typ.to_le_bytes());
            buf.extend_from_slice(&count.to_le_bytes());
            buf.extend_from_slice(&val.to_le_bytes());
        }

        // Case 1: IFD0 has thumbnail 160x120 + single inline SubIFD (0x014A) pointing to SubIFD with 6000x4000 + CFA tag (0x828D).
        for raw_tag in [0xC612u16, 0x828Du16, 0x828Eu16] {
            let mut raw = Vec::new();
            raw.extend_from_slice(b"II*\0");
            raw.extend_from_slice(&8u32.to_le_bytes()); // IFD0 at offset 8
            // IFD0: 3 entries => 2 + 3*12 + 4 = 42 bytes => ends at offset 50.
            let subifd_off = 50u32;
            raw.extend_from_slice(&3u16.to_le_bytes());
            push_entry(&mut raw, 256, 4, 1, 160);       // ImageWidth = 160 (thumbnail)
            push_entry(&mut raw, 257, 4, 1, 120);       // ImageLength = 120 (thumbnail)
            push_entry(&mut raw, 0x014A, 4, 1, subifd_off); // SubIFDs (inline offset)
            raw.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
            assert_eq!(raw.len(), subifd_off as usize);

            // SubIFD: 3 entries (6000x4000 + RAW tag)
            raw.extend_from_slice(&3u16.to_le_bytes());
            push_entry(&mut raw, 256, 4, 1, 6000);
            push_entry(&mut raw, 257, 4, 1, 4000);
            push_entry(&mut raw, raw_tag, 1, 4, 0x0002_0002);
            raw.extend_from_slice(&0u32.to_le_bytes());

            assert!(
                tiff_has_raw_tags(&raw),
                "SubIFD carrying RAW tag 0x{raw_tag:04X} must be detected"
            );
            assert_eq!(
                probe_dims(&raw),
                Some((6000, 4000)),
                "probe_dims must return full SubIFD dimensions rather than 160x120 thumbnail"
            );
        }

        // Case 2: Multi-SubIFD array (count = 2) with offset table; second SubIFD carries CFAPattern and 4000x3000.
        let mut multi = Vec::new();
        multi.extend_from_slice(b"II*\0");
        multi.extend_from_slice(&8u32.to_le_bytes());
        // IFD0: 3 entries => ends at 50; offset array (8 bytes) at 50..58; SubIFD1 at 58; SubIFD2 at 58 + 30 = 88.
        let arr_off = 50u32;
        let sub1_off = 58u32;
        let sub2_off = 88u32;
        multi.extend_from_slice(&3u16.to_le_bytes());
        push_entry(&mut multi, 256, 4, 1, 160);
        push_entry(&mut multi, 257, 4, 1, 120);
        push_entry(&mut multi, 0x014A, 4, 2, arr_off);
        multi.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(multi.len(), arr_off as usize);
        multi.extend_from_slice(&sub1_off.to_le_bytes());
        multi.extend_from_slice(&sub2_off.to_le_bytes());
        assert_eq!(multi.len(), sub1_off as usize);
        // SubIFD 1: 2 entries (800x600 preview) => 2 + 24 + 4 = 30 bytes
        multi.extend_from_slice(&2u16.to_le_bytes());
        push_entry(&mut multi, 256, 4, 1, 800);
        push_entry(&mut multi, 257, 4, 1, 600);
        multi.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(multi.len(), sub2_off as usize);
        // SubIFD 2: 3 entries (4000x3000 + CFAPattern 0x828E)
        multi.extend_from_slice(&3u16.to_le_bytes());
        push_entry(&mut multi, 256, 4, 1, 4000);
        push_entry(&mut multi, 257, 4, 1, 3000);
        push_entry(&mut multi, 0x828E, 1, 4, 0x0201_0100);
        multi.extend_from_slice(&0u32.to_le_bytes());

        assert!(tiff_has_raw_tags(&multi));
        assert_eq!(probe_dims(&multi), Some((4000, 3000)));

        // Case 3: Cyclic SubIFD pointer (IFD0 -> IFD0) must terminate cleanly without hanging.
        let mut cyclic = Vec::new();
        cyclic.extend_from_slice(b"II*\0");
        cyclic.extend_from_slice(&8u32.to_le_bytes());
        cyclic.extend_from_slice(&1u16.to_le_bytes());
        push_entry(&mut cyclic, 0x014A, 4, 1, 8); // self-loop!
        cyclic.extend_from_slice(&8u32.to_le_bytes()); // next IFD self-loop!
        assert!(!tiff_has_raw_tags(&cyclic));
    }

    #[test]
    fn jxl_non_alpha_extra_channel_and_truncated_inputs_are_handled_safely() {
        // Truncated codestream and container headers must return None cleanly without stalling.
        for broken in [
            &[0xFFu8, 0x0A][..],
            &[0xFF, 0x0A, 0x00][..],
            &[0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A][..],
        ] {
            assert!(probe_dims(broken).is_none());
            assert!(JxlPrepared::prepare(broken).is_none());
        }

        // Encode an 8x8 RGB JXL with 1 non-alpha depth extra channel (alpha_bits == 0).
        let jxl_depth = unsafe {
            let enc = JxlEncoderCreate(std::ptr::null());
            assert!(!enc.is_null());
            let mut info = std::mem::zeroed::<JxlBasicInfo>();
            JxlEncoderInitBasicInfo(&mut info);
            info.xsize = 8;
            info.ysize = 8;
            info.num_color_channels = 3;
            info.num_extra_channels = 1;
            info.alpha_bits = 0;
            info.uses_original_profile = JXL_TRUE as libc::c_int;
            assert_eq!(JxlEncoderSetBasicInfo(enc, &info), JxlEncoderStatus_JXL_ENC_SUCCESS);
            let mut color = std::mem::zeroed::<JxlColorEncoding>();
            JxlColorEncodingSetToSRGB(&mut color, JXL_FALSE as libc::c_int);
            assert_eq!(JxlEncoderSetColorEncoding(enc, &color), JxlEncoderStatus_JXL_ENC_SUCCESS);
            let mut ec = std::mem::zeroed::<JxlExtraChannelInfo>();
            JxlEncoderInitExtraChannelInfo(JxlExtraChannelType_JXL_CHANNEL_DEPTH, &mut ec);
            ec.bits_per_sample = 8;
            assert_eq!(JxlEncoderSetExtraChannelInfo(enc, 0, &ec), JxlEncoderStatus_JXL_ENC_SUCCESS);
            let fs = JxlEncoderFrameSettingsCreate(enc, std::ptr::null());
            let mut frame_hdr = std::mem::zeroed::<JxlFrameHeader>();
            JxlEncoderInitFrameHeader(&mut frame_hdr);
            assert_eq!(JxlEncoderSetFrameHeader(fs, &frame_hdr), JxlEncoderStatus_JXL_ENC_SUCCESS);
            let fmt = JxlPixelFormat {
                num_channels: 3,
                data_type: JxlDataType_JXL_TYPE_UINT8,
                endianness: JxlEndianness_JXL_NATIVE_ENDIAN,
                align: 0,
            };
            let px = [128u8; 8 * 8 * 3];
            assert_eq!(
                JxlEncoderAddImageFrame(fs, &fmt, px.as_ptr() as *const _, px.len()),
                JxlEncoderStatus_JXL_ENC_SUCCESS
            );
            let d_fmt = JxlPixelFormat {
                num_channels: 1,
                data_type: JxlDataType_JXL_TYPE_UINT8,
                endianness: JxlEndianness_JXL_NATIVE_ENDIAN,
                align: 0,
            };
            let depth = [64u8; 8 * 8];
            assert_eq!(
                JxlEncoderSetExtraChannelBuffer(fs, &d_fmt, depth.as_ptr() as *const _, depth.len(), 0),
                JxlEncoderStatus_JXL_ENC_SUCCESS
            );
            JxlEncoderCloseInput(enc);
            let mut out = vec![0u8; 65536];
            let mut next = out.as_mut_ptr();
            let mut avail = out.len();
            assert_eq!(
                JxlEncoderProcessOutput(enc, &mut next, &mut avail),
                JxlEncoderStatus_JXL_ENC_SUCCESS
            );
            out.truncate(out.len() - avail);
            JxlEncoderDestroy(enc);
            out
        };

        let prep = JxlPrepared::prepare(&jxl_depth).expect("prepare depth-only JXL");
        assert_eq!(prep.dims(), (8, 8));
        let (decoded, _, _) = prep.decode(false).expect("decode depth-only JXL");
        assert_eq!(
            decoded.color(),
            image::ColorType::Rgb8,
            "non-alpha extra channel must not be misclassified as alpha"
        );

        // True RGBA JXL (alpha_bits == 8) must still decode with alpha intact.
        let rgba = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            8,
            8,
            image::Rgba([20, 40, 60, 128]),
        ));
        let mut cfg = crate::config_default();
        cfg.format = crate::ImageFormat::Jxl;
        let jxl_rgba = crate::encode::encode_to_vec(&rgba, &cfg, None, None).expect("rgba jxl");
        let (dec_rgba, _, _) = JxlPrepared::prepare(&jxl_rgba)
            .expect("prepare rgba jxl")
            .decode(false)
            .expect("decode rgba jxl");
        assert_eq!(dec_rgba.color(), image::ColorType::Rgba8);
    }

    #[test]
    fn avif_decode_applies_container_irot_and_exif_only_orientation() {
        if !crate::encode::avx2_available() {
            return;
        }
        let mut orient6_exif = Vec::new();
        orient6_exif.extend_from_slice(b"II\x2a\x00");
        orient6_exif.extend_from_slice(&8u32.to_le_bytes());
        orient6_exif.extend_from_slice(&1u16.to_le_bytes());
        orient6_exif.extend_from_slice(&0x0112u16.to_le_bytes());
        orient6_exif.extend_from_slice(&3u16.to_le_bytes());
        orient6_exif.extend_from_slice(&1u32.to_le_bytes());
        orient6_exif.extend_from_slice(&[6, 0, 0, 0]);
        orient6_exif.extend_from_slice(&0u32.to_le_bytes());

        // Asymmetric 32x16 image: top-left 8x8 quadrant is bright red, rest is blue.
        let mut raw_rgb = image::RgbImage::from_pixel(32, 16, image::Rgb([10, 20, 220]));
        for y in 0..8 {
            for x in 0..8 {
                raw_rgb.put_pixel(x, y, image::Rgb([230, 15, 15]));
            }
        }

        let encode_with_orient = |clear_transform_flags: bool| -> Vec<u8> {
            unsafe {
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
                if clear_transform_flags {
                    (*aimg).transformFlags = avifTransformFlag_AVIF_TRANSFORM_NONE as u32;
                }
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
            }
        };

        // 1. Standard libavif AVIF (has both irot.angle=3 and EXIF Orientation=6, plus mif1 compatible brand).
        let avif_irot = encode_with_orient(false);
        assert!(is_avif(&avif_irot));
        assert!(is_heif(&avif_irot));
        assert_eq!(probe_avif_dims(&avif_irot), Some((16, 32)));
        let (dec_irot, _, _) = decode_avif(&avif_irot, true).expect("decode irot AVIF");
        assert_eq!((dec_irot.width(), dec_irot.height()), (16, 32));
        // After 90° CW rotation, top-left red block (0..8, 0..8) moves to top-right (8..16, 0..8).
        let px_tr = dec_irot.to_rgb8().get_pixel(12, 4).0;
        let px_tl = dec_irot.to_rgb8().get_pixel(4, 4).0;
        assert!(px_tr[0] > 180 && px_tr[2] < 80, "top-right must be red after 90 CW, got {px_tr:?}");
        assert!(px_tl[2] > 180 && px_tl[0] < 80, "top-left must be blue after 90 CW, got {px_tl:?}");

        // 2. EXIF-only AVIF (Orientation=6 in Exif item, no irot box).
        let avif_exif_only = encode_with_orient(true);
        assert_eq!(probe_avif_dims(&avif_exif_only), Some((16, 32)));
        let (dec_exif, _, _) = decode_avif(&avif_exif_only, false).expect("decode exif-only AVIF");
        assert_eq!((dec_exif.width(), dec_exif.height()), (16, 32));
        let px_tr2 = dec_exif.to_rgb8().get_pixel(12, 4).0;
        assert!(px_tr2[0] > 180 && px_tr2[2] < 80, "exif-only AVIF must rotate 90 CW, got {px_tr2:?}");

        // 3. Container precedence: explicit irot(angle=0) overrides conflicting EXIF Orientation=6.
        let avif_irot0_precedence = unsafe {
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
            (*aimg).transformFlags = avifTransformFlag_AVIF_TRANSFORM_IROT as u32;
            (*aimg).irot.angle = 0;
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
        assert_eq!(probe_avif_dims(&avif_irot0_precedence), Some((32, 16)));
        let (dec_prec, _, _) =
            decode_avif(&avif_irot0_precedence, false).expect("decode irot0 precedence AVIF");
        assert_eq!((dec_prec.width(), dec_prec.height()), (32, 16));
        let px_tl3 = dec_prec.to_rgb8().get_pixel(4, 4).0;
        assert!(px_tl3[0] > 180 && px_tl3[2] < 80, "irot=0 must override EXIF 6 and stay unrotated, got {px_tl3:?}");
    }

    #[test]
    fn avif_orientation_dihedral_equivalence_and_borrowed_tiff_slice() {
        use image::metadata::Orientation;

        // Verify borrowed TIFF slice returns subslice into original buffer (zero-copy) for both
        // little-endian and big-endian TIFF headers with and without leading prefixes.
        let make_tiff = |orient: u16, little: bool| -> Vec<u8> {
            let mut b = Vec::new();
            if little {
                b.extend_from_slice(b"II\x2a\x00");
                b.extend_from_slice(&8u32.to_le_bytes());
                b.extend_from_slice(&1u16.to_le_bytes());
                b.extend_from_slice(&0x0112u16.to_le_bytes());
                b.extend_from_slice(&3u16.to_le_bytes());
                b.extend_from_slice(&1u32.to_le_bytes());
                b.extend_from_slice(&orient.to_le_bytes());
                b.extend_from_slice(&0u16.to_le_bytes());
                b.extend_from_slice(&0u32.to_le_bytes());
            } else {
                b.extend_from_slice(b"MM\x00\x2a");
                b.extend_from_slice(&8u32.to_be_bytes());
                b.extend_from_slice(&1u16.to_be_bytes());
                b.extend_from_slice(&0x0112u16.to_be_bytes());
                b.extend_from_slice(&3u16.to_be_bytes());
                b.extend_from_slice(&1u32.to_be_bytes());
                b.extend_from_slice(&orient.to_be_bytes());
                b.extend_from_slice(&0u16.to_be_bytes());
                b.extend_from_slice(&0u32.to_be_bytes());
            }
            b
        };

        for little in [true, false] {
            for orient in 1u16..=8 {
                let tiff = make_tiff(orient, little);
                let mut prefixed = b"Exif\0\0".to_vec();
                prefixed.extend_from_slice(&tiff);
                let borrowed = tiff_header_slice(&prefixed);
                assert_eq!(borrowed.as_ptr(), unsafe { prefixed.as_ptr().add(6) });
                assert_eq!(
                    avif_exif_orientation(&prefixed),
                    Orientation::from_exif(orient as u8),
                    "orient={orient} little={little}"
                );
            }
        }

        // Verify all 12 (irot, imir) container combinations match sequential ISO/IEC 23008-12
        // irot (CCW) then imir (axis 0 = flipv, axis 1 = fliph), and all 8 EXIF orientations
        // match reference pixels.
        let src = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(3, 2, |x, y| {
            image::Rgb([(x * 50 + 10) as u8, (y * 100 + 20) as u8, (x + y * 3) as u8])
        }));
        let irot_flag = avifTransformFlag_AVIF_TRANSFORM_IROT as u32;
        let imir_flag = avifTransformFlag_AVIF_TRANSFORM_IMIR as u32;

        for angle in 0u8..4 {
            for mirror in [None, Some(0u8), Some(1u8)] {
                let mut expected = match angle {
                    1 => src.rotate270(),
                    2 => src.rotate180(),
                    3 => src.rotate90(),
                    _ => src.clone(),
                };
                if let Some(axis) = mirror {
                    expected = if axis == 0 { expected.flipv() } else { expected.fliph() };
                }
                let flags = irot_flag | if mirror.is_some() { imir_flag } else { 0 };
                let got = apply_avif_orientation(
                    src.clone(),
                    flags,
                    angle,
                    mirror.unwrap_or(0),
                    Some(&make_tiff(6, true)),
                );
                assert_eq!(
                    got.to_rgb8().as_raw(),
                    expected.to_rgb8().as_raw(),
                    "container transform mismatch for angle={angle} mirror={mirror:?}"
                );
                assert_eq!((got.width(), got.height()), (expected.width(), expected.height()));
            }
        }

        for orient in 1u16..=8 {
            let expected = match orient {
                2 => src.fliph(),
                3 => src.rotate180(),
                4 => src.flipv(),
                5 => src.fliph().rotate270(),
                6 => src.rotate90(),
                7 => src.fliph().rotate90(),
                8 => src.rotate270(),
                _ => src.clone(),
            };
            let tiff = make_tiff(orient, true);
            let got = apply_avif_orientation(src.clone(), 0, 0, 0, Some(&tiff));
            assert_eq!(
                got.to_rgb8().as_raw(),
                expected.to_rgb8().as_raw(),
                "EXIF orientation mismatch for orient={orient}"
            );
            assert_eq!((got.width(), got.height()), (expected.width(), expected.height()));
        }
    }

    #[test]
    fn jxl_premultiplied_and_straight_alpha_decode_correctly() {
        let encode_jxl_alpha = |pixels: &[u8], channels: u32, premul: bool| -> Vec<u8> {
            unsafe {
                let enc = JxlEncoderCreate(std::ptr::null());
                assert!(!enc.is_null());
                let mut info = std::mem::zeroed::<JxlBasicInfo>();
                JxlEncoderInitBasicInfo(&mut info);
                info.xsize = 4;
                info.ysize = 4;
                info.bits_per_sample = 8;
                info.uses_original_profile = JXL_TRUE as i32;
                info.num_color_channels = if channels == 2 { 1 } else { 3 };
                info.num_extra_channels = 1;
                info.alpha_bits = 8;
                info.alpha_premultiplied = if premul { JXL_TRUE as i32 } else { JXL_FALSE as i32 };
                assert_eq!(JxlEncoderSetBasicInfo(enc, &info), JxlEncoderStatus_JXL_ENC_SUCCESS);
                let mut ce = std::mem::zeroed::<JxlColorEncoding>();
                JxlColorEncodingSetToSRGB(&mut ce, if channels == 2 { JXL_TRUE as i32 } else { JXL_FALSE as i32 });
                assert_eq!(JxlEncoderSetColorEncoding(enc, &ce), JxlEncoderStatus_JXL_ENC_SUCCESS);
                let settings = JxlEncoderFrameSettingsCreate(enc, std::ptr::null());
                assert!(!settings.is_null());
                assert_eq!(JxlEncoderSetFrameLossless(settings, JXL_TRUE as i32), JxlEncoderStatus_JXL_ENC_SUCCESS);
                let fmt = JxlPixelFormat {
                    num_channels: channels,
                    data_type: JxlDataType_JXL_TYPE_UINT8,
                    endianness: JxlEndianness_JXL_NATIVE_ENDIAN,
                    align: 0,
                };
                assert_eq!(
                    JxlEncoderAddImageFrame(settings, &fmt, pixels.as_ptr() as *const libc::c_void, pixels.len()),
                    JxlEncoderStatus_JXL_ENC_SUCCESS
                );
                JxlEncoderCloseInput(enc);
                let mut out = vec![0u8; 4096];
                let mut next = out.as_mut_ptr();
                let mut avail = out.len();
                assert_eq!(JxlEncoderProcessOutput(enc, &mut next, &mut avail), JxlEncoderStatus_JXL_ENC_SUCCESS);
                let written = out.len() - avail;
                out.truncate(written);
                JxlEncoderDestroy(enc);
                out
            }
        };

        // Premultiplied RGBA: straight (200, 100, 50, 128) -> premultiplied (~100, 50, 25, 128), plus (0, 0, 0, 0)
        let mut premul_rgba = Vec::new();
        for i in 0..16 {
            if i == 0 {
                premul_rgba.extend_from_slice(&[0u8, 0, 0, 0]);
            } else {
                premul_rgba.extend_from_slice(&[100u8, 50, 25, 128]);
            }
        }
        let premul_jxl = encode_jxl_alpha(&premul_rgba, 4, true);
        let (dec_premul, _, _) = JxlPrepared::prepare(&premul_jxl)
            .expect("prepare premul")
            .decode(false)
            .expect("decode premul");
        let rgba = dec_premul.to_rgba8();
        assert_eq!(rgba.get_pixel(0, 0).0, [0, 0, 0, 0]);
        let p = rgba.get_pixel(1, 0).0;
        assert_eq!(p[3], 128);
        assert!((p[0] as i32 - 199).abs() <= 2, "unpremultiplied R expected ~199, got {:?}", p);
        assert!((p[1] as i32 - 100).abs() <= 2, "unpremultiplied G expected ~100, got {:?}", p);
        assert!((p[2] as i32 - 50).abs() <= 2, "unpremultiplied B expected ~50, got {:?}", p);

        // Straight RGBA must remain bit-exact.
        let straight_rgba = [200u8, 100, 50, 128].repeat(16);
        let straight_jxl = encode_jxl_alpha(&straight_rgba, 4, false);
        let (dec_straight, _, _) = JxlPrepared::prepare(&straight_jxl)
            .expect("prepare straight")
            .decode(false)
            .expect("decode straight");
        assert_eq!(dec_straight.to_rgba8().get_pixel(0, 0).0, [200, 100, 50, 128]);

        // Premultiplied Gray+Alpha: premul (100, 128) -> straight (~199, 128)
        let premul_ga = [100u8, 128].repeat(16);
        let premul_ga_jxl = encode_jxl_alpha(&premul_ga, 2, true);
        let (dec_ga, _, _) = JxlPrepared::prepare(&premul_ga_jxl)
            .expect("prepare premul ga")
            .decode(false)
            .expect("decode premul ga");
        let ga = dec_ga.to_luma_alpha8();
        let gp = ga.get_pixel(0, 0).0;
        assert_eq!(gp[1], 128);
        assert!((gp[0] as i32 - 199).abs() <= 2, "unpremultiplied L expected ~199, got {:?}", gp);
    }

    #[test]
    fn native_codec_abi_and_versions_smoke() {
        assert_eq!(std::mem::size_of::<JxlBasicInfo>(), 204);
        let jxl_dec_v = unsafe { JxlDecoderVersion() };
        let jxl_enc_v = unsafe { JxlEncoderVersion() };
        assert_eq!(jxl_dec_v, jxl_enc_v);
        let avif_v = unsafe { std::ffi::CStr::from_ptr(avifVersion()).to_string_lossy().into_owned() };
        let heif = libheif_rs::LibHeif::new();
        let heif_v = heif.version();
        eprintln!(
            "LINKED_NATIVE_VERSIONS: jxl_dec={} jxl_enc={} avif={} heif={:?}",
            jxl_dec_v, jxl_enc_v, avif_v, heif_v
        );
        assert!(jxl_dec_v >= 11002);
        assert!(avif_v.starts_with("1.4."));
        assert!(heif_v[0] == 1 && heif_v[1] >= 23);
    }
}

