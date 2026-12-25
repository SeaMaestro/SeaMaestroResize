//! Verify ambiguous page boundaries on the oriented colour proxy.
//! An edge detector can lock onto a desk, a printed panel or a shadow.
//! Use the same image to compare support on both sides of the proposed
//! edge and to measure how much of the print would remain.
use super::super::{
    clockwise_page, convex_hull, line_cross, min_area_rect, order_corners, quad_center,
    quad_contains, simplify_to_4,
};
use super::{dilate_rect, dist, polygon_area, Quad};
type Pixel = [u8; 3];
struct View<'a> {
    rgb: &'a [Pixel],
    g: &'a [u8],
    w: usize,
    h: usize,
}
// A cell two pixels inside the proxy leaves space to test strokes in
// either direction. Isolated dark pixels and the sensor border do not
// constitute a text line.
struct Tile {
    x: f32,
    y: f32,
    paper: bool,
    text: bool,
    lines: bool,
    grain: bool,
    dim: bool,
    tone: i32,
}
// Area is a fraction. Paper, cover, grain and flat are percentages
// of cells. Ink and lines count cells, inside and across the full photo.
// Step and edge are sorted independently (weakest to strongest).
#[derive(Copy, Clone, Default)]
struct Profile {
    area: f32,
    paper: i32,
    ink: i32,
    all: i32,
    lines: i32,
    total_lines: i32,
    cover: i32,
    grain: i32,
    step: [i32; 4],
    edge: [i32; 4],
    flat: i32,
}
impl View<'_> {
    // Estimate substrate from the pixels near or above the local mean.
    // Compare paired neighbours at two radii to distinguish dense strokes
    // from high-frequency grain on a table or fabric.
    fn tiles(&self) -> Vec<Tile> {
        let Self { w, h, g, rgb } = *self;
        let mut tiles = Vec::with_capacity((w / 12) * (h / 12));
        for y in (2..=h - 14).step_by(12) {
            for x in (2..=w - 14).step_by(12) {
                let mut sum = 0;
                for j in y..y + 12 {
                    sum += g[j * w + x..j * w + x + 12]
                        .iter()
                        .map(|&x| x as i32)
                        .sum::<i32>()
                }
                let avg = sum / 144;
                let (mut white, mut colour, mut count) = (0, 0, 0);
                for j in y..y + 12 {
                    for i in j * w + x..j * w + x + 12 {
                        if g[i] as i32 + 6 >= avg {
                            let [r, g, b] = rgb[i];
                            white += self.g[i] as i32;
                            colour += (r.max(g).max(b) - r.min(g).min(b)) as i32;
                            count += 1;
                        }
                    }
                }
                let tone = white / count;
                let (mut quiet, mut ink, mut signal, mut dim) = (0, 0, 0, 0);
                for j in y..y + 12 {
                    for i in j * w + x..j * w + x + 12 {
                        quiet += i32::from((g[i] as i32 - tone).abs() <= 8);
                        let light = g[i - 2].min(g[i + 2]).max(g[i - 2 * w].min(g[i + 2 * w]));
                        let near = g[i - 1].min(g[i + 1]).max(g[i - w].min(g[i + w]));
                        let contrast = |v: u8| v.saturating_sub(g[i]).min(48) as i32;
                        signal += contrast(light) - contrast(near);
                        dim += i32::from(
                            light > 48
                                && light as i32 > g[i] as i32 + 13
                                && tone > g[i] as i32 + 13,
                        );
                        ink += i32::from(
                            light > 95
                                && light as i32 > g[i] as i32 + 16
                                && tone > g[i] as i32 + 18,
                        );
                    }
                }
                let paper = quiet >= 72 && colour <= 64 * count && tone >= 100;
                tiles.push(Tile {
                    x: (x + 6) as f32,
                    y: (y + 6) as f32,
                    paper,
                    lines: signal > 360,
                    text: paper && ink >= 5,
                    grain: ink >= 5,
                    dim: dim >= 5 && quiet >= 72,
                    tone,
                })
            }
        }
        tiles
    }
    fn sample(&self, x: f32, y: f32) -> Option<[i32; 3]> {
        if !(0.0..self.w as f32).contains(&x) || !(0.0..self.h as f32).contains(&y) {
            return None;
        }
        Some(self.rgb[y as usize * self.w + x as usize].map(i32::from))
    }
    fn profile(&self, q: &Quad, tiles: &[Tile]) -> Profile {
        let mut v = Profile {
            area: polygon_area(q) / (self.w * self.h) as f32,
            ..Profile::default()
        };
        let mut n: i32 = 0;
        for t in tiles {
            v.all += t.text as i32;
            v.total_lines += t.lines as i32;
            if quad_contains(q, 1., t.x, t.y) {
                n += 1;
                v.lines += t.lines as i32;
                v.paper += t.paper as i32;
                v.ink += t.text as i32;
                v.grain += t.grain as i32;
                v.flat += i32::from(t.paper && t.tone >= 135);
            }
        }
        n = n.max(1);
        v.cover = 100 * v.ink / n;
        v.paper = v.paper * 100 / n;
        v.flat = v.flat * 100 / n;
        v.grain = v.grain * 100 / n;
        // A signed median avoids scoring arbitrary texture as a boundary.
        // The second vote counts positions with contrast across the edge
        // and a quiet flank. A sample outside the sensor casts no vote.
        for s in 0..4 {
            let (x, y) = q[s];
            let end = q[(s + 1) % 4];
            let (dx, dy) = (end.0 - x, end.1 - y);
            let len = dx.hypot(dy).max(1.);
            let mut changes = [[0; 32]; 3];
            for j in 0..32 {
                let t = (j as f32 + 4.) / 40.;
                let sample =
                    |r: f32| self.sample(x + dx * t - dy * r / len, y + dy * t + dx * r / len);
                for r in [5., 9., 14.] {
                    if let (Some(a), Some(b)) = (sample(r), sample(-r)) {
                        for c in 0..3 {
                            changes[c][j] += a[c] - b[c];
                        }
                    }
                }
                if let (Some(a), Some(b), Some(u), Some(r)) =
                    (sample(10.), sample(-10.), sample(18.), sample(-18.))
                {
                    v.edge[s] += i32::from(
                        delta(a, b) > 16 && delta(a, b) > delta(a, u).min(delta(b, r)) * 2,
                    );
                }
            }
            v.step[s] = changes
                .map(|mut r| r.select_nth_unstable(16).1.abs() / 3)
                .into_iter()
                .max()
                .unwrap();
        }
        v.step.sort_unstable();
        v.edge.sort_unstable();
        v
    }
}

enum Band {
    Bright(i32),
    Neutral(i32, i32),
    Saturated,
    Cool,
    Warm,
    Blue,
    Amber,
    Red,
    Tone(usize, i32, i32),
    Below(usize, i32),
    Above(usize, i32),
}
// Simplification cuts corners. Shift each side out to its supporting
// line on the original hull, plus one cell for the edge transition.
fn shape(pts: &[usize], w: usize, h: usize) -> Option<(Quad, i32)> {
    let mut span = vec![(w, 0); h];
    for &i in pts {
        let t = &mut span[i / w];
        t.0 = t.0.min(i % w);
        t.1 = t.1.max(i % w);
    }
    let mut rim = Vec::with_capacity(h * 2);
    for (y, (a, b)) in span.into_iter().enumerate() {
        if a <= b {
            rim.extend([(a as i32, y as i32), (b as i32, y as i32)])
        }
    }
    let hull: Vec<_> = convex_hull(&mut rim)
        .into_iter()
        .map(|(x, y)| (4. * x as f32 + 2., 4. * y as f32 + 2.))
        .collect();
    let rough: Quad = simplify_to_4(&hull).try_into().ok()?;
    let fit = order_corners(&rough);
    let cell_area = 16. * pts.len() as f32;
    if !clockwise_page(&fit) || polygon_area(&fit) < cell_area * 0.58 {
        return None;
    }
    let mut lines = [(0., 0., 0., 0.); 4];
    for s in 0..4 {
        let (x, y) = fit[s];
        let (bx, by) = fit[(s + 1) % 4];
        let len = dist(fit[s], fit[(s + 1) % 4]);
        if len < 24. {
            return None;
        }
        let (u, v) = ((bx - x) / len, (by - y) / len);
        let extension = hull
            .iter()
            .map(|&(a, b)| (a - x) * v - (b - y) * u)
            .fold(0., f32::max)
            + 4.;
        lines[s] = (x + v * extension, y - u * extension, u, v);
    }
    let mut q = fit;
    for i in 0..4 {
        q[i] = line_cross(lines[(i + 3) % 4], lines[i])?;
    }
    let rect = min_area_rect(&hull)?;
    let origin = quad_center(&rect);
    if polygon_area(&q) > polygon_area(&rect) * 1.2 || !clockwise_page(&q) {
        q = order_corners(&rect.map(|(x, y)| {
            let r = 1. + 9. / cell_area.sqrt();
            (origin.0 + (x - origin.0) * r, origin.1 + (y - origin.1) * r)
        }));
    }
    let fill = (cell_area * 100. / polygon_area(&q)) as i32;
    if fill < 52 || !clockwise_page(&q) {
        return None;
    }
    Some((q, fill))
}
impl View<'_> {
    fn visit(&self, cache: &Surfaces, mut f: impl FnMut(Quad, i32)) {
        let rows = cache.get_or_init(|| {
            let mut rows = Vec::new();
            self.enumerate_surfaces(|q, fill| rows.push((q, fill)));
            rows
        });
        for &(q, fill) in rows {
            f(q, fill)
        }
    }
    fn enumerate_surfaces(&self, mut f: impl FnMut(Quad, i32)) {
        let (w, h) = (self.w / 4, self.h / 4);
        let n = w * h;
        // Four proxy pixels per cell. Never perform these searches on the
        // original image. Limit each colour axis to three histogram peaks.
        let mut small = Vec::with_capacity(n);
        for y in 0..h {
            for x in 0..w {
                let mut p = [0; 3];
                for row in y * 4..y * 4 + 4 {
                    for rgb in &self.rgb[row * self.w + x * 4..row * self.w + x * 4 + 4] {
                        for (c, k) in p.iter_mut().zip(rgb) {
                            *c += *k as i32
                        }
                    }
                }
                small.push(p.map(|v| (v + 8) / 16));
            }
        }
        let mut mask = vec![0; n];
        let mut tmp = vec![0; n];
        let mut bridge = vec![0; n];
        let mut buf = vec![0; n];
        let mut pts = Vec::new();
        let mut tones = vec![];
        for c in 0..3 {
            let mut freq = [0usize; 25];
            for &[r, g, b] in &small {
                let tint = [r - g, b - g, r - b][c];
                if (r + g * 2 + b) / 4 > 105 && tint.abs() < 50 {
                    freq[((tint + 50) / 4) as usize] += 1;
                }
            }
            for _ in 0..3 {
                let (t, &n0) = freq.iter().enumerate().max_by_key(|(_, n)| **n).unwrap();
                if n0 * 100 < n * 2 {
                    break;
                }
                freq[t.saturating_sub(1)..=(t + 1).min(24)].fill(0);
                tones.push((c, t as i32 * 4 - 48))
            }
        }
        // Use both lightness and colour relative to the common surface tones.
        let mut masks = vec![
            Band::Bright(130),
            Band::Bright(185),
            Band::Neutral(13, 110),
            Band::Neutral(22, 155),
            Band::Saturated,
            Band::Cool,
            Band::Warm,
            Band::Blue,
            Band::Amber,
            Band::Red,
        ];
        for (channel, center) in tones {
            masks.extend([
                Band::Tone(channel, center, 3),
                Band::Tone(channel, center, 7),
                Band::Below(channel, center - 3),
                Band::Above(channel, center + 3),
            ]);
        }
        for band in masks {
            for (i, &[r, g, b]) in small.iter().enumerate() {
                let level = (r + g * 2 + b) / 4;
                let chroma = (r - g).abs().max((b - g).abs());
                let diff = [r - g, b - g, r - b];
                mask[i] = u8::from(match band {
                    Band::Bright(cut) => level > cut,
                    Band::Neutral(cut, y) => chroma < cut && level > y,
                    Band::Saturated => chroma > 12,
                    Band::Cool => b + 5 >= g && g >= r - 44 && level >= 90,
                    Band::Blue => b >= g - 13 && level > 68,
                    Band::Amber => g - b > 24 + (r - g).max(10) && level >= 75,
                    Band::Red => r > b && r >= 60,
                    Band::Warm => (2..=40).contains(&(r - b)) && level > 88,
                    Band::Tone(c, t, d) => level > 88 && (diff[c] - t).abs() <= d,
                    Band::Below(c, t) => level > 85 && diff[c] <= t,
                    Band::Above(c, t) => level > 85 && diff[c] >= t,
                });
            }
            // Close over strokes, then open to remove narrow bridges.
            for radius in [1, 2] {
                dilate_rect(&mask, w, h, radius, radius, &mut tmp, &mut buf);
                for p in &mut buf {
                    *p ^= 1;
                }
                dilate_rect(
                    &buf,
                    w,
                    h,
                    radius * 2 + 1,
                    radius * 2 + 1,
                    &mut tmp,
                    &mut bridge,
                );
                for p in &mut bridge {
                    *p ^= 1;
                }
                dilate_rect(&bridge, w, h, radius + 1, radius + 1, &mut tmp, &mut buf);
                for j in 0..n {
                    if buf[j] == 0 {
                        continue;
                    }
                    pts.clear();
                    pts.push(j);
                    buf[j] = 0;
                    let mut t = 0;
                    while t < pts.len() {
                        let i = pts[t];
                        t += 1;
                        for k in [
                            i.wrapping_sub(w),
                            i + w,
                            if i % w == 0 { i } else { i - 1 },
                            if i % w + 1 == w { i } else { i + 1 },
                        ] {
                            if k < n && buf[k] != 0 {
                                buf[k] = 0;
                                pts.push(k);
                            }
                        }
                    }
                    if pts.len() * 20 < n || pts.len() * 20 > 17 * n {
                        continue;
                    }
                    if let Some((q, fill)) = shape(&pts, w, h) {
                        f(q, fill);
                    }
                }
            }
        }
    }
}

