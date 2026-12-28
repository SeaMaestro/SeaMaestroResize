//! Source Reader handles only. A pending sample and the currently displayed
//! sample may coexist. Rust never retains an MF pointer after its owner drops.
use super::*;
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::ptr::NonNull;
use std::time::{Duration, Instant};

// A fast-start MP4 can have a complete sample index followed by only part
// of mdat. The Windows splitter still signals ENDOFSTREAM with S_OK. Inspect
// only top-level box headers on an early end, never the media payload.
pub(super) fn check_tail(path: &Path) -> Result<()> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if !["mp4", "m4v", "mov", "3gp", "3g2"]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
    {
        return Ok(());
    }
    let mut file = std::fs::File::open(fs_path(path))?;
    let len = file.metadata()?.len();
    let mut offset = 0;
    while len - offset >= 8 {
        check_cancel()?;
        offset = box_header(&mut file, offset, len)?.2;
    }
    Ok(())
}

// Skip payloads, including large mdat boxes. A child must fit inside its parent.
fn box_header(file: &mut fs::File, offset: u64, end: u64) -> Result<([u8; 4], u64, u64)> {
    use std::io::Read;
    ensure!(end.saturating_sub(offset) >= 8, "video · MP4 header");
    file.seek(SeekFrom::Start(offset))?;
    let mut header = [0; 8];
    file.read_exact(&mut header)?;
    let kind = header[4..].try_into().unwrap();
    let (size, min) = match u32::from_be_bytes(header[..4].try_into().unwrap()) {
        0 => (end - offset, 8),
        1 => {
            file.read_exact(&mut header)?;
            (u64::from_be_bytes(header), 16)
        }
        size => (u64::from(size), 8),
    };
    ensure!((min..=end-offset).contains(&size), "video · MP4 box at {offset} · EOF");
    Ok((kind, offset + min, offset + size))
}

// Optional menu hint only. Avoid opening a second decoder, scanning the media
// stream or trusting container metadata to decide when to stop conversion.
pub(crate) fn preview_duration(path: &Path) -> Option<i64> {
    use std::io::Read;
    let ext = path.extension()?.to_str()?;
    if !["mp4", "m4v", "mov", "3gp", "3g2"].iter().any(|e| ext.eq_ignore_ascii_case(e)) {
        return None;
    }
    local(path).ok()?;
    let mut file = fs::File::open(fs_path(path)).ok()?;
    let mut end = file.metadata().ok()?.len();
    let mut pos = 0;
    let mut movie = false;
    for _ in 0..128 {
        let (kind, payload, next) = box_header(&mut file, pos, end).ok()?;
        if !movie && &kind == b"moov" {
            movie = true;
            pos = payload;
            end = next;
            continue;
        }
        if movie && &kind == b"mvhd" {
            let mut buf = [0u8; 32];
            let n = (next - payload).min(32) as usize;
            file.read_exact(&mut buf[..n]).ok()?;
            let (i, length) = match buf[0] {
                0 if n >= 20 => (12, u64::from(u32::from_be_bytes(buf[16..20].try_into().ok()?))),
                1 if n >= 32 => (20, u64::from_be_bytes(buf[24..32].try_into().ok()?)),
                _ => return None,
            };
            if length == 0 || length == u64::MAX || (i == 12 && length == u64::from(u32::MAX)) {
                return None;
            }
            let scale = u32::from_be_bytes(buf[i..i+4].try_into().ok()?);
            let ticks = (u128::from(length) * SEC as u128).checked_div(u128::from(scale))?;
            return i64::try_from(ticks).ok().filter(|&t| t > 0);
        }
        pos = next;
    }
    None
}

#[derive(Default, Clone, Copy)]
#[repr(C)]
pub(super) struct Info {
    pub width: u32,
    pub height: u32,
    pub rotation: u32,
    pub par_x: u32,
    pub par_y: u32,
    matrix: u32,
    range: u32,
    transfer: u32,
    nv12: u32,
    pub duration: i64,
}

type Rows = unsafe extern "C" fn(*const c_void, u32, u32);
type Dispatch = unsafe extern "C" fn(Rows, *const c_void, u32, u32) -> i32;

