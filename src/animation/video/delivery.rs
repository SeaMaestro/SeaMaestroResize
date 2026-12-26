//! Ordered output for a stream whose last frame and duration are unknown.
use super::*;
use image::RgbImage;
use std::io::Read;

pub(super) enum Delivery<'a> {
    Gif(Box<palette::Stream<&'a mut BufWriter<fs::File>>>),
    Modern {
        writer: Writer<'a>,
        pending: Option<(RgbImage, u64)>,
        frames: u32,
        sent: u64,
    },
}

fn send(
    writer: &mut Writer<'_>,
    frames: &mut u32,
    sent: &mut u64,
    image: RgbImage,
    mut ms: u64,
) -> Result<()> {
    // All integer millisecond delays up to 65535 are exactly representable
    // in both formats. Don't leave a final piece shorter than 20 ms.
    while ms > 0 {
        check_cancel()?;
        let part = if ms > 65535 { 65535.min(ms - 20) } else { ms };
        let delay = Delay::from_numer_denom_ms(part as u32, 1);
        *frames = frames.checked_add(1).context("video frames")?;
        *sent = sent.checked_add(part).context("video duration")?;
        if part == ms {
            return writer.frame(DynamicImage::ImageRgb8(image), delay);
        }
        writer.frame(DynamicImage::ImageRgb8(image.clone()), delay)?;
        ms -= part;
    }
    Ok(())
}

impl<'a> Delivery<'a> {
    pub fn new(
        out: &'a mut BufWriter<fs::File>,
        scope: &'a std::thread::Scope<'a, '_>,
        dims: (u32, u32),
        c: &Config,
        depth: usize,
    ) -> Result<Self> {
        let plays = c.motion.plays.unwrap_or(0);
        if c.format == Gif {
            let mut stream = palette::Stream::new(out, dims, plays);
            stream.profile = c.profile;
            stream.depth = depth;
            return Ok(Self::Gif(Box::new(stream)));
        }
        Ok(Self::Modern {
            writer: Writer::new(out, scope, dims, c, None, u32::from(plays), None)?,
            pending: None,
            frames: 0,
            sent: 0,
        })
    }

    pub fn push(&mut self, image: RgbImage, duration: u64, next: &RgbImage) -> Result<()> {
        match self {
            Self::Gif(stream) => stream.push_ahead(image.as_raw(), duration, Some(next.as_raw())),
            Self::Modern {
                writer,
                pending,
                frames,
                sent,
            } => {
                if let Some((prev, delay)) = pending {
                    if *prev == image {
                        *delay += duration;
                        return Ok(());
                    }
                }
                if let Some((previous, delay)) = pending.replace((image, duration)) {
                    send(writer, frames, sent, previous, delay)?;
                }
                Ok(())
            }
        }
    }

    pub fn finish(
        self,
        short: Option<RgbImage>,
        last: RgbImage,
        mut remaining: u64,
        elapsed: u64,
    ) -> Result<u64> {
        match self {
            Self::Gif(mut stream) => {
                finish_tail(&mut stream, short, last, remaining, elapsed)?;
                stream.finish(elapsed)
            }
            Self::Modern {
                mut writer,
                pending,
                mut frames,
                mut sent,
            } => {
                if let Some((previous, mut delay)) = pending {
                    if previous == last || delay + remaining < 40 {
                        delay += remaining;
                        remaining = 0;
                    } else if (1..20).contains(&remaining) {
                        delay -= 20 - remaining;
                        remaining = 20;
                    }
                    send(&mut writer, &mut frames, &mut sent, previous, delay)?;
                }
                send(&mut writer, &mut frames, &mut sent, last, remaining)?;
                let written = writer.finish_count()?;
                ensure!(
                    written == frames && sent == elapsed,
                    "video · {written}/{frames} · {sent}/{elapsed} ms"
                );
                Ok(u64::from(written))
            }
        }
    }
}

// The video encoder emits only IHDR before acTL. Fail closed if a future
// encoder inserts another chunk instead of writing at an assumed offset.
pub(super) fn finish_png(
    out: &mut BufWriter<fs::File>,
    path: &Path,
    count: u64,
    plays: u16,
) -> Result<()> {
    let mut header = [0u8; 53];
    fs::File::open(fs_path(path))?.read_exact(&mut header)?;
    ensure!(
        &header[33..41] == b"\0\0\0\x08acTL"
            && header[41..45] == i32::MAX.to_be_bytes()
            && header[45..49] == u32::from(plays).to_be_bytes()
            && header[49..] == crc32fast::hash(&header[37..49]).to_be_bytes(),
        "APNG · acTL"
    );
    header[41..45].copy_from_slice(&i32::try_from(count)?.to_be_bytes());
    let crc = crc32fast::hash(&header[37..49]);
    out.seek(SeekFrom::Start(41))?;
    out.write_all(&header[41..49])?;
    out.write_all(&crc.to_be_bytes())?;
    out.flush()?;
    Ok(())
}