impl View<'_> {
    // A dark printed panel can have a pale physical margin. Require a
    // brighter strip on both sides of at least one axis.
    fn light_margin(&self, q: &Quad, out: &Quad) -> bool {
        let bright: [bool; 4] = std::array::from_fn(|s| {
            let e = (s + 1) % 4;
            let mut n = 0;
            for j in 2..18 {
                let t = j as f32 / 20.;
                let at = |k: f32| {
                    let x = q[s].0 * (1. - t) + q[e].0 * t;
                    let y = q[s].1 * (1. - t) + q[e].1 * t;
                    self.sample(
                        x + (out[s].0 * (1. - t) + out[e].0 * t - x) * k,
                        y + (out[s].1 * (1. - t) + out[e].1 * t - y) * k,
                    )
                };
                if let (Some(a), Some(b)) = (at(-0.6), at(0.55)) {
                    n += i32::from(b[1] > a[1] + 20);
                }
            }
            n >= 9
        });
        bright[0] && bright[2] || bright[1] && bright[3]
    }
    // Look past a coloured header or binding only when a second stable
    // transition continues into a darker background for most of the edge.
    fn rim(&self, q: &Quad, s: usize, sloped: bool) -> Option<f32> {
        let (x, y) = q[s];
        let (u, v) = q[(s + 1) % 4];
        let len = dist((x, y), (u, v));
        if len < 64. {
            return None;
        }
        let far = (0.16 * (polygon_area(q) / len)).min(44.) as i32;
        if far < 13 {
            return None;
        }
        let mut steps = [0; 45];
        let mut ends = Vec::new();
        for j in 0..32 {
            let t = (j as f32 + 4.) / 40.;
            let sample = |o: f32| {
                self.sample(
                    x + (u - x) * t + (v - y) * o / len,
                    y + (v - y) * t - (u - x) * o / len,
                )
            };
            let (Some(inside), Some(band)) = (sample(-7.), sample(6.)) else {
                continue;
            };
            // A slanted coloured band does not end at one constant
            // offset. Give each scanline just one vote for its outer edge.
            if sloped
                && band.iter().max().unwrap() - band.iter().min().unwrap() > 25
                && sample(-16.).is_some_and(|p| delta(p, band) > 65)
                && sample(13.).is_some_and(|p| delta(p, band) < 24)
            {
                for o in 14..=far {
                    let d = o as f32;
                    let (Some(a), Some(b), Some(c)) =
                        (sample(d - 4.), sample(d + 4.), sample(d + 10.))
                    else {
                        continue;
                    };
                    if delta(a, band) < 24
                        && delta(b, c) < 26
                        && delta(a, b) > 35
                        && delta(band, c) > 35
                        && b[1] < 70
                    {
                        ends.push(o);
                        break;
                    }
                }
            }
            if delta(inside, band) < 65 || band.into_iter().max().unwrap() < 64 {
                continue;
            }
            for offset in 12..=far {
                let d = offset as f32;
                let (Some(a), Some(b), Some(c)) = (sample(d - 4.), sample(d + 4.), sample(d + 10.))
                else {
                    continue;
                };
                if band.iter().max().unwrap() - band.iter().min().unwrap() > 25
                    && b[1] < 70
                    && delta(a, b) > 39
                    && delta(band, a) < 24
                    && delta(band, c) > 35
                    && delta(b, c) < 26
                {
                    steps[offset as usize] += 1;
                }
            }
        }
        let (o, n) = steps.iter().enumerate().max_by_key(|e| *e.1)?;
        let o = if *n >= 16 {
            o
        } else if ends.len() >= 16 {
            let pos = 3 * ends.len() / 4;
            *ends.select_nth_unstable(pos).1 as usize
        } else {
            return None;
        };
        // A box or mat has the same coloured material on neighbouring
        // edges. A printed band should be local to the proposed side.
        let band = self.sample(
            (x + u) / 2. + (v - y) * 8. / len,
            (y + v) / 2. - (u - x) * 8. / len,
        )?;
        for i in [(s + 1) % 4, (s + 2) % 4, (s + 3) % 4] {
            let (a, b) = q[i];
            let (c, d) = q[(i + 1) % 4];
            let size = dist((a, b), (c, d)).max(1.);
            let matches = (1..10)
                .filter(|&k| {
                    let t = k as f32 / 10.;
                    self.sample(
                        a + (c - a) * t + (d - b) * 9. / size,
                        b + (d - b) * t - (c - a) * 9. / size,
                    )
                    .is_some_and(|p| delta(p, band) < 45)
                })
                .count();
            if matches >= 5 {
                return None;
            }
        }
        Some(o as f32 + 2.)
    }
    fn borders(&self, q: Quad) -> Option<Quad> {
        self.band_edges(q, false)
    }
    fn band_edges(&self, q: Quad, sloped: bool) -> Option<Quad> {
        let mut margins = [0.; 4];
        for (s, d) in margins.iter_mut().enumerate() {
            *d = self.rim(&q, s, sloped).unwrap_or(0.)
        }
        if margins.iter().all(|&d| d == 0.) {
            return None;
        }
        let out = expand(&q, margins)?;
        let out = super::bound(out, self.w, self.h);
        clockwise_page(&out).then_some(out)
    }
}
fn delta(a: [i32; 3], b: [i32; 3]) -> i32 {
    (0..3).map(|i| (a[i] - b[i]).abs()).max().unwrap()
}