// The bridge holds the packed input locked and a unique output buffer until
// this call returns. The context points to immutable layout and buffer
// addresses. Jobs read only the source and write disjoint [begin, end) rows.
unsafe extern "C" fn parallel_rows(run: Rows, ctx: *const c_void, w: u32, h: u32) -> i32 {
    use rayon::prelude::*;
    let addr = ctx as usize;
    // An unwind must never cross the ABI boundary or skip buffer unlock.
    std::panic::catch_unwind(|| {
        let jobs = stripes(w as usize * h as usize) as u32;
        if jobs == 1 {
            unsafe { run(ctx, 0, h) };
        } else {
            (0..jobs).into_par_iter().for_each(|j| unsafe {
                run(addr as *const c_void, h * j / jobs, h * (j + 1) / jobs)
            });
        }
    })
    .is_ok() as i32
}

extern "C" {
    fn sm_video_open(path: *const u16, reader: *mut *mut c_void, info: *mut Info) -> i32;
    fn sm_video_close(reader: *mut c_void) -> i32;
    fn sm_video_seek(reader: *mut c_void, time: i64) -> i32;
    fn sm_video_read(
        reader: *mut c_void,
        pts: *mut i64,
        duration: *mut i64,
        display: *mut Info,
    ) -> i32;
    fn sm_video_advance(reader: *mut c_void);
    fn sm_video_rgb(
        reader: *mut c_void,
        dst: *mut u8,
        len: usize,
        matrix_hint: u8,
        dispatch: Dispatch,
    ) -> i32;
}

pub(super) struct Source {
    handle: NonNull<c_void>,
    pub info: Info,
    matrix_hint: u8,
}

fn check(hr: i32) -> Result<()> {
    if hr as u32 == 0x8007007e {
        bail!("Windows Media Foundation · Media Feature Pack (Windows N)");
    }
    ensure!(hr >= 0, "Media Foundation · HRESULT 0x{hr:08X}");
    Ok(())
}

impl Source {
    pub fn open(path: &Path) -> Result<Self> {
        let path = fs_path(path);
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        ensure!(!wide.contains(&0), "NUL");
        wide.push(0);
        let mut h = std::ptr::null_mut();
        let mut info = Info::default();
        // The call consumes the string synchronously. Successful open transfers
        // exclusive ownership on this thread, including the COM apartment.
        check(unsafe { sm_video_open(wide.as_ptr(), &mut h, &mut info) })?;
        Ok(Self {
            handle: NonNull::new(h).context("Media Foundation")?,
            info,
            matrix_hint: if info.nv12 != 0 && info.matrix == 0 {
                super::matroska::matrix(&path)
            } else {
                0
            },
        })
    }

    pub fn seek(&mut self, time: i64) -> Result<()> {
        check(unsafe { sm_video_seek(self.handle.as_ptr(), time) })
    }

    pub fn read(&mut self) -> Result<Option<(i64, i64)>> {
        let started = Instant::now();
        let (mut pts, mut dur) = (0, 0);
        loop {
            check_cancel()?;
            ensure!(
                started.elapsed() < Duration::from_secs(30),
                "Media Foundation · ReadSample timeout"
            );
            match unsafe { sm_video_read(self.handle.as_ptr(), &mut pts, &mut dur, &mut self.info) }
            {
                0 => return Ok(Some((pts, dur))),
                1 => return Ok(None),
                2 | 3 => continue,
                hr => {
                    check(hr)?;
                    bail!("ReadSample {hr}");
                }
            }
        }
    }

    pub fn advance(&mut self) {
        unsafe { sm_video_advance(self.handle.as_ptr()) }
    }

    pub fn image(&mut self) -> Result<DynamicImage> {
        let i = self.info;
        let mut img = image::RgbImage::new(i.width, i.height);
        let bytes = img.as_mut();
        // The bridge validates the exact byte count before converting.
        check(unsafe {
            sm_video_rgb(
                self.handle.as_ptr(),
                bytes.as_mut_ptr(),
                bytes.len(),
                self.matrix_hint,
                parallel_rows,
            )
        })?;
        Ok(DynamicImage::ImageRgb8(img))
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        let hr = unsafe { sm_video_close(self.handle.as_ptr()) };
        if hr < 0 {
            let _ = writeln!(std::io::stderr(), "  Media Foundation · Flush 0x{hr:08X}");
        }
    }
}
