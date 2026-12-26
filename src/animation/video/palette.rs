//! Quantize before comparing with the GIF canvas. A local colour table only
//! applies to one image, even when several images reuse the same mapping.
use super::*;
use gif::{DisposalMethod, Encoder, Frame};

type Rgb = [u8; 3];

// Compact RGB histogram. Retain centroids rather than the bin corners.
fn bin([r, g, b]: Rgb) -> usize {
    ((r as usize >> 3) << 10) | ((g as usize >> 3) << 5) | (b as usize >> 3)
}

#[derive(Default, Clone)]
struct Point {
    n: u32,
    sum: [u64; 3],
}

impl Point {
    fn color(&self) -> Rgb {
        self.sum
            .map(|v| ((v + u64::from(self.n) / 2) / u64::from(self.n)) as u8)
    }
}

struct Bucket {
    start: usize,
    end: usize,
    color: Rgb,
    axis: usize,
    score: f64,
}

fn bucket(points: &[Point], start: usize, end: usize) -> Bucket {
    let mut total = Point::default();
    let mut sum2 = [0f64; 3];
    let mut lo = [255; 3];
    let mut hi = [0; 3];
    for p in &points[start..end] {
        total.n += p.n;
        for (j, v) in p.color().into_iter().enumerate() {
            total.sum[j] += p.sum[j];
            sum2[j] += (v as f64).powi(2) * p.n as f64;
            lo[j] = lo[j].min(v);
            hi[j] = hi[j].max(v);
        }
    }
    let mut best = Bucket {
        start,
        end,
        color: total.color(),
        axis: 0,
        score: 0.,
    };
    for j in 0..3 {
        let span = f64::from(hi[j] - lo[j]);
        // The span term gives a sparse but distinct accent a chance against
        // the millions of near-identical pixels of an application window.
        let spread = (sum2[j] - (total.sum[j] as f64).powi(2) / total.n as f64).max(0.);
        let score = span * spread.sqrt();
        if score > best.score {
            best.score = score;
            best.axis = j;
        }
    }
    best
}

// A lookup stripe needs a small cache, much less than a histogram.
// Give dense phone images a chance to use several cores even after resize.
fn map_stripes(pixels: usize) -> usize {
    (pixels / 32768).clamp(1, rayon::current_num_threads().min(8))
}

pub(super) fn extra_bytes(pixels: usize) -> u64 {
    let histogram = (1 << 15) * std::mem::size_of::<Point>();
    let cache = 65536 * std::mem::size_of::<u32>();
    ((stripes(pixels) - 1) * histogram
        + (map_stripes(pixels) - 1) * cache
        + map_stripes(pixels) * 32 * std::mem::size_of::<[[i32; 8]; 4]>()
        + pixels.div_ceil(BLOCK) * std::mem::size_of::<Block>()) as u64
}

fn histogram(rgb: &[Rgb]) -> Vec<Point> {
    let mut histogram = vec![Point::default(); 1 << 15];
    for &p in rgb {
        let v = &mut histogram[bin(p)];
        v.n += 1;
        for (sum, c) in v.sum.iter_mut().zip(p) {
            *sum += u64::from(c);
        }
    }
    histogram
}

fn table(rgb: &[Rgb]) -> Vec<Rgb> {
    let n = stripes(rgb.len());
    let mut histogram = if n == 1 {
        histogram(rgb)
    } else {
        // Add integer counts and sums before any rounding or palette splits.
        rgb.par_chunks(rgb.len().div_ceil(n))
            .map(histogram)
            .reduce_with(|mut a, b| {
                for (p, q) in a.iter_mut().zip(&b) {
                    p.n += q.n;
                    for j in 0..3 {
                        p.sum[j] += q.sum[j];
                    }
                }
                a
            })
            .unwrap()
    };
    histogram.retain(|v| v.n > 0);
    if histogram.len() <= 256 {
        return histogram.iter().map(Point::color).collect();
    }
    let mut boxes = vec![bucket(&histogram, 0, histogram.len())];
    while boxes.len() < 256 {
        let Some((idx, b)) = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.end - b.start > 1)
            .max_by(|a, b| a.1.score.total_cmp(&b.1.score))
        else {
            break;
        };
        let (start, end, axis) = (b.start, b.end, b.axis);
        let slice = &mut histogram[start..end];
        slice.sort_unstable_by_key(|v| v.color()[axis]);
        // Split at the minimum within-class variance on the selected axis.
        let (mut count, mut sum) = (0f64, 0f64);
        for p in slice.iter() {
            count += p.n as f64;
            sum += p.sum[axis] as f64;
        }
        let (mut n, mut s, mut best, mut cut) = (0f64, 0f64, -1f64, start + 1);
        for (i, p) in slice[..slice.len() - 1].iter().enumerate() {
            n += p.n as f64;
            s += p.sum[axis] as f64;
            let v = (count * s - n * sum).powi(2) / (n * (count - n));
            if v > best {
                best = v;
                cut = start + i + 1;
            }
        }
        boxes[idx] = bucket(&histogram, start, cut);
        boxes.push(bucket(&histogram, cut, end));
    }
    boxes.into_iter().map(|b| b.color).collect()
}