fn tile_bounds(tiles: impl Iterator<Item = (i32, i32)>) -> Option<Quad> {
    let mut points: Vec<_> = tiles.collect();
    if points.len() < 30 {
        return None;
    }
    let hull: Vec<_> = convex_hull(&mut points)
        .into_iter()
        .map(|(x, y)| (x as f32, y as f32))
        .collect();
    let rect = order_corners(&min_area_rect(&hull)?);
    clockwise_page(&rect).then_some(rect)
}
impl View<'_> {
    // Some small items are photographed on a blank, much brighter
    // backing. Ignore scattered noise when fitting a box around the print,
    // then check contrast and the fraction of strokes inside it.
    // Require more than a patch of type on a blank page.
    fn inset(&self, tiles: &[Tile]) -> Option<Quad> {
        if tiles.iter().filter(|t| t.tone > 220).count() * 2 < tiles.len() {
            return None;
        }
        let points = tiles.iter().filter(|t| t.text || t.lines);
        let points: Vec<_> = points.collect();
        let points = points.iter().filter(|p| {
            points
                .iter()
                .filter(|t| (p.x - t.x).abs() <= 24. && (p.y - t.y).abs() <= 24.)
                .take(4)
                .count()
                >= 4
        });
        let rect = tile_bounds(points.map(|t| (t.x as i32, t.y as i32)))?;
        let area = polygon_area(&rect) / (self.w * self.h) as f32;
        if !(0.10..0.43).contains(&area) {
            return None;
        }
        let b = self.profile(&rect, tiles);
        // On a pale card against white, gradients often disappear
        // in two directions. Look for a cluster of high-frequency
        // strokes inside, and a smooth, light backing outside.
        let pale = b.grain >= 40
            && b.cover >= 15
            && b.step[2] >= 5
            && tiles
                .iter()
                .filter(|t| !quad_contains(&rect, 1., t.x, t.y) && t.tone < 200)
                .count()
                * 100
                <= tiles.len();
        if (!pale && b.step[1] < 5) || b.edge[2] < 10 || b.ink < 35 {
            return None;
        }
        // Isolated print on a clean background needs a scale-relative
        // margin. More clutter, or clipping, calls for extra room.
        let margin = if pale {
            (polygon_area(&rect).sqrt() * 0.10).clamp(16., 28.)
        } else {
            28.
        };
        let mut padded = expand(&rect, [margin; 4])?;
        if super::bound(padded, self.w, self.h) != padded {
            padded = expand(&rect, [38.; 4])?
        }
        let r = super::bound(padded, self.w, self.h);
        let outer = self.profile(&r, tiles);
        (clockwise_page(&r) && outer.ink * 10 >= 9 * b.all && outer.lines * 10 >= 9 * b.total_lines)
            .then_some(r)
    }
    // When a coarse mask joins a reflection or an adjacent object, its
    // unsupported corner should not become a vanishing point.
    fn print_box(&self, q: &Quad, v: &Profile, tiles: &[Tile]) -> Option<Quad> {
        if v.ink < 60 || v.cover < 12 || v.edge[0] >= 18 || v.area > 0.40 {
            return None;
        }
        let text = v.ink * 10 >= v.all * 9;
        if !text && v.lines * 5 < v.total_lines * 4 {
            return None;
        }
        let rect = tile_bounds(
            tiles
                .iter()
                .filter(|t| (if text { t.text } else { t.lines }) && quad_contains(q, 1., t.x, t.y))
                .map(|t| (t.x as i32, t.y as i32)),
        )?;
        let area = polygon_area(q);
        // Extremal points represent the centres of 12 px tiles.
        // Allow half a tile for strokes that reach the paper edge.
        let pad = (area.sqrt() * 0.09).max(22.);
        let r = [pad + 6., pad]
            .into_iter()
            .filter_map(|p| expand(&rect, [p; 4]))
            .find(|r| (0.70..=1.24).contains(&(polygon_area(r) / area)))?;
        let out = super::bound(r, self.w, self.h);
        let next = self.profile(&out, tiles);
        (clockwise_page(&out) && next.ink * 100 >= v.ink * 96 && next.lines * 100 >= v.lines * 96)
            .then_some(out)
    }
}
fn expand(q: &Quad, margins: [f32; 4]) -> Option<Quad> {
    tapered(q, margins.map(|v| (v, v)))
}
fn tapered(q: &Quad, margins: [(f32, f32); 4]) -> Option<Quad> {
    let lines: [_; 4] = std::array::from_fn(|i| super::enclosed::shifted(q, i, margins[i]));
    let mut out = *q;
    for i in 0..4 {
        out[i] = line_cross(lines[(i + 3) % 4], lines[i])?
    }
    clockwise_page(&out).then_some(out)
}

// When one end narrows by more than the safety margin, a weak
// edge may have cut across a coloured stripe. Extend that end,
// without pulling in either corner at the wider end.
fn weak_margins(q: &Quad, outer: f32) -> [(f32, f32); 4] {
    let lengths: [f32; 4] = std::array::from_fn(|i| dist(q[i], q[(i + 1) % 4]));
    std::array::from_fn(|i| {
        let diff = lengths[(i + 1) % 4] - lengths[(i + 3) % 4];
        if diff.abs() <= outer {
            return (outer, outer);
        }
        let extra = diff.clamp(-outer * 2., outer * 2.);
        (outer + extra.max(0.), outer + (-extra).max(0.))
    })
}
fn skew(q: &Quad) -> f32 {
    let lengths: [f32; 4] = std::array::from_fn(|i| dist(q[i], q[(i + 1) % 4]));
    (0..4)
        .map(|i| lengths[i] / lengths[(i + 2) % 4].max(1.))
        .fold(1., f32::max)
}
// Threshold/edge fallback also finds the outlines of unrelated
// objects. Look for a light page with clear edges, distributed
// strokes, a dim spread, or a high-contrast illustrated sheet.
pub(in super::super) fn credible_fallback(
    rgb: &[Pixel],
    g: &[u8],
    w: usize,
    h: usize,
    q: &Quad,
) -> bool {
    if w.min(h) < 100 {
        return true;
    }
    let view = View { rgb, g, w, h };
    let tiles = view.tiles();
    let v = view.profile(q, &tiles);
    if skew(q) > 1.8 && v.step[1] < 8 && v.ink * 4 < v.all * 3 {
        return false;
    }
    // A low exposure can put the whole receipt below the default white
    // level. Require the fallback to preserve a cluster of dim strokes.
    if v.all == 0
        && v.lines >= 10
        && v.lines * 10 >= 9 * v.total_lines
        && tiles.iter().all(|t| t.tone < 120)
    {
        let (mut inside, mut total) = (0, 0);
        for t in tiles.iter().filter(|t| t.dim) {
            total += 1;
            inside += i32::from(quad_contains(q, 1., t.x, t.y))
        }
        if inside >= 45 && inside * 4 >= total * 3 {
            return true;
        }
    }
    v.step[0] >= 25 && v.edge[0] >= 18
        || v.step[1] > 45
            && v.paper >= 40
            && v.ink >= 30
            && v.ink == v.all
            && v.lines >= 30
            && v.lines == v.total_lines
        || v.paper >= 40 && v.cover >= 10 && v.ink >= 30
        || v.ink >= 100 && v.cover >= 8 && v.flat * 2 < v.paper && v.grain > 18
        || v.step[1] > 45 && v.edge[1] >= 22 && v.grain >= 15
        || v.step[2] >= 56 && v.paper >= 30 && v.cover >= 10
}

