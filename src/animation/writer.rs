//! Write complete, composited frames.
use super::*;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{Scope, ScopedJoinHandle};

type Sink<'a> = &'a mut BufWriter<fs::File>;

pub(super) struct Writer<'a> {
    queue: SyncSender<Job>,
    writer: Option<ScopedJoinHandle<'a, Result<u32>>>,
    config: std::sync::Arc<Config>,
    parallel: bool,
}

type Stage<'a> = &'a mut (dyn FnMut(&[u8]) -> Result<()> + Send);

enum Output<'a> {
    Gif(gif::Encoder<Sink<'a>>),
    Files(Stage<'a>),
    Png(Box<png::Writer<Sink<'a>>>, Option<Vec<u8>>),
    WebP {
        out: Sink<'a>,
        alpha: bool,
        bytes: u64,
    },
}

enum Ready {
    Gif(gif::Frame<'static>),
    File(Vec<u8>),
    Png(RgbaImage, Delay),
    WebP(Vec<u8>, bool, u32, u32, Delay),
}

fn duration(d: Delay, unit: u64, max: u32) -> Result<u32> {
    let (n, q) = d.numer_denom_ms();
    let den = u64::from(q) * unit;
    let v = ((u64::from(n) + den / 2) / den).max(u64::from(n != 0));
    ensure!(
        v <= u64::from(max),
        "frame duration > {} ms",
        max as u64 * unit
    );
    Ok(v as u32)
}
fn seconds(d: Delay) -> Result<(u16, u16)> {
    let (n, q) = d.numer_denom_ms();
    let (mut a, mut b) = (u64::from(n), u64::from(q) * 1000);
    let (mut x, mut y) = (a, b);
    while y != 0 {
        (x, y) = (y, x % y);
    }
    a /= x;
    b /= x;
    ensure!(a <= 65535 * b, "APNG frame duration > 65535 s");
    if a > 65535 || b > 65535 {
        let scale = (65535 * b / a.max(1)).clamp(1, 65535);
        a = ((a * scale + b / 2) / b).max(1);
        b = scale;
    }
    Ok((a.try_into()?, b.try_into()?))
}
fn u24(v: u32) -> [u8; 3] {
    let [a, b, c, _] = v.to_le_bytes();
    [a, b, c]
}

#[test]
fn delay_bounds_and_transparent_palette_are_preserved() {
    for (n, d, expected) in [(0, 1, (0, 1)), (100, 1, (1, 10)), (1, 10_000, (1, 65535)),
                              (65535000, 1, (65535, 1)), (1000, 24, (1, 24))] {
        assert_eq!(seconds(Delay::from_numer_denom_ms(n, d)).unwrap(), expected);
    }
    assert!(seconds(Delay::from_numer_denom_ms(65535001, 1)).is_err());
    let mut rgba = RgbaImage::from_fn(257, 1, |x, _| {
        image::Rgba([x as u8, 160, 30, if x == 256 { 0 } else { 255 }])
    });
    let mut frame = gif::Frame::from_rgba_speed(257, 1, &mut rgba, 1);
    gif_transparency(&mut frame, &rgba);
    let clear = frame.transparent.unwrap();
    assert_eq!(frame.buffer[256], clear);
    assert!(!frame.buffer[..256].contains(&clear));
}

// Some readers clear a disposed frame to opaque black if that frame had
// no transparency index. A later Cut frame must be able to reveal the canvas.
fn gif_transparency(frame: &mut gif::Frame<'_>, rgba: &RgbaImage) {
    let palette = frame.palette.as_mut().expect("local GIF palette");
    let indices = frame.buffer.to_mut();
    let clear = if let Some(slot) = frame.transparent {
        slot
    } else if palette.len() < 3 * 256 {
        frame.transparent = Some((palette.len() / 3) as u8);
        palette.extend_from_slice(&[0; 3]);
        return;
    } else {
        let mut counts = [0u32; 256];
        for &idx in indices.iter() {
            counts[idx as usize] += 1;
        }
        (0..=255u8).min_by_key(|&i| counts[i as usize]).unwrap()
    };
    // At most one opaque palette entry needs remapping. Keep the binary
    // mask exact even when the quantizer merged a colour with transparency.
    let (colours, _) = palette.as_chunks::<3>();
    let colour = &colours[clear as usize];
    let nearest = colours
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != clear as usize)
        .min_by_key(|(_, rgb)| {
            rgb.iter()
                .zip(colour)
                .map(|(&a, &b)| (a as i32 - b as i32).pow(2))
                .sum::<i32>()
        })
        .map_or(0, |(idx, _)| idx as u8);
    for (idx, pixel) in indices.iter_mut().zip(rgba.pixels()) {
        if pixel[3] == 0 {
            *idx = clear;
        } else if *idx == clear {
            *idx = nearest;
        }
    }
    // Grayscale ramps can be mistaken for plain luminance by GIF readers,
    // losing the alpha index. Only the unused RGB of that index changes.
    let offset = clear as usize * 3;
    palette[offset..offset + 3].fill(u8::from(clear == 0));
    frame.transparent = Some(clear);
}

// Keep disposal, palette sampling and frame order identical to serial encoding.
// Release permits on the writer thread, even while the next source waits for RAM.
enum Job {
    Parallel(Receiver<Result<(Ready, MemPermit<'static>)>>),
    Canvas(RgbaImage, Delay, MemPermit<'static>),
    Inline(DynamicImage, Delay, SyncSender<()>),
    Drain(SyncSender<()>),
}

fn prepare_gif(mut rgba: RgbaImage, delay: Delay) -> Result<gif::Frame<'static>> {
    let (w, h) = rgba.dimensions();
    for pixel in rgba.pixels_mut() {
        if pixel[3] < 128 {
            pixel.0 = [0; 4];
        } else {
            pixel[3] = 255;
        }
    }
    let mut frame = gif::Frame::from_rgba_speed(w as u16, h as u16, &mut rgba, 1);
    gif_transparency(&mut frame, &rgba);
    frame.delay = duration(delay, 10, 65535)? as u16;
    frame.dispose = gif::DisposalMethod::Background;
    frame.make_lzw_pre_encoded();
    Ok(frame)
}

fn prepare(img: DynamicImage, delay: Delay, c: &Config) -> Result<Ready> {
    if c.motion.frames {
        return Ok(Ready::File(encode_to_vec(&img, c, None, None)?));
    }
    if c.format == WebP && c.motion.video.enabled && img.as_rgb8().is_some() {
        return Ok(Ready::WebP(encode_to_vec(&img, c, None, None)?, false, img.width(), img.height(), delay));
    }
    let rgba = img.into_rgba8();
    Ok(match c.format {
        Gif => Ready::Gif(prepare_gif(rgba, delay)?),
        Png => Ready::Png(rgba, delay),
        WebP => {
            let (w, h) = rgba.dimensions();
            let alpha = rgba.pixels().any(|p| p[3] < 255);
            let bytes = encode_to_vec(&DynamicImage::ImageRgba8(rgba), c, None, None)?;
            Ready::WebP(bytes, alpha, w, h, delay)
        }
        _ => unreachable!(),
    })
}

pub(super) fn set_repeat<W: Write>(enc: &mut gif::Encoder<W>, plays: u32) -> Result<()> {
    match plays {
        0 => enc.set_repeat(gif::Repeat::Infinite)?,
        1 => {}
        n => enc.set_repeat(gif::Repeat::Finite((n - 1).try_into()?))?,
    }
    Ok(())
}

impl<'a> Writer<'a> {
    pub(super) fn new(
        out: Sink<'a>,
        scope: &'a Scope<'a, '_>,
        (w, h): (u32, u32),
        c: &Config,
        count: Option<u32>,
        plays: u32,
        progress: Option<ProgressBar>,
    ) -> Result<Self> {
        ensure!(w > 0 && h > 0 && w <= 32768 && h <= 32768, "{w}×{h}");
        let max_plays = match c.format { Gif => 65_536, WebP => 65_535, _ => u32::MAX };
        ensure!(plays <= max_plays, "{} · {} · --loop {plays} > {max_plays} → --loop 0…65535", label(c.lang), c.format.extension());
        let output = match c.format {
            Gif => {
                let mut enc = gif::Encoder::new(out, w as u16, h as u16, &[])?;
                set_repeat(&mut enc, plays)?;
                Output::Gif(enc)
            }
            Png => {
                let mut enc = png::Encoder::new(out, w, h);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                // Video is sampled in one pass. Its final count is known only
                // at EOS, after coalescing identical displays. Patch acTL on
                // the staged file after joining and checking the writer.
                enc.set_animated(count.unwrap_or(i32::MAX as u32), plays)?;
                enc.validate_sequence(count.is_some());
                if count.is_none() { enc.set_compression(png::Compression::Fast); }
                Output::Png(Box::new(enc.write_header()?), count.is_none().then(Vec::new))
            }
            WebP => {
                ensure!(w <= 16383 && h <= 16383, "WebP 16383×16383");
                out.write_all(b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x12\0\0\0")?;
                out.write_all(&u24(w - 1))?;
                out.write_all(&u24(h - 1))?;
                out.write_all(b"ANIM\x06\0\0\0\0\0\0\0")?;
                out.write_all(&u16::try_from(plays)?.to_le_bytes())?;
                Output::WebP {
                    out,
                    alpha: false,
                    bytes: 44,
                }
            }
            _ => unreachable!(),
        };
        Self::start(scope, output, c, progress, count)
    }

    pub(super) fn files(
        scope: &'a Scope<'a, '_>, stage: Stage<'a>, c: &Config, progress: Option<ProgressBar>, count: u32,
    ) -> Result<Self> {
        Self::start(scope, Output::Files(stage), c, progress, Some(count))
    }

    fn start(
        scope: &'a Scope<'a, '_>, mut output: Output<'a>, c: &Config, progress: Option<ProgressBar>, count: Option<u32>,
    ) -> Result<Self> {
        let config = std::sync::Arc::new(c.clone());
        let inline = config.clone();
        let threads = rayon::current_num_threads();
        #[cfg(windows)]
        let threads = process_cpu_mask().map_or(threads, |mask| threads.min(mask.count_ones() as usize));
        let slots = threads.saturating_sub(1).min(7);
        if c.profile { eprintln!("  frame_queue_slots={slots}"); }
        let (queue, jobs) = mpsc::sync_channel(slots);
        let writer = std::thread::Builder::new().spawn_scoped(scope, move || {
            let max = count.unwrap_or(i32::MAX as u32);
            let mut written = 0;
            for job in jobs {
                match job {
                    Job::Drain(done) => {
                        let _ = done.send(());
                        continue;
                    }
                    _ if written >= max => bail!("frames > {max}"),
                    _ if inline.motion.video.enabled && video::cancelled() => bail!("Ctrl+C"),
                    Job::Parallel(frame) => {
                        let (ready, _permit) = frame.recv()??;
                        output.write(ready)?;
                    }
                    Job::Canvas(rgba, delay, _permit) => output.write(Ready::Png(rgba, delay))?,
                    Job::Inline(img, delay, done) => {
                        output.write(prepare(img, delay, &inline)?)?;
                        let _ = done.send(());
                    }
                }
                written += 1;
                if let Some(bar) = &progress { bar.inc(1); }
            }
            ensure!(written > 0 && count.is_none_or(|n| n == written), "frames {written}/{max}");
            output.finish()?;
            Ok(written)
        })?;
        Ok(Self { queue, writer: Some(writer), config, parallel: slots > 0 })
    }

    pub(super) fn frame(&mut self, img: DynamicImage, delay: Delay) -> Result<()> {
        let (w, h) = (img.width(), img.height());
        let pixels = u64::from(w) * u64::from(h);
        let need = encode_need_for(w, h, self.config.format).max(pixels * 20);
        let budget = mem_budget();
        if pixels >= 65_536 && self.parallel
            && need <= budget.total() / 4 && budget.try_acquire(need)
        {
            let permit = MemPermit { budget, need };
            if self.config.format == Png && !self.config.motion.frames {
                if self.queue.send(Job::Canvas(img.into_rgba8(), delay, permit)).is_err() {
                    return self.writer_error();
                }
                return Ok(());
            }
            let (send, frame) = mpsc::sync_channel(1);
            if self.queue.send(Job::Parallel(frame)).is_err() {
                return self.writer_error();
            }
            let c = self.config.clone();
            rayon::spawn_fifo(move || {
                let _ = send.send(run_safely(|| Ok((prepare(img, delay, &c)?, permit))));
            });
        } else {
            let (done, wait) = mpsc::sync_channel(0);
            if self.queue.send(Job::Inline(img, delay, done)).is_err() || wait.recv().is_err() {
                return self.writer_error();
            }
        }
        Ok(())
    }

    pub(super) fn drain(&mut self) -> Result<()> {
        let (done, wait) = mpsc::sync_channel(0);
        if self.queue.send(Job::Drain(done)).is_err() || wait.recv().is_err() {
            return self.writer_error();
        }
        Ok(())
    }

    fn writer_error(&mut self) -> Result<()> {
        self.writer.take().context("frame writer")?.join()
            .map_err(|e| anyhow::anyhow!("{}", panic_message(e)))??;
        anyhow::bail!("frame writer closed before accepting all frames")
    }

    pub(super) fn finish(self) -> Result<()> {
        self.finish_count().map(|_| ())
    }

    pub(super) fn finish_count(self) -> Result<u32> {
        drop(self.queue);
        self.writer.context("frame writer")?.join().map_err(|e| anyhow::anyhow!("{}", panic_message(e)))?
    }
}

impl Output<'_> {
    fn write(&mut self, frame: Ready) -> Result<()> {
        match (self, frame) {
            (Self::Gif(enc), Ready::Gif(frame)) => enc.write_lzw_pre_encoded_frame(&frame)?,
            (Self::Files(stage), Ready::File(bytes)) => stage(&bytes)?,
            (Self::Png(enc, canvas), Ready::Png(mut rgba, delay)) => {
                // Video supplies opaque frames. After the full first image,
                // transparent pixels keep precisely the previous RGB value.
                if let Some(previous) = canvas {
                    if previous.is_empty() {
                        previous.extend_from_slice(&rgba);
                    } else {
                        ensure!(previous.len() == rgba.len(), "APNG canvas");
                        enc.set_blend_op(png::BlendOp::Over)?;
                        for (old, new) in previous.chunks_exact_mut(4).zip(rgba.chunks_exact_mut(4)) {
                            if old == new { new.fill(0); } else { old.copy_from_slice(new); }
                        }
                    }
                }
                let (n, d) = seconds(delay)?;
                enc.set_frame_delay(n, d)?;
                enc.write_image_data(&rgba)?;
            }
            (Self::WebP { out, alpha, bytes: total }, Ready::WebP(bytes, has_alpha, w, h, delay)) => {
                *alpha |= has_alpha;
                let chunks = bytes.get(12..).context("WebP RIFF")?;
                let data = if chunks.starts_with(b"VP8X") {
                    chunks.get(18..).context("WebP VP8X")?
                } else {
                    chunks
                };
                ensure!(
                    data.starts_with(b"ALPH")
                        || data.starts_with(b"VP8L")
                        || data.starts_with(b"VP8 "),
                    "WebP ANMF"
                );
                *total += 24 + data.len() as u64;
                ensure!(*total < u64::from(u32::MAX), "WebP > 4 GiB");
                out.write_all(b"ANMF")?;
                out.write_all(&u32::try_from(16 + data.len())?.to_le_bytes())?;
                out.write_all(&[0; 6])?;
                out.write_all(&u24(w - 1))?;
                out.write_all(&u24(h - 1))?;
                out.write_all(&u24(duration(delay, 1, 0xffffff)?))?;
                out.write_all(&[2])?; // overwrite, including transparent pixels
                out.write_all(data)?;
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    fn finish(self) -> Result<()> {
        match self {
            Self::Gif(enc) => { enc.into_inner()?; }
            Self::Files(_) => {}
            Self::Png(enc, _) => enc.finish()?,
            Self::WebP { out, alpha, bytes } => {
                ensure!(out.stream_position()? == bytes, "WebP RIFF size");
                let size = u32::try_from(out.stream_position()? - 8)?;
                out.seek(SeekFrom::Start(4))?;
                out.write_all(&size.to_le_bytes())?;
                if !alpha {
                    out.seek(SeekFrom::Start(20))?;
                    out.write_all(&[2])?;
                }
            }
        }
        Ok(())
    }
}