fn distance(a: Rgb, b: Rgb) -> u32 {
    let d = |i: usize| (i32::from(a[i]) - i32::from(b[i])).unsigned_abs().pow(2);
    2 * d(0) + 3 * d(1) + d(2)
}

const BLOCK: usize = 64;

// Exact statistics for the indices already stored in this block. Even the
// worst sum (64 * 6 * 255²) fits in u32. No hashes or fuzzy comparisons.
#[derive(Clone, Copy, Default)]
struct Block {
    error: u32,
    bad: u8,
    reuse: bool,
}

pub(super) fn spare_bytes(pixels: usize) -> u64 {
    (pixels + pixels.div_ceil(BLOCK) * std::mem::size_of::<Block>()) as u64
}

// For a fixed query, the squared length of the query is constant across
// colours. Precompute |c|² and evaluate |c|² - 2 p·c in weighted RGB,
// in eight independent lanes. The low byte breaks ties by original index.
// Absolute scores are at most 6 * 255² * 256 + 255, within i32.
#[derive(Clone)]
struct Lookup {
    keys: Vec<u32>,
    groups: Vec<[[i32; 8]; 4]>,
}

impl Lookup {
    fn reset(&mut self, colors: &[Rgb]) {
        self.keys.fill(0);
        self.keys[0] = u32::MAX; // RGB zero hashes to zero.
        self.groups.clear();
        for (i, group) in colors.as_chunks::<8>().0.iter().enumerate() {
            let mut v = [[0; 8]; 4];
            for (j, &c) in group.iter().enumerate() {
                v[0][j] = distance(c, [0; 3]) as i32 * 256 + (8 * i + j) as i32;
                for k in 0..3 {
                    v[k + 1][j] = i32::from(c[k]);
                }
            }
            self.groups.push(v);
        }
    }

    fn nearest(&self, colors: &[Rgb], p: Rgb) -> u8 {
        let [r, g, b] = p.map(i32::from);
        let mut minima = [i32::MAX; 8];
        for v in &self.groups {
            for (j, m) in minima.iter_mut().enumerate() {
                let dot = v[1][j] * (r * 2) + v[2][j] * (g * 3) + v[3][j] * b;
                *m = (*m).min(v[0][j] - dot * 512);
            }
        }
        let mut best = minima.into_iter().min().unwrap();
        let offset = self.groups.len() * 8;
        if offset < colors.len() {
            let norm = distance(p, [0; 3]) as i32;
            for (i, &v) in colors[offset..].iter().enumerate() {
                best = best.min((distance(p, v) as i32 - norm) * 256 + (offset + i) as i32);
            }
        }
        best as u8
    }
}

struct Palette {
    blocks: Vec<Block>,
    colors: Vec<Rgb>,
    // Cache by full RGB with bounded storage. A collision is a miss.
    lookup: Vec<Lookup>,
}

impl Palette {
    fn new(pixels: usize) -> Self {
        Self {
            colors: Vec::new(),
            blocks: vec![Block::default(); pixels.div_ceil(BLOCK)],
            lookup: vec![
                Lookup {
                    keys: vec![0; 65536],
                    groups: Vec::with_capacity(32)
                };
                map_stripes(pixels)
            ],
        }
    }
    fn reset(&mut self, colors: Vec<Rgb>) {
        self.colors = colors;
        self.blocks.fill(Block::default());
        for cache in &mut self.lookup {
            cache.reset(&self.colors);
        }
    }
    #[inline]
    fn index(colors: &[Rgb], lookup: &mut Lookup, p: Rgb) -> u8 {
        let key = u32::from_be_bytes([p[0], p[1], p[2], 0]);
        let slot = ((key >> 8).wrapping_mul(0x9e3779b1) >> 16) as usize;
        let hit = lookup.keys[slot];
        if hit & !255 == key {
            return hit as u8;
        }
        let best = lookup.nearest(colors, p);
        lookup.keys[slot] = key | u32::from(best);
        best
    }

    // Both frames are already live in the timing lookahead. Retain only
    // the equality flag. A palette reset invalidates every flag.
    fn compare(&mut self, bytes: &[u8], next: &[u8]) {
        let chunk = self.blocks.len().div_ceil(self.lookup.len());
        self.blocks
            .par_chunks_mut(chunk)
            .zip(bytes.par_chunks(chunk * BLOCK * 3))
            .zip(next.par_chunks(chunk * BLOCK * 3))
            .for_each(|((blocks, left), right)| {
                for ((b, a), c) in blocks
                    .iter_mut()
                    .zip(left.chunks(3 * BLOCK))
                    .zip(right.chunks(3 * BLOCK))
                {
                    b.reuse = a == c;
                }
            });
    }