type Pick = Option<(&'static str, Quad)>;

impl Profile {
    // Retaining at least four fifths of both kinds of evidence
    // leaves room for isolated marks on a desk or a neighbouring page.
    fn encloses(&self, r: &Quad, panel: &Quad, t: Profile) -> bool {
        self.area >= 2. * t.area
            && self.area <= 0.8
            && self.ink * 5 >= 4 * t.all
            && self.lines * 5 >= 4 * t.total_lines
            && panel.iter().all(|&(x, y)| quad_contains(r, 1., x, y))
    }

    fn recovers_rows(&self, r: &Quad, q: &Quad, previous: Profile) -> bool {
        let reach = 0.30 * polygon_area(q).sqrt();
        skew(q) > 1.25
            && self.lines > previous.lines
            && self.ink > previous.ink
            && self.paper + 5 >= previous.paper
            && (0..4).all(|i| dist(q[i], r[i]) <= reach)
    }

    fn fragment(&self) -> bool {
        self.area < 0.20 && self.ink * 2 < self.all && self.lines * 2 < self.total_lines
    }

    fn supported(&self, q: &Quad) -> bool {
        !(self.step[3] < 12 && self.edge[1] < 8 && (self.paper < 50 || self.cover < 4)
            || skew(q) > 1.85 && self.cover < 20
            || self.paper < 20 && self.grain > 60 && self.edge[0] < 20)
    }
    fn dense(&self) -> bool {
        self.area < 0.27
            && self.cover >= 24
            && self.grain >= 45
            && self.ink >= 80
            && self.edge[0] >= 5
            && self.edge[1] >= 8
            && self.edge[3] >= 22
            && self.step[3] >= 35
    }
    fn contains_print(&self) -> bool {
        let complete = self.edge[0] >= 15 && self.step[0] >= 12;
        let captured = self.ink * 100 / self.all.max(1);
        if self.edge[0] >= 16
            && self.step[0] >= 5
            && self.edge[1] >= 24
            && self.area < 0.3
            && self.paper >= 50
            && self.grain >= 20
            && self.ink >= 12
            && self.cover <= 6
        {
            return true;
        }
        if complete {
            let art = self.area >= 0.09 && self.grain >= 15 && self.all <= 120;
            return (captured >= 55 || art)
                && (self.ink >= 12 || art && self.ink >= 4 && self.all >= 12);
        }
        self.ink >= 12
            && self.paper >= 38
            && captured >= 87
            && (self.edge[0] >= 5 || self.area >= 0.25 || self.edge[1] >= 24 && self.cover >= 50)
            && (self.edge[1] >= 16 && self.step[1] >= 9
                || self.edge[0] >= 5 && self.edge[2] > 24 && self.step[2] >= 42 && self.paper >= 55)
    }
    // Compare with the current page before ranking. Expanding a panel
    // needs more print. Shrinking a likely desk needs a much stronger
    // border. A sideways correction must keep almost all detected ink.
    fn improves(&self, t: &Profile) -> bool {
        let small = t.area < 0.25
            && self.area * 1.4 < t.area
            && self.edge[0] >= 20
            && self.step[0] > 40
            && t.step[1] < 10
            && self.ink >= t.ink
            && self.cover > t.cover;
        let fragment = (t.area < 0.20
            || t.step[0] < 12
                && self.ink * 100 >= 99 * self.all
                && self.edge[0] >= 14
                && self.area < 1.5 * t.area)
            && self.area > 1.15 * t.area
            && self.ink * 100 > t.ink * 115
            && (self.cover * 4 >= t.cover * 3
                || self.ink >= 2 * t.ink && self.edge[0] >= 20 && self.ink * 100 >= self.all * 95)
            && self.edge[1] >= 20
            && self.step[0] >= 18
            && self.ink * 3 >= 2 * self.all;
        let desk = t.area > 0.45
            && t.step[1] < 10
            && self.area * 2. < t.area
            && self.edge[0] >= 18
            && self.ink * 5 >= t.ink * 2;
        let book = t.area > 0.60
            && t.step[3] < 12
            && self.dense()
            && self.edge[1] >= 22
            && self.cover >= t.cover + 12;
        let shifted = t.area > 0.55
            && t.step[3] < 25
            && self.area > t.area * 0.9
            && self.step[1] >= 12
            && self.paper > 50
            && self.edge[2] > 20
            && self.ink * 10 >= t.ink * 9
            && self.cover >= 10;
        let skewed = t.area > 0.25
            && t.step[1] < 10
            && t.edge[1] < 10
            && self.ink > t.ink
            && self.ink >= t.all
            && self.cover >= t.cover
            && self.step[0] >= 8
            && self.edge[0] >= 16
            && self.area >= 0.6 * t.area
            && self.area < t.area
            && self.step[2] >= 20;
        small || book || shifted || skewed || (fragment || desk) && self.contains_print()
    }
    fn stands_alone(&self, fill: i32) -> bool {
        let captured = self.ink * 100 / self.all.max(1);
        // A broad patch of print can bridge a gap between sheets. On a
        // nearly full sensor, keep the frame. A tint alone cannot tell
        // the outer extent of the text from the edge of the paper.
        if self.area > 0.60 {
            return false;
        }
        if self.area > 0.1
            && self.area < 0.5
            && self.ink >= 8
            && self.grain >= 15
            && self.edge[0] >= 20
            && self.step[0] >= 15
            && captured >= 95
        {
            return true;
        }
        // Strongly dyed media may have no near-neutral substrate.
        if self.edge[0] >= 24
            && self.step[0] >= 15
            && self.lines >= 60
            && self.lines * 10 >= self.total_lines * 9
            && self.grain >= 20
        {
            return true;
        }
        if fill < 60 || self.area > 0.48 && (self.cover < 25 || self.edge[1] < 18) {
            return false;
        }
        if self.all >= 130
            && captured < 90
            && self.cover > 6
            && !(self.area < 0.25 && self.edge[0] >= 15 && captured >= 80)
        {
            return false;
        }
        if self.area >= 0.35 && (self.lines * 4 < self.total_lines * 3 || captured < 93) {
            return false;
        }
        if self.ink > 70 && self.flat * 2 < self.paper {
            return false;
        }
        if self.cover < 6 && self.area > 0.25 && self.paper < 50 {
            return false;
        }
        self.contains_print()
    }
}
impl View<'_> {
    // Fit one straight side near a coarse boundary. Require contrast
    // along its length, not just a strong edge on a single scanline.
    // Anchor the ends independently to allow perspective. A small cost
    // for moving and rotating the side favours nearby parallel edges.
    fn align_side(&self, q: &Quad, s: usize) -> Option<(f32, f32)> {
        let (x, y) = q[s];
        let (u, v) = q[(s + 1) % 4];
        let (dx, dy) = (u - x, v - y);
        let len = dx.hypot(dy);
        if len < 60. {
            return None;
        }
        // Look one tile in and up to three tiles out into the margin.
        const IN: i32 = 12;
        const OUT: i32 = 36;
        let mut votes = [[0; (IN + OUT + 1) as usize]; 32];
        for (j, row) in votes.iter_mut().enumerate() {
            let t = (j as f32 + 4.) / 40.;
            let sample = |r: f32| self.sample(x + dx * t + dy * r / len, y + dy * t - dx * r / len);
            for (k, vote) in row.iter_mut().enumerate() {
                let r = k as f32 - IN as f32;
                if let (Some(a), Some(b)) = (sample(r - 2.), sample(r + 2.)) {
                    // Relative contrast recovers dark paper on a dark
                    // surface. Limit both shadow gain and isolated glare.
                    let bright = a.into_iter().chain(b).max().unwrap();
                    *vote = (delta(a, b) * 192 / (64 + bright)).min(96);
                }
            }
        }
        let mut best = None;
        let mut high = 10 * votes.len() as i32;
        for a in -IN..=OUT {
            for b in -IN..=OUT {
                if (a - b).abs() as f32 > len * 0.14 {
                    continue;
                }
                // Interpolate at the same positions used to sample votes.
                // With t in [4/40, 35/40] the rounded shift stays between
                // the two endpoints, including for a negative slope.
                let mut score = -3 * (a.abs() + b.abs()) - 6 * (a - b).abs();
                for (j, row) in votes.iter().enumerate() {
                    let shift = a + ((b - a) * (j as i32 + 4) + 20).div_euclid(40);
                    score += row[(IN + shift) as usize];
                }
                if score > high {
                    high = score;
                    best = Some((a as f32, b as f32));
                }
            }
        }
        best
    }

    // Most of the print may lie outside a sharply defined illustration.
    // Use a mask or a box of line cells (including reversed type) only
    // as a starting point. Require four fitted sides, preserve the
    // illustration, and measure retained print again after fitting.
    fn surrounding_page(&self, q: &Quad, panel: &Quad, t: Profile, tiles: &[Tile]) -> Option<Quad> {
        let mut offsets = [(0., 0.); 4];
        for (s, offset) in offsets.iter_mut().enumerate() {
            *offset = self.align_side(q, s)?;
        }
        // The measured corners must be real. Only the protective margins
        // may run off the sensor. Recheck the geometry after clipping them.
        let fit = tapered(q, offsets)?;
        if super::bound(fit, self.w, self.h) != fit {
            return None;
        }
        let r = tapered(q, offsets.map(|(a, b)| (a + 3., b + 3.)))?;
        let r = expand(&self.borders(r).unwrap_or(r), [4.; 4])?;
        let r = super::bound(r, self.w, self.h);
        let b = self.profile(&r, tiles);
        (clockwise_page(&r)
            && skew(&r) <= 1.8
            && b.encloses(&r, panel, t)
            && b.edge[1] >= 18
            && b.step[1] >= 20)
            .then_some(r)
    }

    // A few isolated marks or a whole desk covered in grain do not
    // establish that the panel belongs to a larger printed surface.
    fn print_group(&self, panel: &Quad, tiles: &[Tile], mark: fn(&Tile) -> bool) -> Option<Quad> {
        // Two tiles allow for an unprinted gutter around an illustration.
        let gutter = expand(panel, [24.; 4])?;
        let mut close = 0;
        let block = self.cluster(tiles, mark, |p| {
            close += i32::from(
                !quad_contains(panel, 1., p.x, p.y) && quad_contains(&gutter, 1., p.x, p.y),
            );
        })?;
        (close >= 3 && polygon_area(&block) <= 0.8 * (self.w * self.h) as f32).then_some(block)
    }

    fn cluster(
        &self,
        tiles: &[Tile],
        mark: fn(&Tile) -> bool,
        mut observe: impl FnMut(&Tile),
    ) -> Option<Quad> {
        let stride = (self.w - 4) / 12;
        // Require two other marked cells in the 3x3 neighbourhood.
        let points = tiles
            .iter()
            .enumerate()
            .filter(|(_, p)| mark(p))
            .filter(|&(i, p)| {
                let nearby =
                    &tiles[i.saturating_sub(stride + 1)..(i + stride + 2).min(tiles.len())];
                nearby
                    .iter()
                    .filter(|b| mark(b) && (p.x - b.x).abs() <= 12. && (p.y - b.y).abs() <= 12.)
                    .nth(2)
                    .is_some()
            })
            .map(|(_, p)| {
                observe(p);
                (p.x as i32, p.y as i32)
            });
        tile_bounds(points)
    }

    fn complete_page(&self, q: Quad, t: Profile, tiles: &[Tile]) -> Pick {
        if !t.fragment() {
            return None;
        }
        let ("surface", r) =
            choose_surface(self, tiles, Some(t), Some(("hold", q)), &Surfaces::new())?
        else {
            return None;
        };
        self.profile(&r, tiles)
            .encloses(&r, &q, t)
            .then_some(("surface", r))
    }

    // A single price tag on a desk must not veto checking reversed type.
    // Reuse the same selection and retention checks for both polarities.
    fn check_panel(&self, q: Quad, t: Profile, tiles: &[Tile]) -> Pick {
        if let Some(out) = self.complete_page(q, t, tiles) {
            return Some(out);
        }
        let gray: Vec<_> = self.g.iter().map(|v| !v).collect();
        let colour: Vec<_> = self.rgb.iter().map(|p| p.map(|v| !v)).collect();
        let reversed = View {
            rgb: &colour,
            g: &gray,
            ..*self
        };
        let marks = reversed.tiles();
        let other = reversed.profile(&q, &marks);
        // If one side runs into the sensor, the weak proposal may be
        // just half of a spread. A whole sheet must retain the print too.
        let block = |v: Profile, cells: &[Tile]| {
            let partial = if v.area < 0.20 {
                v.fragment()
            } else {
                v.ink * 5 < 4 * v.all && v.lines * 5 < 4 * v.total_lines
            };
            if !partial || v.total_lines < 30 {
                return None;
            }
            self.print_group(&q, cells, |p| p.text)
        };
        let normal = block(t, tiles);
        let inverse = block(other, &marks);
        if normal.is_none() && inverse.is_none() {
            return None;
        }
        if t.area >= 0.20 {
            return Some(("hold", q));
        }
        if let Some(out) = reversed.complete_page(q, other, &marks) {
            return Some(out);
        }
        // Reuse the same four-side fit from grouped marks if a stray
        // stroke stretched the original box. Count ALL cells at acceptance.
        let lines = self.print_group(&q, tiles, |p| p.lines);
        for bounds in [normal, inverse, lines].into_iter().flatten() {
            for (view, profile, cells, group) in [
                (self, t, tiles, normal),
                (&reversed, other, marks.as_slice(), inverse),
            ] {
                if group.is_some() {
                    if let Some(r) = view.surrounding_page(&bounds, &q, profile, cells) {
                        return Some(("surface", r));
                    }
                }
            }
        }
        Some(("hold", q))
    }

    // Three sides can be visible while the fourth continues out of
    // frame. Refit only if the supported sides imply an off-sensor end,
    // the print remains and the opposite lengths agree.
    fn sensor_edge(&self, q: Quad, t: &Profile, tiles: &[Tile]) -> Option<Quad> {
        let Self { rgb, w, h, .. } = *self;
        if t.edge[0] < 5
            && t.edge[1] >= 18
            && t.step[2] > 70
            && t.step[0] < 8
            && t.area > 0.3
            && q.iter()
                .all(|&(x, y)| x.min(y).min(w as f32 - x).min(h as f32 - y) > 2.)
        {
            if let Some(r) = super::enclosed::refit(q, rgb, w, h) {
                if self.profile(&r, tiles).ink >= t.ink
                    && skew(&r) < 1.15
                    && r != super::bound(r, w, h)
                {
                    let mut out = super::bound(r, w, h);
                    for i in 0..4 {
                        for j in [(i + 1) % 4, (i + 3) % 4] {
                            if out[i].0 != r[i].0 && (out[j].0 - out[i].0).abs() < w as f32 * 0.08 {
                                out[j].0 = out[i].0
                            }
                            if out[i].1 != r[i].1 && (out[j].1 - out[i].1).abs() < h as f32 * 0.08 {
                                out[j].1 = out[i].1
                            }
                        }
                    }
                    if clockwise_page(&out) {
                        return Some(out);
                    }
                }
            }
        }
        None
    }
}

// Only outlines and their fill ratios are shared. Keep the cache local
// to this proxy and never reuse it for a different image or polarity.
type Surfaces = std::cell::OnceCell<Vec<(Quad, i32)>>;

pub(super) fn review(rgb: &[Pixel], g: &[u8], w: usize, h: usize, page: Pick) -> Pick {
    let view = View { rgb, g, w, h };
    let tiles = view.tiles();
    let cache = Surfaces::new();
    let result = propose(&view, &tiles, page, &cache);
    view.check_extent(&tiles, result, &cache).or(result)
}

fn propose(view: &View<'_>, tiles: &[Tile], page: Pick, cache: &Surfaces) -> Pick {
    let View { w, h, .. } = *view;
    // The inner-grid veto has already returned in detect(). Other
    // tentative holds remain the default if no independent surface is
    // supported. They never turn into a contour fallback.
    let original = page
        .filter(|(kind, _)| *kind != "hold")
        .map(|(_, q)| view.profile(&q, tiles));
    if let Some((_, q)) = page {
        let t = original.unwrap_or_else(|| view.profile(&q, tiles));
        let panel =
            original.is_some() && t.area < 0.20 && (t.cover < 6 || t.fragment() && t.paper < 50);
        let clipped = t.area >= 0.20
            && t.paper < 50
            && t.cover < 6
            && t.step[1] < 12
            && q.iter()
                .any(|&(x, y)| x.min(y).min(w as f32 - x).min(h as f32 - y) <= 0.);
        if clockwise_page(&q) && (panel || clipped) {
            if let Some(out) = view.check_panel(q, t, tiles) {
                return Some(out);
            }
        }
    }
    if original.is_none() {
        if let Some(r) = view.low_light(tiles) {
            return Some(("surface", r));
        }
    }
    if original.is_none_or(|v| v.area > 0.6) {
        if let Some(r) = view.inset(tiles) {
            return Some(("surface", r));
        }
    }
    if let (Some(t), Some((_, q))) = (original, page) {
        if !clockwise_page(&q) {
            return page;
        }
        if let Some(r) = view.spread(q, t, tiles) {
            return Some(("rim", r));
        }
        if !t.supported(&q) {
            return Some(("hold", q));
        }
        if t.step[2] > 50 {
            if let Some(larger) = view.borders(q) {
                return Some(("rim", larger));
            }
        }
        if t.step[0] > 25
            && t.paper >= 40
            && t.flat * 2 < t.paper
            && t.edge[0] >= 20
            && t.grain >= 25
            && t.area >= 0.25
        {
            let c = quad_center(&q);
            let r = q.map(|(x, y)| (x + (x - c.0) * 0.08, y + (y - c.1) * 0.08));
            if super::bound(r, w, h) == r && view.light_margin(&q, &r) {
                return Some(("rim", r));
            }
        }
        if let Some(out) = view.sensor_edge(q, &t, tiles) {
            return Some(("surface", out));
        }
        // Only seek a replacement for a possible fragment or a large,
        // weakly separated surface. Leave well supported pages alone.
        if t.area < 0.20 {
            if t.step[1] >= 10 && t.ink * 115 >= t.all * 100 {
                return page;
            }
        } else if t.step[1] >= 10 && (t.step[0] >= 12 || t.ink * 115 >= t.all * 100) {
            return page;
        }
    }
    if !tiles.iter().any(|t| t.text) {
        return page;
    }
    choose_surface(view, tiles, original, page, cache)
}

fn choose_surface(
    view: &View<'_>,
    tiles: &[Tile],
    original: Option<Profile>,
    page: Pick,
    cache: &Surfaces,
) -> Pick {
    let View { rgb, w, h, .. } = *view;
    let mut best = None;
    // Prefer the bounding box of line cells when it follows a
    // boundary. If it straddles a fold, try a colour mask instead.
    let fragment = original
        .zip(page.map(|(_, q)| q))
        .filter(|(t, _)| t.fragment());
    let mut surround = fragment.and_then(|_| {
        tile_bounds(
            tiles
                .iter()
                .filter(|p| p.lines)
                .map(|p| (p.x as i32, p.y as i32)),
        )
        .filter(|r| view.profile(r, tiles).edge[0] >= 12)
    });
    let seek_mask = fragment.is_some() && surround.is_none();
    let mut support = 0;
    let mut straight = None;
    let mut high = 0;
    view.visit(cache, |q, f| {
        if skew(&q) > 1.8 || polygon_area(&q) > 0.86 * (w * h) as f32 {
            return;
        }
        let v = view.profile(&q, tiles);
        if v.flat < 12 && v.step[0] < 15 || v.ink < 4 {
            return;
        }
        if seek_mask
            && v.step[0] >= 6
            && v.edge[1] >= 20
            && v.edge[1] > support
            && super::bound(q, w, h) == q
            && fragment.is_some_and(|(t, inner)| v.encloses(&q, &inner, t))
        {
            support = v.edge[1];
            surround = Some(q);
        }
        // Keep a second fit from the same masks. Unlike the primary
        // score, fill is not inflated by the contrast of a dark fold.
        if original.is_none()
            && skew(&q) <= 1.15
            && v.edge[1] >= 12
            && v.step[2] >= 12
            && super::bound(q, w, h) == q
            && straight.is_none_or(|(_, _, fill)| f > fill)
        {
            straight = Some((q, v, f));
        }
        let ok = match original {
            Some(t) => v.improves(&t),
            None => {
                // A patterned background can generate more total strokes than
                // a small card. Require concentration relative to the whole view,
                // so a column from a uniformly printed page cannot stand alone.
                let concentrated = v.ink * 3 >= v.all && v.ink as f32 >= 2. * v.area * v.all as f32;
                v.stands_alone(f)
                    || v.dense()
                        && (v.step[0] >= 12 && v.edge[1] >= 22 && concentrated
                            || v.lines >= 50 && v.lines * 5 >= v.total_lines * 4)
            }
        };
        if !ok {
            return;
        }
        // Cap each term so a single dark edge or a dense paragraph
        // cannot outweigh the other sides and the rest of the page.
        let score = f + v.step[0].min(22) - ((skew(&q) - 1.3).max(0.) * 60.) as i32
            + v.edge.iter().map(|&n| n.min(24)).sum::<i32>()
            + v.ink * 100 / v.all.max(1)
            + v.cover.min(25);
        if score > high {
            let q = super::bound(q, w, h);
            if clockwise_page(&q) && skew(&q) < 1.85 {
                best = Some((q, v));
                high = score
            }
        }
    });
    if let (Some((t, inner)), Some(r)) = (fragment, surround) {
        if let Some(out) = view.surrounding_page(&r, &inner, t, tiles) {
            return Some(("surface", out));
        }
    }
    let Some((mut q, v)) = best else { return page };
    // When a curled page narrows through a row of text, prefer
    // a fuller mask of the same sheet if it also retains more print.
    if let Some((r, b, _)) = straight {
        if b.recovers_rows(&r, &q, v) {
            let padded = expand(&r, [4.; 4])
                .map(|p| super::bound(p, w, h))
                .filter(clockwise_page)
                .unwrap_or(r);
            return Some(("surface", padded));
        }
    }
    if v.edge[0] == 0 && v.edge[1] >= 24 && v.cover > 50 {
        return Some(("surface", q));
    }
    if v.dense() || v.area < 0.25 && skew(&q) > 1.2 || v.cover >= 30 && v.edge[0] == 0 {
        if let Some(refit) = super::enclosed::refit(q, rgb, w, h) {
            let change = view.profile(&refit, tiles);
            if clockwise_page(&super::bound(refit, w, h))
                && change.ink * 100 >= v.ink * 96
                && change.lines * 100 >= v.lines * 94
            {
                q = super::bound(refit, w, h);
            }
        }
    }
    if let Some(larger) = view.borders(q) {
        q = larger
    }
    if let Some(tight) = view.print_box(&q, &v, tiles) {
        return Some(("surface", tight));
    }
    let faint = v.cover < 10 && v.step[3] < 45;
    let outer = if v.edge[0] >= 15 && v.step[0] > 20 && v.ink * 2 < v.all && v.grain > 25 {
        polygon_area(&q).sqrt() * 0.085
    } else if faint {
        polygon_area(&q).sqrt() * 0.08
    } else if v.grain > 60 && v.edge[0] >= 15 {
        7.
    } else {
        3.
    };
    let safety = if faint {
        weak_margins(&q, outer)
    } else {
        [(outer, outer); 4]
    };
    let padded = tapered(&q, safety)
        .map(|r| super::bound(r, w, h))
        .filter(clockwise_page)
        .unwrap_or(q);
    Some(("surface", padded))
}

// A sheet at the side can miss the optical centre. Require the other
// three borders, concentrated print and exactly one clipped side.
pub(in super::super) fn side_sheet(rgb: &[Pixel], g: &[u8], w: usize, h: usize, q: &Quad) -> bool {
    let v = View { rgb, g, w, h };
    let t = v.profile(q, &v.tiles());
    let clipped = q.map(|(x, y)| [x, y, w as f32 - x, h as f32 - y]);
    let cut = (0..4)
        .filter(|&i| (0..4).any(|axis| clipped[i][axis].max(clipped[(i + 1) % 4][axis]) < 0.5))
        .count();
    // A line of print can coincide with the fixed edge sampling distance.
    // Require strong median contrast over multiple depths in that case.
    cut == 1
        && (t.edge[1] >= 22 || t.step[1] >= 100)
        && t.step[1] >= 35
        && t.cover >= 40
        && t.ink * 10 >= t.all * 9
        && skew(q) < 1.4
}

impl View<'_> {
    // Measure edges near the texture, then add breathing room for blank
    // ends. A very dark frame may contain only one island of dim print.
    fn low_light(&self, tiles: &[Tile]) -> Option<Quad> {
        let peak = tiles.iter().map(|t| t.tone).max()?;
        if peak >= 120 {
            return None;
        }
        let printed = tiles.iter().filter(|t| t.dim && t.tone >= peak * 2 / 3);
        let rect = tile_bounds(printed.map(|t| (t.x as i32, t.y as i32)))?;
        let border = expand(&rect, [24.; 4])?;
        if self.profile(&border, tiles).step[2] <= 12 {
            return None;
        }
        let b = super::bound(
            expand(&rect, [0.10 * self.w.max(self.h) as f32; 4])?,
            self.w,
            self.h,
        );
        let v = self.profile(&b, tiles);
        (clockwise_page(&b) && v.lines >= 10 && v.lines * 5 >= 4 * v.total_lines && v.area < 0.5)
            .then_some(b)
    }
    fn spread(&self, q: Quad, t: Profile, tiles: &[Tile]) -> Option<Quad> {
        // On a spread, a curl can make the line fit converge inwards
        // below the fold. Keep a margin when dense print crosses the
        // extrapolated edge near a corner.
        if t.cover <= 50
            || t.total_lines <= 200
            || t.lines >= t.total_lines
            || t.step[0] != 0
            || skew(&q) <= 1.25
        {
            return None;
        }
        let mut extension = [(0., 0.); 4];
        for i in 0..4 {
            let (a, b) = q[i];
            let (x, y) = q[(i + 1) % 4];
            let len = dist(q[i], q[(i + 1) % 4]);
            let d = |p: &Tile| ((p.x - a) * (y - b) - (p.y - b) * (x - a)) / len;
            let mut outside = tiles
                .iter()
                .filter(|p| p.text && p.lines)
                .map(d)
                .filter(|&r| r > 0. && r < 0.14 * len)
                .collect::<Vec<_>>();
            if outside.len() >= 4 {
                outside.sort_by(f32::total_cmp);
                let near = dist(q[(i + 3) % 4], q[i]);
                let far = dist(q[(i + 1) % 4], q[(i + 2) % 4]);
                // Compensate for the narrowing only at the end that is
                // losing print. An isolated outlier cannot drive the fit.
                let margin = outside[outside.len() - 2] + 14.;
                let narrow = ((near - far) * 0.5).clamp(-margin * 1.4, margin * 1.4);
                let wider = margin + 1.25 * narrow.abs();
                let tighter = margin - 0.5 * narrow.abs();
                extension[i] = if narrow < 0. {
                    (wider, tighter)
                } else {
                    (tighter, wider)
                };
            }
        }
        if !extension.iter().any(|v| v.0 > 0.) {
            return None;
        }
        let r = super::bound(tapered(&q, extension)?, self.w, self.h);
        (clockwise_page(&r) && self.profile(&r, tiles).ink > t.ink).then_some(r)
    }
}