    fn map(&mut self, rgb: &[Rgb], indices: &mut [u8]) -> (u64, usize) {
        let colors = &self.colors;
        if self.lookup.len() == 1 {
            return Self::map_stripe(colors, &mut self.lookup[0], rgb, indices, &mut self.blocks);
        }
        let chunk = self.blocks.len().div_ceil(self.lookup.len());
        rgb.par_chunks(chunk * BLOCK)
            .zip(indices.par_chunks_mut(chunk * BLOCK))
            .zip(self.blocks.par_chunks_mut(chunk))
            .zip(self.lookup.par_iter_mut())
            .map(|(((pixels, dst), blocks), cache)| {
                Self::map_stripe(colors, cache, pixels, dst, blocks)
            })
            .reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    }

    fn map_stripe(
        colors: &[Rgb],
        cache: &mut Lookup,
        rgb: &[Rgb],
        indices: &mut [u8],
        blocks: &mut [Block],
    ) -> (u64, usize) {
        let mut error = 0u64;
        let mut worst = 0;
        let mut prev = None;
        for ((b, src), dest) in blocks
            .iter_mut()
            .zip(rgb.chunks(BLOCK))
            .zip(indices.chunks_mut(BLOCK))
        {
            if !b.reuse {
                let mut sum = 0;
                let mut bad = 0;
                for (&p, i) in src.iter().zip(dest) {
                    *i = match prev {
                        Some((q, n)) if p == q => n,
                        _ => {
                            let n = Self::index(colors, cache, p);
                            prev = Some((p, n));
                            n
                        }
                    };
                    let d = distance(p, colors[*i as usize]);
                    sum += d;
                    bad += u8::from(d > 6 * 32 * 32);
                }
                b.error = sum;
                b.bad = bad;
            }
            error += u64::from(b.error);
            worst += usize::from(b.bad);
        }
        (error, worst)
    }
}

fn exact_table(rgb: &[Rgb]) -> Option<Vec<Rgb>> {
    let mut colors = HashSet::with_capacity(257);
    let mut prev = None;
    for &p in rgb {
        if Some(p) != prev {
            colors.insert(p);
            if colors.len() > 256 {
                return None;
            }
            prev = Some(p);
        }
    }
    let mut list: Vec<_> = colors.into_iter().collect();
    list.sort_unstable();
    Some(list)
}

struct Changes {
    bounds: [usize; 4],
    used: [bool; 256],
    changed: usize,
}