impl View<'_> {
    // When the ends of a side land on different axes of the sensor,
    // clamping them may have cut a diagonal across the last printed row.
    fn across_corner(&self, q: &Quad) -> bool {
        let on_x = |(x, _): (f32, f32)| x <= 0. || x >= self.w as f32;
        let on_y = |(_, y): (f32, f32)| y <= 0. || y >= self.h as f32;
        (0..4).any(|i| {
            let (a, b) = (q[i], q[(i + 1) % 4]);
            on_x(a) && on_y(b) || on_y(a) && on_x(b)
        })
    }

    // Reconcile an uncertain crop with the extent of the print. A panel or a
    // fold may have a higher local contrast than the page. Keep a strong
    // outline, including a small card surrounded by unrelated text.
    fn check_extent(&self, tiles: &[Tile], result: Pick, cache: &Surfaces) -> Pick {
        let old = result.filter(|(kind, _)| *kind != "hold");
        let prev = old.map(|(_, q)| self.profile(&q, tiles));
        if let (Some(p), Some((kind, q))) = (prev, old) {
            if p.step[0] >= 20 && p.edge[0] >= 18 {
                return None;
            }
            if matches!(kind, "surface" | "enclosed") && p.step[1] >= 40 && p.edge[1] >= 20 {
                if let Some(r) = self.band_edges(q, true) {
                    return Some(("rim", r));
                }
            }
            if p.step[1] >= 20
                && p.edge[1] >= 12
                && p.ink * 10 >= p.all * 9
                && p.lines * 10 >= p.total_lines * 9
            {
                return None;
            }
            // A glint can be a long way from the centre of the card. The
            // replacement must stand alone and explain both kinds of ink.
            let desk = p.area > 0.75 && p.edge[1] == 0 && p.cover < 10;
            if (p.fragment() || desk) && p.all >= 50 && p.total_lines >= 40 {
                if let Some(("surface", r)) = choose_surface(self, tiles, None, None, cache) {
                    let u = self.profile(&r, tiles);
                    if u.ink * 10 >= p.all * 9
                        && u.lines * 10 >= p.total_lines * 9
                        && (!desk || u.edge[1] > 0 && u.area * 1.4 < p.area)
                    {
                        return Some(("surface", r));
                    }
                }
            }
        }
        let t = tile_bounds(
            tiles
                .iter()
                .filter(|p| p.text)
                .map(|p| (p.x as i32, p.y as i32)),
        )?;
        let b = self.profile(&t, tiles);
        if b.paper < 50 {
            return None;
        }
        // A short piece of a receipt can have a convincing fold at one
        // end. Require dense print and independently measured edges.
        let misses_rows = prev.is_none_or(|p| {
            let cut = p.area < 0.65
                && (p.lines * 100 < p.total_lines * 97
                    || p.lines < p.total_lines && old.is_some_and(|(_, q)| self.across_corner(&q)))
                && (p.step[1] < 15 || p.lines * 10 < p.total_lines * 9);
            (cut || p.area > 0.85) && p.edge[0] < 10 && p.edge[1] < 24 && p.ink * 4 >= p.all * 3
        });
        if misses_rows && b.ink >= 100 && b.total_lines >= 100 {
            if let Some(r) = self.receipt(tiles) {
                return Some(("surface", r));
            }
        }
        if b.paper < 70 || b.ink < 30 || b.cover < 8 {
            return None;
        }
        let curled = prev.zip(old).is_none_or(|(p, (_, q))| {
            p.area < 0.5
                && p.step[3] < 48
                && (p.ink * 10 < p.all * 9 && p.edge[0] < 5 || skew(&q) > 1.2)
        });
        let panel = prev.is_none_or(|p| p.area < 0.48);
        let split = prev.is_some_and(|p| p.ink * 5 < p.all * 4 && p.lines * 5 < p.total_lines * 4);
        if !curled && !panel && !split {
            return None;
        }
        let mut best = None;
        self.visit(cache, |q, f| {
            let tilt = skew(&q);
            if tilt > 1.5 || polygon_area(&q) > (self.w * self.h) as f32 * 0.8 {
                return;
            }
            let a = self.profile(&q, tiles);
            if a.ink * 5 < a.all * 4
                || a.lines * 5 < a.total_lines * 4
                || a.paper < 70
                || a.edge[1] < 12
                || a.step[2] < 12
                || a.cover < 8
            {
                return;
            }
            // Distinguish a split sheet, a curled print block and a spread
            // with one weak side along a fold. All need both kinds of ink.
            let closed = super::bound(q, self.w, self.h) == q;
            let fold = split
                && a.edge[1] >= 24
                && a.step[1] >= 20
                && prev.is_some_and(|p| a.ink * 4 > p.ink * 5 && a.lines * 4 > p.lines * 5);
            let curl = curled
                && (closed
                    || super::bound(q, self.w, self.h)
                        .iter()
                        .zip(q)
                        .all(|(&a, b)| dist(a, b) <= 6.))
                && f >= 80
                && a.flat >= 75
                && tilt < 1.2
                && a.area < 0.5
                && a.ink * 10 >= 9 * a.all
                && a.lines * 10 >= 9 * a.total_lines
                && a.step[3] < 40
                && a.edge[3] >= 15;
            // A weak side may be a gutter, but it cannot overturn an
            // explicit veto (for example, print on both sides of a panel).
            let spread = !matches!(result, Some(("hold", _)))
                && a.edge[1] >= 18
                && a.step[1] >= 32
                && a.edge[0] < 12
                && tilt < 1.25
                && prev.is_none_or(|p| p.area < a.area * 0.6);
            if !fold && !curl && !spread {
                return;
            }
            let score = (spread && closed, f + a.ink * 100 / a.all + a.edge[1]);
            if best.is_none_or(|(_, _, s)| score > s) {
                best = Some((q, spread, score))
            }
        });
        let (rect, spread, _) = best?;
        // A gutter can occupy a larger fraction of a spread than the
        // normal allowance for uncertainty at the mask boundary.
        let pad = if spread {
            polygon_area(&rect).sqrt() / 15.
        } else {
            5.
        };
        let r = super::bound(expand(&rect, [pad; 4])?, self.w, self.h);
        clockwise_page(&r).then_some(("surface", r))
    }

    fn receipt(&self, tiles: &[Tile]) -> Option<Quad> {
        // Look for one compact group of strokes rather than letting an
        // isolated mark on the desk set the direction of the whole page.
        let mut best = None;
        for mark in [(|t: &Tile| t.text) as fn(&Tile) -> bool, |t| t.lines] {
            let Some(group) = self.cluster(tiles, mark, |_| {}) else {
                continue;
            };
            let z = self.profile(&group, tiles);
            if z.area < 0.44
                && z.ink * 10 >= z.all * 9
                && z.cover >= 25
                && z.lines * 4 >= z.total_lines * 3
                && z.grain >= 35
                && z.paper >= 65
            {
                let score = z.ink + z.lines + z.cover;
                if best.is_none_or(|(_, s)| score > s) {
                    best = Some((group, score));
                }
            }
        }
        let (g, _) = best?;
        // Allow a tile and a half between the type and paper, then try
        // the wider margin of print_box. Demand three supported edges.
        for pad in [18., 28.] {
            let p = expand(&g, [pad; 4])?;
            if let Some(q) = super::enclosed::refit(p, self.rgb, self.w, self.h) {
                let a = self.profile(&q, tiles);
                if (a.edge[1] >= 18
                    && a.step[1] >= 30
                    && a.edge[2] >= 20
                    && (a.step[2] >= 64 || a.edge[0] >= 18)
                    || a.edge[2] >= 24 && a.step[2] >= 80 && a.lines * 10 >= 9 * a.total_lines)
                    && a.ink * 10 >= 9 * a.all
                    && a.lines * 10 >= 8 * a.total_lines
                    && a.area < 0.6
                {
                    return Some(q);
                }
            }
        }
        // If type reaches two adjacent sensor edges, clipping the corners
        // back to the sensor would cut a diagonal through the last row.
        let reaches_x = g.iter().any(|&(x, _)| x.min(self.w as f32 - x) < 18.);
        let reaches_y = g.iter().any(|&(_, y)| y.min(self.h as f32 - y) < 18.);
        let p = self.profile(&g, tiles);
        if reaches_x && reaches_y && p.lines * 10 >= p.total_lines * 9 && p.step[2] < 25 {
            return expand(&g, [40.; 4]);
        }
        None
    }
}

#[cfg(test)]
mod crop_confidence {
    use super::*;
    fn quad(x: f32, y: f32, u: f32, v: f32) -> Quad {
        [(x, y), (u, y), (u, v), (x, v)]
    }
    const W: usize = 384;
    const H: usize = 320;
    fn picture(f: impl Fn(usize, usize) -> Pixel) -> (Vec<Pixel>, Vec<u8>) {
        let rgb: Vec<_> = (0..W * H).map(|n| f(n % W, n / W)).collect();
        let g = rgb
            .iter()
            .map(|[r, g, b]| ((*r as u16 + 2 * (*g as u16) + *b as u16) / 4) as u8)
            .collect();
        (rgb, g)
    }
    mod crop_extent {
        use super::*;

        #[test]
        fn a_diagonal_across_the_sensor_corner_can_hide_a_single_row() {
            let (rgb, g) = picture(|_, _| [196; 3]);
            let view = View {
                rgb: &rgb,
                g: &g,
                w: W,
                h: H,
            };
            let mut q = quad(0., 85., 290., 244.);
            assert!(!view.across_corner(&q));
            q[2].1 = H as f32;
            assert!(view.across_corner(&q));
            q.rotate_left(1);
            assert!(view.across_corner(&q));
            q[2].0 = 10.;
            assert!(!view.across_corner(&q));
        }

        #[test]
        fn a_sloping_printed_band_needs_a_visible_end() {
            let q = quad(60., 85., 320., 290.);
            for on_desk in [true, false] {
                let (rgb, g) = picture(|x, y| {
                    if (60..320).contains(&x) && (85..290).contains(&y) {
                        [218; 3]
                    } else if (60..320).contains(&x)
                        && y < 85
                        && (!on_desk || y >= 72 - (x - 60) / 9)
                    {
                        [174, 58, 65]
                    } else {
                        [38; 3]
                    }
                });
                let view = View {
                    rgb: &rgb,
                    g: &g,
                    w: W,
                    h: H,
                };
                assert!(view.borders(q).is_none());
                let band = view.band_edges(q, true);
                if on_desk {
                    let r = band.expect("outer edge slopes across scan lines");
                    assert!(r[0].1 < 60. && r[0].1 > 45.);
                    assert_eq!(r[2], q[2]);
                } else {
                    assert!(band.is_none());
                }
            }
        }

        #[test]
        fn sparse_marks_must_not_tilt_a_receipt() {
            let (rgb, g) = picture(|_, _| [207; 3]);
            let view = View {
                rgb: &rgb,
                g: &g,
                w: W,
                h: H,
            };
            let mut tiles = view.tiles();
            for p in &mut tiles {
                p.text = (95.0..250.).contains(&p.x) && (96.0..180.).contains(&p.y);
            }
            let bounds = |t: &[Tile]| view.cluster(t, |p| p.text, |_| {});
            let baseline = bounds(&tiles).expect("dense block");
            tiles[0].text = true;
            tiles[1].text = true;
            tiles.last_mut().unwrap().text = true;
            assert_eq!(bounds(&tiles), Some(baseline));
            assert!(
                view.receipt(&tiles).is_none(),
                "print alone is not a paper edge"
            );
        }

        #[test]
        fn a_well_separated_card_does_not_need_another_mask_search() {
            let q = quad(96., 90., 274., 225.);
            let (rgb, g) = picture(|x, y| {
                if (96..274).contains(&x) && (90..225).contains(&y) {
                    [220; 3]
                } else {
                    [42; 3]
                }
            });
            let view = View {
                rgb: &rgb,
                g: &g,
                w: W,
                h: H,
            };
            let cache = Surfaces::new();
            let tiles = view.tiles();
            let profile = view.profile(&q, &tiles);
            assert!(profile.step[0] >= 20 && profile.edge[0] >= 18);
            assert!(view
                .check_extent(&tiles, Some(("enclosed", q)), &cache)
                .is_none());
            assert!(cache.get().is_none());
        }

        #[test]
        fn no_cross_frame_mask_cache() {
            let mut results = Vec::new();
            for paper in [true, false] {
                let (rgb, g) = picture(|x, y| {
                    if paper && (85..285).contains(&x) && (80..249).contains(&y) {
                        [226; 3]
                    } else {
                        [26; 3]
                    }
                });
                let view = View {
                    rgb: &rgb,
                    g: &g,
                    w: W,
                    h: H,
                };
                let cache = Surfaces::new();
                let read = || {
                    let mut found = vec![];
                    view.visit(&cache, |q, f| found.push((q, f)));
                    found
                };
                results.push(read());
                assert_eq!(results.last().unwrap(), &read());
            }
            assert!(!results[0].is_empty());
            assert!(results[1].is_empty());
        }
    }

    #[test]
    fn header_requires_a_second_transition() {
        let q = quad(69., 88., 306., 270.);
        for desk in [true, false] {
            let (rgb, g) = picture(|x, y| {
                if (69..306).contains(&x) && (88..270).contains(&y) {
                    [226; 3]
                } else if (69..306).contains(&x) && y < 88 && (y >= 69 || !desk) {
                    [78, 110, 68]
                } else {
                    [34; 3]
                }
            });
            let view = View {
                rgb: &rgb,
                g: &g,
                w: W,
                h: H,
            };
            let r = view.borders(q);
            if desk {
                let extended = r.expect("title outside the light panel");
                assert!(extended[0].1 <= 69. && extended[0].1 > 60.);
                assert_eq!(extended[2], q[2]);
            } else {
                assert!(r.is_none());
            }
        }
    }
    #[test]
    fn inner_panel_needs_lighter_opposite_margins() {
        for border in [true, false] {
            let (rgb, g) = picture(|x, y| {
                if (64..320).contains(&x) && (64..256).contains(&y) {
                    [93, 106, 139]
                } else if border && (52..332).contains(&x) && (52..268).contains(&y) {
                    [192; 3]
                } else {
                    [20; 3]
                }
            });
            let v = View {
                rgb: &rgb,
                g: &g,
                w: W,
                h: H,
            };
            assert_eq!(
                v.light_margin(&quad(64., 64., 320., 256.), &quad(54., 54., 330., 266.)),
                border
            );
        }
    }
    #[test]
    fn keep_texture_without_a_physical_page() {
        let (rgb, g) = picture(|x, y| {
            let a = (50 + (17 * x + 31 * y) % 141) as u8;
            [a, 65, 50]
        });
        let q = quad(0., 80., W as f32, 214.);
        assert!(!credible_fallback(&rgb, &g, W, H, &q));
        assert!(review(&rgb, &g, W, H, None).is_none());
    }
    #[test]
    fn clear_sheet_survives_with_no_text() {
        let (rgb, g) = picture(|x, y| {
            if (60..300).contains(&x) && (44..264).contains(&y) {
                [220, 209, 189]
            } else {
                [55; 3]
            }
        });
        let q = quad(60., 44., 300., 264.);
        assert!(credible_fallback(&rgb, &g, W, H, &q));
        assert_eq!(
            review(&rgb, &g, W, H, Some(("paper", q))),
            Some(("paper", q))
        );
    }
    #[test]
    fn recover_printed_sheet_from_an_inner_panel() {
        let (rgb, g) = picture(|x, y| {
            if !(86..289).contains(&x) || !(52..263).contains(&y) {
                return [47, 39, 31];
            }
            if (104..271).contains(&x) && (71..240).contains(&y) && y % 9 < 2 && x % 11 < 9 {
                [39; 3]
            } else {
                [218, 210, 173]
            }
        });
        let small = quad(116., 100., 235., 176.);
        for old in [Some(("outline", small)), None] {
            let (_, q) = review(&rgb, &g, W, H, old).expect("page");
            assert!(clockwise_page(&q) && polygon_area(&q) < 61000.);
            for (x, y) in quad(105., 74., 267., 239.) {
                assert!(quad_contains(&q, 1., x, y), "{q:?}");
            }
        }
    }
    #[test]
    fn sensor_edge_cannot_cast_a_boundary_vote() {
        let (rgb, g) = picture(|x, _| if x < 60 { [18; 3] } else { [205; 3] });
        let v = View {
            rgb: &rgb,
            g: &g,
            w: W,
            h: H,
        };
        let p = v.profile(&quad(60., 0., W as f32, H as f32), &v.tiles());
        assert_eq!(p.edge, [0, 0, 0, 32]);
        assert_eq!(p.step, [0, 0, 0, 187]);
    }

    #[test]
    fn off_centre_needs_a_single_cut_side_and_print() {
        for printed in [true, false] {
            let (rgb, g) = picture(|x, y| {
                if x >= 152 || !(90..250).contains(&y) {
                    [26; 3]
                } else if printed && x < 139 && y % 10 < 2 && x % 9 < 7 {
                    [36; 3]
                } else {
                    [226; 3]
                }
            });
            let left = quad(0., 90., 152., 250.);
            assert!(super::super::ambiguous(&left, W as f32, H as f32));
            assert_eq!(side_sheet(&rgb, &g, W, H, &left), printed);
            assert!(!side_sheet(&rgb, &g, W, H, &quad(0., 0., 152., 250.)));
        }
    }
    #[test]
    fn strong_dark_document_must_reach_warp_too() {
        let (rgb, g) = picture(|x, y| {
            if (65..315).contains(&x) && (60..249).contains(&y) {
                [24; 3]
            } else {
                [244; 3]
            }
        });
        assert!(credible_fallback(
            &rgb,
            &g,
            W,
            H,
            &quad(65., 60., 315., 249.)
        ));
    }
    #[test]
    fn include_a_dark_coloured_logo_in_a_letterhead() {
        let (rgb, g) = picture(|x, y| {
            if !(81..306).contains(&x) || !(75..242).contains(&y) {
                return [62, 124, 167];
            }
            if x > 145 && y < 120 && x + y > 300 {
                return [134, 12, 23];
            }
            if x < 262 && x > 96 && (142..219).contains(&y) && y % 10 < 2 && x % 9 < 7 {
                [45; 3]
            } else {
                [229, 202, 185]
            }
        });
        let (_, q) = review(&rgb, &g, W, H, None).expect("card on a contrasting surface");
        for (x, y) in quad(86., 81., 299., 231.) {
            assert!(quad_contains(&q, 1., x, y), "{q:?}")
        }
        assert!(polygon_area(&q) < 60000.);
    }

    #[test]
    fn a_coloured_mat_is_not_an_extension_of_the_letterhead() {
        let (rgb, g) = picture(|x, y| {
            if !(52..337).contains(&x) || !(48..268).contains(&y) {
                [23; 3]
            } else if !(72..317).contains(&x) || !(68..248).contains(&y) {
                [152, 111, 75]
            } else {
                [228; 3]
            }
        });
        let view = View {
            rgb: &rgb,
            g: &g,
            w: W,
            h: H,
        };
        let q = quad(72., 68., 317., 248.);
        assert!(view.borders(q).is_none());
    }
    #[test]
    fn unsupported_perspective_cannot_cut_a_printed_column() {
        let (rgb, g) = picture(|x, y| {
            if (80..300).contains(&x) && (25..280).contains(&y) && y % 12 < 2 && x % 13 < 9 {
                [63; 3]
            } else {
                [161; 3]
            }
        });
        let bad = [(0., 0.), (380., 0.), (380., 202.), (0., 49.)];
        assert!(!credible_fallback(&rgb, &g, W, H, &bad));
    }
    #[test]
    fn light_backing_keeps_the_whole_insert() {
        let (rgb, g) = picture(|x, y| {
            if !(105..276).contains(&x) || !(60..250).contains(&y) {
                [251; 3]
            } else if y % 10 < 2 && x % 13 < 8 {
                [28; 3]
            } else {
                [192; 3]
            }
        });
        let view = View {
            rgb: &rgb,
            g: &g,
            w: W,
            h: H,
        };
        let r = view.inset(&view.tiles()).unwrap();
        for (x, y) in quad(106., 61., 275., 249.) {
            assert!(quad_contains(&r, 1., x, y));
        }
        assert!(polygon_area(&r) < (W * H / 2) as f32)
    }
    #[test]
    fn dim_strokes_must_belong_to_the_low_light_sheet() {
        for ink in [true, false] {
            let (rgb, g) = picture(|x, y| {
                if !(112..280).contains(&x) || !(51..263).contains(&y) {
                    [21; 3]
                } else if ink
                    && (130..263).contains(&x)
                    && (70..246).contains(&y)
                    && y % 10 < 2
                    && x % 13 < 9
                {
                    [25; 3]
                } else {
                    [82; 3]
                }
            });
            let view = View {
                rgb: &rgb,
                g: &g,
                w: W,
                h: H,
            };
            let out = view.low_light(&view.tiles());
            if ink {
                let sheet = out.expect("dark but printed sheet");
                for (x, y) in quad(119., 58., 270., 252.) {
                    assert!(quad_contains(&sheet, 1., x, y));
                }
            } else {
                assert!(out.is_none())
            }
        }
    }
    #[test]
    fn curling_edge_can_lose_a_column_even_with_high_coverage() {
        let (rgb, g) = picture(|x, y| {
            if !(48..330).contains(&x) || y > 292 {
                [48; 3]
            } else if x > 68 && x < 308 && y % 9 < 2 && x % 9 < 7 {
                [28; 3]
            } else {
                [218; 3]
            }
        });
        let v = View {
            rgb: &rgb,
            g: &g,
            w: W,
            h: H,
        };
        let tiles = v.tiles();
        let q = [(48., 0.), (330., 0.), (269., 290.), (48., 290.)];
        let p = v.profile(&q, &tiles);
        let new = v.spread(q, p, &tiles).expect("edge through dense type");
        assert!(v.profile(&new, &tiles).ink > p.ink);
        let full = quad(48., 0., 330., 292.);
        assert!(v.spread(full, v.profile(&full, &tiles), &tiles).is_none());
    }