// Only immutable patch pixels go to Rayon. Delays remain adjustable in
// display order (identical frames, short tail, and very long holds).
type Compressed = (Frame<'static>, Duration);

enum Lzw {
    Ready(Compressed),
    Worker(std::sync::mpsc::Receiver<Result<Compressed>>),
}

impl Lzw {
    fn start(mut frame: Frame<'static>, parallel: bool, profile: bool) -> Self {
        let large = frame.buffer.len() >= 32768;
        let encode = move || {
            let mut time = Duration::ZERO;
            measured(profile, &mut time, || frame.make_lzw_pre_encoded());
            (frame, time)
        };
        if parallel && large {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            rayon::spawn_fifo(move || {
                let _ = tx.send(run_safely(|| Ok(encode())));
            });
            Self::Worker(rx)
        } else {
            Self::Ready(encode())
        }
    }

    fn finish(self) -> Result<Compressed> {
        match self {
            Self::Ready(result) => Ok(result),
            Self::Worker(rx) => rx.recv().context("GIF compression")?,
        }
    }
}

pub(super) struct Stream<W: Write> {
    pub(super) profile: bool,
    trials: u64,
    rejected: u64,
    reused: u64,
    quantize: Duration,
    delta: Duration,
    encode: Duration,
    sink: Option<W>,
    encoder: Option<Encoder<W>>,
    plays: u16,
    width: u16,
    height: u16,
    global: Vec<Rgb>,
    palette: Palette,
    canvas: Vec<Rgb>,
    indices: Vec<u8>,
    spare: (Vec<u8>, Vec<Block>),
    queue: std::collections::VecDeque<(Lzw, u64)>,
    pub(super) depth: usize,
    wait: Duration,
    written: u64,
    count: u64,
}

impl<W: Write + Send> Stream<W> {
    pub fn new(sink: W, (width, height): (u32, u32), plays: u16) -> Self {
        Self {
            profile: false,
            trials: 0,
            rejected: 0,
            reused: 0,
            quantize: Duration::ZERO,
            delta: Duration::ZERO,
            encode: Duration::ZERO,
            sink: Some(sink),
            encoder: None,
            plays,
            width: width as u16,
            height: height as u16,
            global: Vec::new(),
            palette: Palette::new(width as usize * height as usize),
            canvas: vec![[0; 3]; width as usize * height as usize],
            indices: vec![0; width as usize * height as usize],
            spare: Default::default(),
            queue: std::collections::VecDeque::new(),
            depth: 1,
            wait: Duration::ZERO,
            written: 0,
            count: 0,
        }
    }

    fn flush_frame(&mut self) -> Result<()> {
        let (job, mut ticks) = self.queue.pop_front().context("GIF queue")?;
        let (mut f, elapsed) = measured(self.profile, &mut self.wait, || job.finish())?;
        self.encode += elapsed;
        let enc = self.encoder.as_mut().context("GIF header")?;
        while ticks > 0 {
            check_cancel()?;
            let mut delay = ticks.min(u64::from(u16::MAX));
            if ticks == delay + 1 {
                delay -= 1;
            }
            f.delay = delay as u16;
            measured(self.profile, &mut self.encode, || {
                enc.write_lzw_pre_encoded_frame(&f)
            })?;
            self.count += 1;
            self.written += delay;
            ticks -= delay;
        }
        Ok(())
    }

    // Keep the old indices and their exact error sums together. The extra
    // buffers are budgeted with the queue and allocated only on a trial.
    fn swap_mapping(&mut self) {
        self.spare.0.resize(self.indices.len(), 0);
        self.spare
            .1
            .resize(self.palette.blocks.len(), Block::default());
        std::mem::swap(&mut self.indices, &mut self.spare.0);
        std::mem::swap(&mut self.palette.blocks, &mut self.spare.1);
    }

    fn try_palette(&mut self, rgb: &[Rgb], candidate: Vec<Rgb>, error: u64, bad: usize) {
        self.trials += 1;
        if candidate == self.palette.colors {
            self.rejected += 1;
            return;
        }
        if self.depth > 1 {
            self.swap_mapping();
        }
        let old = std::mem::take(&mut self.palette.colors);
        self.palette.reset(candidate);
        let (next, next_bad) = self.palette.map(rgb, &mut self.indices);
        if next >= error && next_bad >= bad {
            self.rejected += 1;
            self.palette.reset(old);
            if self.depth > 1 {
                self.swap_mapping();
            } else {
                self.palette.map(rgb, &mut self.indices);
            }
        }
    }

    fn analyze(&mut self, rgb: &[Rgb]) -> Result<Changes> {
        let start = self.profile.then(Instant::now);
        let first = self.encoder.is_none();
        if first {
            self.palette
                .reset(exact_table(rgb).unwrap_or_else(|| table(rgb)));
            self.global = self.palette.colors.clone();
            let mut enc = Encoder::new(
                self.sink.take().context("GIF")?,
                self.width,
                self.height,
                self.global.as_flattened(),
            )?;
            writer::set_repeat(&mut enc, u32::from(self.plays))?;
            self.encoder = Some(enc);
            self.palette.map(rgb, &mut self.indices);
        } else {
            let (error, bad) = self.palette.map(rgb, &mut self.indices);
            // Preserve exact low-colour sources. For video, compare a new
            // palette only when the previous scene no longer represents it.
            let exact = if error == 0 { None } else { exact_table(rgb) };
            if exact.is_some() || error > rgb.len() as u64 * 6 * 7 * 7 || bad >= 8 {
                self.try_palette(rgb, exact.unwrap_or_else(|| table(rgb)), error, bad);
            }
        }
        if let Some(t) = start {
            self.quantize += t.elapsed();
        }
        let scan = self.profile.then(Instant::now);
        let w = self.width as usize;
        let (mut left, mut right, mut top, mut bottom) = (w, 0, self.height as usize, 0);
        let mut used = [false; 256];
        let mut changed = 0;
        for (y, (row, canvas)) in self
            .indices
            .chunks_exact(w)
            .zip(self.canvas.chunks_exact(w))
            .enumerate()
        {
            let mut x = 0;
            while x < w {
                let block = (y * w + x) / BLOCK;
                let end = w.min((block + 1) * BLOCK - y * w);
                if !self.palette.blocks[block].reuse {
                    for (xx, (&i, &old)) in row[x..end].iter().zip(&canvas[x..end]).enumerate() {
                        if first || old != self.palette.colors[i as usize] {
                            used[i as usize] = true;
                            changed += 1;
                            left = left.min(x + xx);
                            right = right.max(x + xx + 1);
                            top = top.min(y);
                            bottom = y + 1;
                        }
                    }
                } else if (y * w + x) % BLOCK == 0 {
                    self.reused += 1;
                }
                x = end;
            }
        }
        if let Some(t) = scan {
            self.delta += t.elapsed();
        }
        Ok(Changes {
            bounds: [left, right, top, bottom],
            used,
            changed,
        })
    }

    pub fn push(&mut self, bytes: &[u8], delay: u64) -> Result<()> {
        self.push_ahead(bytes, delay, None)
    }

    pub fn push_ahead(&mut self, bytes: &[u8], delay: u64, next: Option<&[u8]>) -> Result<()> {
        self.emit(bytes, delay)?;
        // No lookahead at EOF or across the adjusted short tail.
        if let Some(next) = next {
            ensure!(bytes.len() == next.len(), "GIF lookahead");
            measured(self.profile, &mut self.quantize, || {
                self.palette.compare(bytes, next)
            });
        } else {
            for b in &mut self.palette.blocks {
                b.reuse = false;
            }
        }
        Ok(())
    }

    fn emit(&mut self, bytes: &[u8], delay: u64) -> Result<()> {
        let (rgb, rest) = bytes.as_chunks::<3>();
        ensure!(
            rest.is_empty() && rgb.len() == self.indices.len() && delay >= 2,
            "GIF frame"
        );
        let first = self.encoder.is_none();
        let w = self.width as usize;
        let changes = self.analyze(rgb)?;
        let Changes {
            bounds: [left, right, top, bottom],
            used,
            changed,
        } = changes;
        if changed == 0 {
            self.queue.back_mut().context("GIF frame")?.1 += delay;
            return Ok(());
        }
        if self.queue.len() >= self.depth {
            self.flush_frame()?;
        }
        let pack = self.profile.then(Instant::now);
        let area = (right - left) * (bottom - top);
        let mut local = (self.palette.colors != self.global)
            .then(|| self.palette.colors.as_flattened().to_vec());
        let clear = if !first && changed * 4 < area * 3 {
            used[..self.palette.colors.len()]
                .iter()
                .position(|&v| !v)
                .map(|i| i as u8)
                .or_else(|| {
                    // All colours changed. For a sparse, wide patch the
                    // transparent run is worth a small local table. Never
                    // sacrifice an opaque colour or use an unwritten index.
                    let n = self.palette.colors.len();
                    if n == 256 || (local.is_none() && area - changed < (n + 1) * 24) {
                        return None;
                    }
                    local
                        .get_or_insert_with(|| self.global.as_flattened().to_vec())
                        .extend_from_slice(&[0; 3]);
                    Some(n as u8)
                })
        } else {
            None
        };
        let mut patch = vec![clear.unwrap_or(0); area];
        for (y, row) in (top..bottom).zip(patch.chunks_exact_mut(right - left)) {
            let origin = y * w + left;
            let end = y * w + right;
            if clear.is_none() {
                row.copy_from_slice(&self.indices[origin..end]);
                for (&i, old) in row.iter().zip(&mut self.canvas[origin..end]) {
                    *old = self.palette.colors[i as usize];
                }
                continue;
            }
            let mut pos = origin;
            while pos < end {
                // A block can straddle two scan lines, and the rectangle can
                // begin partway through one. Clip both ends to this row.
                let stop = end.min((pos / BLOCK + 1) * BLOCK);
                if !self.palette.blocks[pos / BLOCK].reuse {
                    for ((dst, &idx), old) in row[pos - origin..stop - origin]
                        .iter_mut()
                        .zip(&self.indices[pos..stop])
                        .zip(&mut self.canvas[pos..stop])
                    {
                        let color = self.palette.colors[idx as usize];
                        if *old != color {
                            *dst = idx;
                            *old = color;
                        }
                    }
                }
                pos = stop;
            }
        }
        let frame = Frame {
            left: left as u16,
            top: top as u16,
            width: (right - left) as u16,
            height: (bottom - top) as u16,
            buffer: std::borrow::Cow::Owned(patch),
            palette: local,
            transparent: clear,
            dispose: DisposalMethod::Keep,
            ..Frame::default()
        };
        if let Some(t) = pack {
            self.delta += t.elapsed();
        }
        let job = Lzw::start(frame, self.depth > 1, self.profile);
        self.queue.push_back((job, delay));
        Ok(())
    }

    pub fn shorten_last(&mut self, by: u64) -> Result<()> {
        let ticks = &mut self.queue.back_mut().context("GIF timing")?.1;
        *ticks = ticks
            .checked_sub(by)
            .filter(|&n| n >= 2)
            .context("GIF timing")?;
        Ok(())
    }

    pub fn finish(mut self, expected: u64) -> Result<u64> {
        while !self.queue.is_empty() {
            self.flush_frame()?;
        }
        ensure!(
            self.count > 0 && self.written == expected,
            "GIF timing {} / {expected}",
            self.written
        );
        measured(self.profile, &mut self.encode, || -> Result<()> {
            self.encoder.take().context("GIF")?.into_inner()?.flush()?;
            Ok(())
        })?;
        if self.profile {
            eprintln!(
                "  gif_ms palette_map={} delta={} lzw_write={} trials={} rejected={} reused_blocks={} depth={} wait={}",
                self.quantize.as_millis(),
                self.delta.as_millis(),
                self.encode.as_millis(), self.trials, self.rejected, self.reused, self.depth, self.wait.as_millis()
            );
        }
        Ok(self.count)
    }
}

// Wait for outstanding workers on error or cancellation before returning
// the memory permit. They own their buffers and never touch the output.
impl<W: Write> Drop for Stream<W> {
    fn drop(&mut self) {
        for (job, _) in self.queue.drain(..) {
            let _ = job.finish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_six_nearest_matches_scalar_with_ties_and_tails() {
        let mut palette = Palette::new(1);
        let mut seed = 17u32;
        let mut random = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let [a, b, c, _] = seed.to_be_bytes();
            [a, b, c]
        };
        let mut colors = vec![[255; 3], [0; 3], [2, 0, 0]];
        colors.extend((3..256).map(|_| random()));
        colors[255] = colors[0];
        for n in 1..=256 {
            palette.reset(colors[..n].to_vec());
            for p in [[0; 3], [255; 3], [1, 0, 0], colors[n - 1]]
                .into_iter()
                .chain((0..24).map(|_| random()))
            {
                let expected = (0..n).min_by_key(|&i| distance(p, colors[i])).unwrap();
                assert_eq!(
                    palette.lookup[0].nearest(&palette.colors, p) as usize,
                    expected
                );
                assert_eq!(
                    Palette::index(&palette.colors, &mut palette.lookup[0], p) as usize,
                    expected
                );
            }
        }
    }

    #[test]
    fn video_six_sparse_blocks_match_full_mapping_and_error_totals() {
        let input: Vec<Rgb> = (0..65539)
            .map(|i| [i as u8, (i / 19) as u8, (i / 257) as u8])
            .collect();
        let mut next = input.clone();
        for i in [0, 63, 64, 256, 257, 32511, 65538] {
            next[i] = [230, 2, 91];
        }
        let mut p = Palette::new(input.len());
        p.reset(vec![[0; 3], [180; 3], [255; 3]]);
        let mut indices = vec![0; input.len()];
        p.map(&input, &mut indices);
        p.compare(input.as_flattened(), next.as_flattened());
        assert!(p.blocks.iter().any(|b| b.reuse));
        let stats = p.map(&next, &mut indices);
        p.reset(p.colors.clone());
        assert!(p.blocks.iter().all(|b| !b.reuse));
        let mut full = vec![0; input.len()];
        assert_eq!(stats, p.map(&next, &mut full));
        assert_eq!(indices, full);
    }

    #[test]
    fn video_six_rejected_palette_restores_indices_and_block_errors() {
        let mut pixels = vec![[0, 0, 0]; 129];
        for (i, p) in pixels.iter_mut().enumerate() {
            *p = if i % 2 == 0 { [64; 3] } else { [248; 3] };
        }
        let original = vec![[0; 3], [255; 3]];
        for depth in [1, 2] {
            let mut s = Stream::new(Vec::new(), (129, 1), 0);
            s.depth = depth;
            s.palette.reset(original.clone());
            let (error, bad) = s.palette.map(&pixels, &mut s.indices);
            let indices = s.indices.clone();
            s.palette.blocks[0].reuse = true;
            s.try_palette(&pixels, vec![[128; 3]], error, bad);
            assert_eq!(s.rejected, 1);
            assert_eq!(s.palette.colors, original);
            assert_eq!(s.indices, indices);
            assert_eq!(s.spare.0.is_empty(), depth == 1);
            assert_eq!(s.palette.blocks[0].reuse, depth > 1);
            for b in &mut s.palette.blocks {
                b.reuse = true;
            }
            assert_eq!(s.palette.map(&pixels, &mut s.indices), (error, bad));
            s.try_palette(&pixels, vec![[64; 3], [248; 3]], error, bad);
            assert_eq!(s.rejected, 1);
            assert!(s.palette.blocks.iter().all(|b| !b.reuse && b.error == 0));
        }
    }

    #[test]
    fn video_six_lookahead_and_order_match_serial_across_palette_changes() {
        let mut rgb = vec![255; 257 * 137 * 3];
        let mut images = vec![rgb.clone()];
        for i in [0, 63, 64, 256, 257, 35208] {
            rgb[i * 3..i * 3 + 3].copy_from_slice(&[0, 0, 255]);
            images.push(rgb.clone());
        }
        images.push(rgb.clone());
        for i in [0, 31, 191, 255] {
            for (j, p) in rgb.chunks_exact_mut(3).enumerate() {
                p.copy_from_slice(&[i, (j % 251) as u8, i]);
            }
            images.push(rgb.clone());
        }
        let render = |depth: usize| {
            let mut bytes = Vec::new();
            let mut s = Stream::new(&mut bytes, (257, 137), 0);
            s.depth = depth;
            for (j, f) in images.iter().enumerate() {
                let next = if depth == 1 {
                    None
                } else {
                    images.get(j + 1).map(Vec::as_slice)
                };
                s.push_ahead(f, 10, next).unwrap();
                assert!(s.queue.len() <= depth);
            }
            if depth > 1 {
                assert!(s.reused > 0);
            }
            s.shorten_last(1).unwrap();
            s.finish(images.len() as u64 * 10 - 1).unwrap();
            bytes
        };
        let expected = render(1);
        assert_eq!(expected, render(2));
        assert_eq!(expected, render(3));
    }

    #[test]
    fn video_fast_palette_matches_serial_for_uneven_stripes() {
        let rgb: Vec<Rgb> = (0..1_048_579u32)
            .map(|i| {
                let a = (i % 1021) * 314159;
                [(a >> 16) as u8, (a >> 8) as u8, a as u8]
            })
            .collect();
        let render = |n| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(n)
                .build()
                .unwrap()
                .install(|| {
                    let mut palette = Palette::new(rgb.len());
                    assert_eq!(palette.lookup.len(), n);
                    palette.reset(table(&rgb));
                    let mut dst = vec![0; rgb.len()];
                    let stats = palette.map(&rgb, &mut dst);
                    (palette.colors, dst, stats)
                })
        };
        assert_eq!(render(1), render(2));
    }

    #[test]
    fn video_five_precompressed_repeats_and_short_tail() {
        let mut output = Vec::new();
        let mut s = Stream::new(&mut output, (256, 128), 0);
        let black = vec![0; 256 * 128 * 3];
        s.push(&black, 65535).unwrap();
        s.push(&black, 2).unwrap();
        // The repeated picture must already have been compressed once.
        assert_eq!(s.queue.len(), 1);
        let Lzw::Ready((frame, _)) = &s.queue[0].0 else {
            panic!("inline LZW")
        };
        assert!(!frame.buffer.is_empty() && frame.buffer.len() < 256 * 128);
        s.push(&black, 2).unwrap();
        s.shorten_last(1).unwrap();
        let mut changed = black.clone();
        changed[..3].copy_from_slice(&[255, 0, 0]);
        s.push(&changed, 3).unwrap();
        assert_eq!(s.finish(65541).unwrap(), 3);
        let mut opt = gif::DecodeOptions::new();
        opt.set_color_output(gif::ColorOutput::RGBA);
        let mut reader = opt.read_info(output.as_slice()).unwrap();
        for delay in [65535, 3] {
            let f = reader.read_next_frame().unwrap().unwrap();
            assert_eq!(f.delay, delay);
            assert_eq!(f.buffer.len(), 256 * 128 * 4);
            assert!(f.buffer.chunks_exact(4).all(|p| p == [0, 0, 0, 255]));
        }
        let f = reader.read_next_frame().unwrap().unwrap();
        assert_eq!(f.delay, 3);
        assert_eq!(&*f.buffer, &[255, 0, 0, 255]);
        assert!(reader.read_next_frame().unwrap().is_none());
    }

    #[test]
    fn video_cannot_shorten_below_two_ticks() {
        let mut out = Vec::new();
        let mut s = Stream::new(&mut out, (1, 1), 0);
        assert!(s.push(&[0; 3], 1).is_err());
        s.push(&[0; 3], 2).unwrap();
        assert!(s.shorten_last(1).is_err());
        assert_eq!(s.finish(2).unwrap(), 1);
    }
    #[test]
    fn video_full_palette_keeps_rare_indicator_and_closes_loop() {
        let mut pixels: Vec<u8> = (0..=255u8).flat_map(|v| [v, 255 - v, 42]).collect();
        let original = pixels.clone();
        let mut output = Vec::new();
        let mut sink = Stream::new(&mut output, (16, 16), 0);
        sink.push(&pixels, 10).unwrap();
        sink.push(&pixels, 10).unwrap();
        pixels[..3].copy_from_slice(&[250, 0, 220]);
        sink.push(&pixels, 20).unwrap();
        sink.push(&original, 10).unwrap();
        assert_eq!(sink.finish(50).unwrap(), 3);
        let mut reader = gif::DecodeOptions::new();
        reader.set_color_output(gif::ColorOutput::RGBA);
        let mut reader = reader.read_info(output.as_slice()).unwrap();
        let f = reader.read_next_frame().unwrap().unwrap();
        assert_eq!(f.delay, 20);
        assert_eq!((f.left, f.top, f.width, f.height), (0, 0, 16, 16));
        assert_eq!(f.transparent, None);
        for (p, src) in f.buffer.chunks_exact(4).zip(original.chunks_exact(3)) {
            assert_eq!(&p[..3], src);
        }
        let f = reader.read_next_frame().unwrap().unwrap();
        assert_eq!((f.width, f.height), (1, 1));
        assert_eq!(&f.buffer[..3], &pixels[..3]);
        let f = reader.read_next_frame().unwrap().unwrap();
        assert_eq!(&f.buffer[..3], &original[..3]);
    }

    #[test]
    fn video_next_sparse_delta_writes_a_real_spare_slot() {
        let mut bytes = Vec::new();
        let mut s = Stream::new(&mut bytes, (1024, 1), 0);
        let mut rgb: Vec<_> = (0..1024)
            .map(|i| [if i % 2 == 0 { 0 } else { 255 }; 3])
            .collect();
        s.push(rgb.as_flattened(), 10).unwrap();
        rgb.swap(0, 1023);
        s.push(rgb.as_flattened(), 10).unwrap();
        s.finish(20).unwrap();
        let mut reader = gif::DecodeOptions::new()
            .read_info(bytes.as_slice())
            .unwrap();
        reader.read_next_frame().unwrap().unwrap();
        let f = reader.read_next_frame().unwrap().unwrap();
        assert_eq!(f.transparent, Some(2));
        assert!(f.palette.as_ref().unwrap().len() >= 9);
        assert_eq!((f.buffer[0], f.buffer[1023]), (1, 0));
        assert!(f.buffer[1..1023].iter().all(|&i| i == 2));
        let mut p = Palette::new(1);
        p.reset(vec![[0; 3], [255; 3]]);
        assert_eq!(Palette::index(&p.colors, &mut p.lookup[0], [0; 3]), 0);
        p.reset(vec![[255; 3], [0; 3]]);
        assert_eq!(Palette::index(&p.colors, &mut p.lookup[0], [0; 3]), 1);
    }

    #[test]
    fn video_keep_transparency_only_marks_unchanged_pixels() {
        let mut bytes = Vec::new();
        let mut s = Stream::new(&mut bytes, (100, 1), 1);
        let mut p = vec![255; 300];
        p[3..6].fill(0);
        s.push(&p, 10).unwrap();
        p[0..3].fill(0);
        p[297..].fill(0);
        s.push(&p, 10).unwrap();
        assert_eq!(s.finish(20).unwrap(), 2);
        let mut reader = gif::DecodeOptions::new()
            .read_info(bytes.as_slice())
            .unwrap();
        reader.read_next_frame().unwrap().unwrap();
        let f = reader.read_next_frame().unwrap().unwrap();
        assert_eq!(f.dispose, DisposalMethod::Keep);
        let mask = f.transparent.unwrap();
        assert!(f.buffer[1..99].iter().all(|&i| i == mask));
        assert_ne!(f.buffer[0], mask);
        assert_ne!(f.buffer[99], mask);
    }

    #[test]
    fn video_dense_gradients_retain_a_small_new_accent() {
        let mut rgb: Vec<_> = (0..=255u8)
            .flat_map(|b| (0..=255u8).map(move |g| [8, g, b]))
            .collect();
        let mut bytes = Vec::new();
        let mut s = Stream::new(&mut bytes, (256, 256), 0);
        s.push(rgb.as_flattened(), 10).unwrap();
        for y in 8..16 {
            rgb[y * 256 + 8..y * 256 + 16].fill([255, 0, 0]);
        }
        s.push(rgb.as_flattened(), 10).unwrap();
        s.shorten_last(4).unwrap();
        assert_eq!(s.finish(16).unwrap(), 2);
        let mut reader = gif::DecodeOptions::new()
            .read_info(bytes.as_slice())
            .unwrap();
        reader.read_next_frame().unwrap().unwrap();
        let f = reader.read_next_frame().unwrap().unwrap();
        assert_eq!(f.delay, 6);
        let idx = f.buffer[(10 - f.top as usize) * f.width as usize + (10 - f.left as usize)];
        assert_ne!(Some(idx), f.transparent);
        let i = idx as usize * 3;
        assert_eq!(&f.palette.as_ref().unwrap()[i..i + 3], &[255, 0, 0]);
    }

    #[test]
    fn video_stream_requires_exact_total_and_splits_long_pauses() {
        let mut s = Stream::new(Vec::new(), (1, 1), 1);
        s.push(&[1, 2, 3], 65_536).unwrap();
        assert_eq!(s.finish(65_536).unwrap(), 2);
        let mut s = Stream::new(Vec::new(), (1, 1), 1);
        s.push(&[1, 2, 3], 10).unwrap();
        assert!(s.finish(20).is_err());
    }
}