    #[test]
    fn a_short_edge_does_not_pull_in_the_corners_of_a_faint_card() {
        let q = [(32., 36.), (252., 36.), (212., 242.), (72., 242.)];
        let padded = tapered(&q, weak_margins(&q, 14.)).unwrap();
        for (x, y) in quad(32., 36., 252., 242.) {
            assert!(quad_contains(&padded, 1., x, y))
        }
        let square = quad(40., 40., 260., 260.);
        assert_eq!(weak_margins(&square, 10.), [(10., 10.); 4]);
    }
    #[test]
    fn print_envelope_accounts_for_the_outer_half_of_a_cell() {
        let (rgb, g) = picture(|x, y| {
            if (63..325).contains(&x) && (110..210).contains(&y) && y % 9 < 2 && x % 10 < 8 {
                [23; 3]
            } else {
                [218; 3]
            }
        });
        let v = View {
            rgb: &rgb,
            g: &g,
            w: W,
            h: H,
        };
        let tiles = v.tiles();
        let q = quad(44., 84., 340., 234.);
        let profile = v.profile(&q, &tiles);
        let r = v.print_box(&q, &profile, &tiles).unwrap();
        let right = tiles
            .iter()
            .filter(|t| t.text)
            .map(|t| t.x)
            .fold(0., f32::max);
        assert!(quad_contains(&r, 1., right + 26., 160.));
        assert!(polygon_area(&r) <= polygon_area(&q) * 1.24)
    }

    #[test]
    fn a_paragraph_without_a_paper_boundary_is_not_a_card() {
        let (rgb, g) = picture(|x, y| {
            if (115..275).contains(&x) && (61..240).contains(&y) && x % 11 < 7 && y % 12 < 2 {
                [59; 3]
            } else {
                [249; 3]
            }
        });
        let v = View {
            rgb: &rgb,
            g: &g,
            w: W,
            h: H,
        };
        assert!(v.inset(&v.tiles()).is_none());
    }
    #[test]
    fn white_card_on_a_light_backing_keeps_the_print() {
        let (rgb, g) = picture(|x, y| {
            if !(104..274).contains(&x) || !(62..244).contains(&y) {
                return [247; 3];
            }
            if (118..260).contains(&x) && (68..236).contains(&y) && x % 8 < 6 && y % 9 < 2 {
                [45; 3]
            } else {
                [215, 220, 231]
            }
        });
        let v = View {
            rgb: &rgb,
            g: &g,
            w: W,
            h: H,
        };
        let t = v.tiles();
        let r = v.inset(&t).expect("card edges and print");
        assert!(polygon_area(&r) < (W * H / 2) as f32);
        for (x, y) in quad(115., 67., 261., 237.) {
            assert!(quad_contains(&r, 1., x, y))
        }
    }

    mod crop_stability {
        use super::*;

        fn panel() -> Quad {
            quad(80., 80., 150., 232.)
        }

        fn illustrated(left: usize, desk: u8, label: bool) -> (Vec<Pixel>, Vec<u8>) {
            picture(|x, y| {
                if label && (16..24).contains(&x) && (8..10).contains(&y) {
                    [20; 3]
                } else if !(left..332).contains(&x) || !(44..276).contains(&y) {
                    [desk; 3]
                } else if (80..150).contains(&x) && (80..232).contains(&y) {
                    [185, 113, 33]
                } else if (left + 20..314).contains(&x)
                    && (62..260).contains(&y)
                    && y % 10 < 2
                    && x % 17 < 12
                {
                    [202; 3]
                } else {
                    [110; 3]
                }
            })
        }

        #[test]
        fn fitted_edge_survives_padding_at_sensor() {
            for left in [5, 6, 8, 12] {
                let (mut rgb, mut g) = illustrated(left, 215, false);
                rgb.iter_mut().flatten().for_each(|v| *v = !*v);
                g.iter_mut().for_each(|v| *v = !*v);
                let view = View {
                    rgb: &rgb,
                    g: &g,
                    w: W,
                    h: H,
                };
                let tiles = view.tiles();
                let t = view.profile(&panel(), &tiles);
                let rough = quad(left as f32 + 1., 42., 334., 278.);
                let out = view
                    .surrounding_page(&rough, &panel(), t, &tiles)
                    .expect("visible page");
                assert!(out
                    .iter()
                    .all(|&(x, y)| (0.0..=W as f32).contains(&x) && (0.0..=H as f32).contains(&y)));
                assert!(clockwise_page(&out) && out[0].0 <= left as f32);
            }
        }

        #[test]
        fn isolated_mark_cannot_disable_light_print() {
            for label in [false, true] {
                let (rgb, g) = illustrated(48, 145, label);
                let (kind, q) = review(&rgb, &g, W, H, Some(("enclosed", panel()))).unwrap();
                assert_eq!(kind, "surface");
                assert!(quad(69., 63., 312., 258.)
                    .iter()
                    .all(|&(x, y)| quad_contains(&q, 1., x, y)));
            }
        }

        #[test]
        fn unresolved_printed_surface_keeps_the_frame() {
            let (rgb, g) = illustrated(48, 110, true);
            let pick = review(&rgb, &g, W, H, Some(("enclosed", panel())));
            assert!(matches!(pick, Some(("hold", _))), "{pick:?}");
        }

        #[test]
        fn a_printed_card_next_to_a_larger_sheet_is_still_a_card() {
            for adjacent in [false, true] {
                let (rgb, g) = picture(|x, y| {
                    if (80..150).contains(&x) && (80..232).contains(&y)
                        || adjacent && x >= 195 && (24..300).contains(&y)
                    {
                        [if y % 10 < 2 && x % 17 < 12 { 30 } else { 230 }; 3]
                    } else {
                        [60 + ((x * 3 + y * 7) % 17) as u8; 3]
                    }
                });
                let pick = Some(("enclosed", panel()));
                assert_eq!(review(&rgb, &g, W, H, pick), pick);
            }
        }
    }

    mod crop_boundary {
        use super::*;

        #[test]
        fn perspective_alone_is_not_evidence_of_a_missing_row() {
            let r = quad(90., 56., 302., 244.);
            let mut q = r;
            q[3].1 -= 48.;
            for printed in [true, false] {
                let (rgb, g) = picture(|x, y| {
                    if !(90..302).contains(&x) || !(56..244).contains(&y) {
                        [43; 3]
                    } else if printed
                        && (100..200).contains(&x)
                        && (210..236).contains(&y)
                        && y % 8 < 2
                        && x % 11 < 8
                    {
                        [40; 3]
                    } else {
                        [208; 3]
                    }
                });
                let view = View {
                    rgb: &rgb,
                    g: &g,
                    w: W,
                    h: H,
                };
                let tiles = view.tiles();
                let base = view.profile(&q, &tiles);
                let full = view.profile(&r, &tiles);
                assert_eq!(full.recovers_rows(&r, &q, base), printed);
                let neighbouring = quad(10., 56., 222., 244.);
                assert!(!full.recovers_rows(&neighbouring, &q, base));
            }
        }

        #[test]
        fn illustration_is_not_the_whole_printed_sheet() {
            for dark in [false, true] {
                let (rgb, g) = picture(|x, y| {
                    if !(48..332).contains(&x) || !(44..276).contains(&y) {
                        return [if dark { 215 } else { 32 }; 3];
                    }
                    if (80..150).contains(&x) && (80..232).contains(&y) {
                        return [185, 113, 33];
                    }
                    let stroke = (68..314).contains(&x)
                        && (62..260).contains(&y)
                        && y % 10 < 2
                        && x % 17 < 12;
                    let low = if dark { 110 } else { 38 };
                    [if stroke == dark { 202 } else { low }; 3]
                });
                let inner = quad(80., 80., 150., 232.);
                let (kind, q) = review(&rgb, &g, W, H, Some(("enclosed", inner))).unwrap();
                assert_eq!(kind, "surface");
                for (x, y) in quad(70., 65., 310., 255.) {
                    assert!(quad_contains(&q, 1., x, y), "{dark}: {q:?}");
                }
                assert!(polygon_area(&q) < 0.75 * (W * H) as f32);
            }
        }

        #[test]
        fn a_small_photo_on_a_dark_desk_is_not_a_spread() {
            let (rgb, g) = picture(|x, y| {
                if (98..158).contains(&x) && (100..214).contains(&y) {
                    [187, 125, 68]
                } else {
                    [46; 3]
                }
            });
            let page = Some(("enclosed", quad(98., 100., 158., 214.)));
            assert_eq!(review(&rgb, &g, W, H, page), page);
        }

        #[test]
        fn a_border_on_the_sensor_or_a_blank_side_cannot_vote() {
            let (rgb, g) = picture(|x, y| {
                if (64..306).contains(&x) && y >= 40 {
                    [90; 3]
                } else {
                    [25; 3]
                }
            });
            let view = View {
                rgb: &rgb,
                g: &g,
                w: W,
                h: H,
            };
            let q = quad(62., 48., 296., H as f32);
            assert!(view.align_side(&q, 0).is_some());
            assert!(view.align_side(&q, 2).is_none());
            assert!(view.align_side(&quad(80., 130., 280., 216.), 0).is_none());
        }

        #[test]
        fn a_nearby_sheet_must_contain_the_original_panel() {
            let t = Profile {
                area: 0.08,
                all: 60,
                total_lines: 90,
                ..Profile::default()
            };
            let b = Profile {
                area: 0.5,
                ink: 55,
                lines: 78,
                ..Profile::default()
            };
            let q = quad(50., 20., 325., 280.);
            let inset = quad(70., 45., 110., 220.);
            assert!(b.encloses(&q, &inset, t));
            assert!(!b.encloses(&q, &quad(40., 45., 110., 220.), t));
            assert!(!Profile { lines: 30, ..b }.encloses(&q, &inset, t));
            assert!(!Profile { ink: 10, ..b }.encloses(&q, &inset, t));
        }
    }
}
