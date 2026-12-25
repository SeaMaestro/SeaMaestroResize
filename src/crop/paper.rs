//! Page boundaries on the small, oriented detector image. Never read or resample
//! the original a second time. No assumed paper size, camera make or orientation.
use super::{dilate_rect, dist, find, homography, label_components, polygon_area, validate};
mod enclosed;
pub(super) mod support;
type Pt = (f32, f32);
type Quad = [Pt; 4];

// The first two columns of the image homography are the projected axes
// of one rectangle. Centre the coordinate system and undo focal scaling.
// The orthogonality constraint is singular for parallel vanishing lines.
pub(super) fn ratio(q: &Quad, w: f32, h: f32, f35: Option<u32>, visible: f32) -> Option<f32> {
    let d = w.hypot(h);
    let p = q.map(|(x, y)| ((x - w * 0.5) / d, (y - h * 0.5) / d));
    let (m, bad) = homography(&[(0., 0.), (1., 0.), (1., 1.), (0., 1.)], &p);
    if bad {
        return None;
    }
    let ab = m[0] * m[1] + m[3] * m[4];
    let z = m[6] * m[7];
    let f = f35.filter(|n| (10..=200).contains(n));
    let f2 = if let Some(mm) = f {
        (mm as f32 / 43.267).powi(2)
    } else {
        // Reject ill-conditioned calibration and sensor-clipped corners.
        if m[6].abs().min(m[7].abs()) < 0.035
            || q.iter()
                .any(|&(x, y)| x.min(y).min(w - x).min(h - y) < 0.003 * d)
        {
            return None;
        }
        let guess = -ab / z;
        if !(0.12..=1.36).contains(&guess) {
            return None;
        }
        guess
    };
    let norm = |i: usize| (m[i] * m[i] + m[i + 3] * m[i + 3] + f2 * m[i + 6].powi(2)).sqrt();
    let (a, b) = (norm(0), norm(1));
    let r = a / b;
    let change = (r / visible).ln().abs();
    if (ab + f2 * z).abs() <= 0.065 * a * b && change < 0.50 && (f.is_some() || change > 0.045) {
        Some(r)
    } else {
        None
    }
}

#[derive(Clone, Copy, Default)]
struct Line {
    k: f32,
    b: f32,
    support: f32,
}
impl Line {
    fn at(self, x: f32) -> f32 {
        self.k * x + self.b
    }
    fn intersect(self, vertical: Line) -> Option<Pt> {
        let d = 1. - self.k * vertical.k;
        if d < 0.17 {
            return None;
        }
        let x = vertical.at(self.b) / d;
        Some((x, self.at(x)))
    }
}
fn corners(l: &[Line; 4]) -> Option<Quad> {
    Some([
        l[0].intersect(l[3])?,
        l[0].intersect(l[1])?,
        l[2].intersect(l[1])?,
        l[2].intersect(l[3])?,
    ])
}
fn bound(q: Quad, w: usize, h: usize) -> Quad {
    q.map(|(x, y)| (x.clamp(0., w as f32), y.clamp(0., h as f32)))
}
fn index(side: usize, x: usize, y: usize, w: usize, h: usize) -> usize {
    match side {
        0 => y * w + x,
        1 => x * w + w - 1 - y,
        2 => (h - 1 - y) * w + x,
        _ => x * w + y,
    }
}
fn axes(side: usize, w: usize, h: usize) -> (usize, usize) {
    if side.is_multiple_of(2) {
        (w, h)
    } else {
        (h, w)
    }
}
fn absolute(mut line: Line, side: usize, height: usize) -> Line {
    if side == 1 || side == 2 {
        line.k = -line.k;
        line.b = height as f32 - line.b
    }
    line
}
fn quantile(a: &mut [i32], q: usize) -> i32 {
    let i = (a.len() - 1) * q / 100;
    *a.select_nth_unstable(i).1
}

// Estimate the tint of lit paper in this scene. Close gaps from print and
// remove thin bridges before fitting the four outside boundaries independently.
fn paper_mask(rgb: &[[u8; 3]], w: usize, h: usize, compact: bool) -> Option<Vec<u8>> {
    let n = w * h;
    let (bx, by) = if compact {
        (w * 37 / 100, h * 32 / 100)
    } else {
        (w / 5, h / 5)
    };
    let mut seed = Vec::new();
    for y in by..h - by {
        for x in bx..w - bx {
            let [r, g, b] = rgb[y * w + x];
            let l = (2 * g as i32 + r as i32 + b as i32) / 4;
            if l > 115 && r.max(g).max(b) - r.min(g).min(b) < 53 {
                seed.push(l)
            }
        }
    }
    if seed.len() * 50 < n {
        return None;
    }
    let bright = quantile(&mut seed, if compact { 65 } else { 75 });
    let mut red = Vec::new();
    let mut blue = Vec::new();
    for y in by..h - by {
        for x in bx..w - bx {
            let [r, g, b] = rgb[y * w + x].map(i32::from);
            if (2 * g + r + b) / 4 > bright - 21 && r.max(g).max(b) - r.min(g).min(b) < 53 {
                red.push(r - g);
                blue.push(b - g)
            }
        }
    }
    let (u, v) = (quantile(&mut red, 50), quantile(&mut blue, 50));
    let mut mask: Vec<_> = rgb
        .iter()
        .map(|p| {
            let [r, g, b] = p.map(i32::from);
            let (x, y) = (r - g - u, b - g - v);
            u8::from(
                x.abs().max(y.abs()).max((x - y).abs()) < (if compact { 12 } else { 18 })
                    && (2 * g + r + b) * 10 > if compact { 30 * bright } else { 26 * bright },
            )
        })
        .collect();
    let mut buf = vec![0; n];
    let mut tmp = vec![0; n];
    let radius = (w.min(h) * 18 + 500) / 1000;
    for (r, flip) in [
        (radius, true),
        (radius, false),
        (radius / 2, true),
        (radius / 2, false),
    ] {
        dilate_rect(&mask, w, h, r, r, &mut tmp, &mut buf);
        if flip {
            for a in &mut buf {
                *a ^= 1;
            }
        }
        std::mem::swap(&mut mask, &mut buf);
    }
    let mut parent = Vec::new();
    let mut area = Vec::new();
    label_components(
        &mask,
        w,
        h,
        &mut parent,
        &mut Vec::new(),
        &mut area,
        &mut Vec::new(),
    );
    let mut count = 0;
    for (i, p) in mask.iter_mut().enumerate() {
        if *p != 0
            && area[find(&mut parent, i) as usize] as usize <= if compact { n / 26 } else { n / 10 }
        {
            *p = 0
        }
        count += *p as usize;
    }
    (if compact {
        count * 23 > n && count * 100 < n * 45
    } else {
        count * 5 > n && count * 100 < n * 97
    })
    .then_some(mask)
}
fn fit(pts: &[Pt], tol: f32) -> Option<Line> {
    if pts.len() < 12 {
        return None;
    }
    let sample = |i| pts[i * (pts.len() - 1) / 36];
    let mut best = Line::default();
    for i in 0..30 {
        let (a, b) = sample(i);
        for j in i + 7..=36 {
            let (x, y) = sample(j);
            let k = (y - b) / (x - a);
            if !(-0.88..=0.88).contains(&k) {
                continue;
            }
            let mut l = Line {
                k,
                b: b - k * a,
                support: 0.,
            };
            for t in 0..=36 {
                let (u, v) = sample(t);
                l.support += (1. - ((l.at(u) - v) / tol).powi(2)).max(0.);
            }
            if l.support > best.support {
                best = l
            }
        }
    }
    for _ in 0..3 {
        let (mut n, mut sx, mut sy, mut xx, mut xy) = (0., 0., 0., 0., 0.);
        for &(x, y) in pts {
            if (best.at(x) - y).abs() < tol {
                n += 1.;
                sx += x;
                sy += y;
                xx += x * x;
                xy += x * y
            }
        }
        let d = n * xx - sx * sx;
        if d <= 0. || n < 0.25 * pts.len() as f32 {
            return None;
        }
        best.k = (n * xy - sx * sy) / d;
        best.b = (sy - best.k * sx) / n;
        best.support = n / pts.len() as f32;
    }
    Some(best)
}

// Separate a sliver of an adjacent leaf only when the camera already cut it
// off. Require a broad shadow with two bright flanks AND a step at the
// outer contour. A centre binding or a printed rule alone is not a cut.
fn binding(mask: &[u8], g: &[u8], w: usize, h: usize, s: usize) -> Option<Line> {
    let (rows, depth) = axes(s, w, h);
    let at = |x: usize, y: usize| index(s, x, y, w, h);
    let on: Vec<_> = (0..rows).filter(|&x| mask[at(x, 0)] != 0).collect();
    if on.len() * 2 < rows {
        return None;
    }
    let radius = (depth / 80).max(4);
    let mut votes = vec![0f32; rows * (depth / 4)];
    let points: Vec<_> = on
        .iter()
        .copied()
        .skip(on.len() / 10)
        .take(on.len() * 8 / 10)
        .step_by((rows / 90).max(1))
        .collect();
    for &x in &points {
        let y0 = (depth / 100).max(3);
        for y in y0..depth / 5 {
            let pixel = |d: usize| g[at(x, d)] as f32;
            let l = pixel(y.saturating_sub(2 * radius));
            let r = pixel(y + 2 * radius);
            let c = pixel(y - 1).min(pixel(y + 1));
            let diff = l.min(r) - c;
            let side = l.min(r) - 0.5 * (pixel(y - radius / 2) + pixel(y + radius / 2));
            if c > 60. && l.min(r) > 114. && side > 6. && diff > 7. {
                votes[x * (depth / 4) + y] = ((diff - 5.) / 9.).min(1.)
            }
        }
    }
    let mut best = Line::default();
    for j in -25..=25 {
        let k = j as f32 * 0.008 * depth as f32 / rows as f32;
        for y in 1..depth / 5 {
            let b = y as f32 - k * rows as f32 * 0.5;
            let end = b + k * rows as f32;
            if end.min(b) < 1. || end.max(b) > 0.21 * depth as f32 {
                continue;
            }
            let mut weight = 0.;
            for &x in &points {
                let pos = x * (depth / 4) + (b + k * x as f32).round() as usize;
                weight += votes[pos];
            }
            if weight > best.support {
                best = Line {
                    k,
                    b,
                    support: weight,
                }
            }
        }
    }
    if best.support < 0.73 * points.len() as f32 {
        return None;
    }
    for flip in [false, true] {
        let tip = best.at(if flip { rows as f32 } else { 0. });
        let start = tip as usize + depth / 22;
        let offset = |y| {
            (0..rows / 3)
                .find(|&x| mask[at(if flip { rows - 1 - x } else { x }, y)] != 0)
                .unwrap_or(rows / 3) as i32
        };
        let mut before: Vec<_> = (0..(tip as usize / 2).max(1)).map(offset).collect();
        let mut after: Vec<_> = (start..start + depth / 10).map(offset).collect();
        let a = quantile(&mut after, 50);
        if a < rows as i32 * 3 / 10 && (a - quantile(&mut before, 50)) * 1000 > 23 * rows as i32 {
            best.b -= 1.5;
            return Some(absolute(best, s, depth));
        }
    }
    None
}

fn surface(rgb: &[[u8; 3]], gray: &[u8], w: usize, h: usize, compact: bool) -> Option<Quad> {
    let mut smooth = vec![[0u8; 3]; w * h];
    for c in 0..3 {
        let p: Vec<u8> = rgb.iter().map(|p| p[c]).collect();
        let b = super::box_blur_gray(&p, w, h, 2);
        for (m, v) in smooth.iter_mut().zip(b) {
            m[c] = v
        }
    }
    let rgb = &smooth;
    let mask = paper_mask(rgb, w, h, compact)?;
    let muted = rgb
        .iter()
        .step_by(5)
        .filter(|&&[r, g, b]| r.max(g).max(b) - r.min(g).min(b) > 48)
        .count()
        * 5
        * 20
        < w * h;
    let size = w.min(h) as f32;
    let mut lines = [Line::default(); 4];
    for (s, l) in lines.iter_mut().enumerate() {
        let (a, b) = axes(s, w, h);
        let mut pts = Vec::new();
        for x in 0..a {
            let mut count = 0;
            let mut pos = b;
            for y in 0..b {
                if mask[index(s, x, y, w, h)] != 0 {
                    pos = pos.min(y);
                    count += 1
                }
            }
            if count * (if compact { 9 } else { 5 }) > b {
                pts.push((x as f32 + 0.5, pos as f32));
            }
        }
        if pts.len() * (if compact { 7 } else { 5 }) < a {
            return None;
        }
        *l = absolute(fit(&pts, (0.013 * size).max(2.5))?, s, b);
    }
    let q = bound(corners(&lines)?, w, h);
    let (mut fg, mut inside, mut overlap) = (0, 0, 0);
    for y in 0..h {
        for x in 0..w {
            let paper = mask[y * w + x] != 0;
            let (u, v) = (x as f32 + 0.5, y as f32 + 0.5);
            let ok = v >= lines[0].at(u)
                && u <= lines[1].at(v)
                && v <= lines[2].at(u)
                && u >= lines[3].at(v);
            fg += i32::from(paper);
            inside += i32::from(ok);
            overlap += i32::from(ok && paper);
        }
    }
    let narrow = (lines[0].b.abs() < 1. && (lines[2].b - h as f32).abs() < 1.)
        || (lines[3].b.abs() < 1. && (lines[1].b - w as f32).abs() < 1.);
    if overlap * 100 < fg * 85 || overlap * 100 < inside * (if narrow { 75 } else { 83 }) {
        return None;
    }
    if compact || inside * 4 < (w * h) as i32 {
        if overlap * 100 < inside * 85 || lines.iter().any(|l| l.support < 0.44) {
            return None;
        }
        for (i, p) in q.iter().enumerate() {
            let end = q[(i + 1) % 4];
            let (dx, dy) = (end.0 - p.0, end.1 - p.1);
            let len = dx.hypot(dy);
            if len < 0.12 * size {
                return None;
            }
            let mut evidence = 0;
            for j in 3..38 {
                let mut colors = [[0i32; 3]; 2];
                for (c, offset) in colors.iter_mut().zip([-7., 7.]) {
                    let x = (p.0 + dx * j as f32 / 40. - dy * offset / len).clamp(0., w as f32 - 1.)
                        as usize;
                    let y = (p.1 + dy * j as f32 / 40. + dx * offset / len).clamp(0., h as f32 - 1.)
                        as usize;
                    *c = rgb[y * w + x].map(i32::from);
                }
                let [r, g, b] = std::array::from_fn(|i| colors[1][i] - colors[0][i]);
                if r.max(g).max(b) - r.min(g).min(b) > 10 && colors[1][1] > 100 {
                    evidence += 1
                }
            }
            if evidence < 12 {
                return None;
            }
        }
        let (cx, cy) = q
            .iter()
            .fold((0., 0.), |(x, y), p| (x + p.0 / 4., y + p.1 / 4.));
        let out = bound(
            q.map(|(x, y)| (x + 0.034 * (x - cx), y + 0.034 * (y - cy))),
            w,
            h,
        );
        if super::validate_reason(&out, w as f32, h as f32).is_some_and(|s| s != "area")
            || polygon_area(&out) < (w * h) as f32 * 0.042
        {
            return None;
        }
        return Some(out);
    }
    if super::validate_reason(&q, w as f32, h as f32)
        .is_some_and(|r| r != "aspect" || !narrow || lines.iter().any(|l| l.support < 0.54))
    {
        return None;
    }
    let mut seam = None;
    if overlap * 100 > fg * 91 && overlap * 100 > inside * 93 && inside * 100 < 91 * (w * h) as i32
    {
        let smooth = super::box_blur_gray(gray, w, h, 1);
        let mut possible = (0..4).filter_map(|s| binding(&mask, &smooth, w, h, s).map(|l| (s, l)));
        if let Some((s, l)) = possible.next() {
            if possible.next().is_none() {
                let mut test = lines;
                test[s] = l;
                let alt = bound(corners(&test)?, w, h);
                let rel = polygon_area(&alt) / polygon_area(&q);
                if (0.77..0.995).contains(&rel) && validate(&alt, w as f32, h as f32) {
                    lines = test;
                    seam = Some(s);
                }
            }
        }
    }
    // Bent leaves and fingers can perturb the fit. Preserve sustained dark
    // strokes on paper just outside each fitted line, including near the sensor.
    for (s, l) in lines.iter_mut().enumerate() {
        let (a, b) = axes(s, w, h);
        if seam == Some(s) {
            continue;
        }
        let mut margin = vec![0usize; b / 8 + 1];
        let mut lips = [Vec::new(), Vec::new()];
        let mut outside = Vec::new();
        let mut ends = [Vec::new(), Vec::new()];
        for x in (4..a - 4).step_by(2) {
            let t = if s == 1 || s == 2 {
                b as f32 - l.at(x as f32)
            } else {
                l.at(x as f32)
            };
            // Follow a smoothly lit lip of wrinkled paper until it actually
            // changes to the background. Require several neighbouring scanlines.
            if muted && t > 5. && t + 8. < b as f32 && seam.is_none() {
                let u = t as usize;
                let at = |y| rgb[index(s, x, y, w, h)].map(i32::from);
                let [r, g, bl] = at(u + 6);
                if g > 128 && r.max(g).max(bl) - r.min(g).min(bl) < 26 {
                    let mut reach = 0;
                    for y in (u.saturating_sub((size * 0.095) as usize)..u).rev() {
                        let [r1, g1, b1] = at(y);
                        if g1 < 113
                            || (r1 - g1 - r + g).abs().max((b1 - g1 - bl + g).abs()) > 13
                            || (g1 - g).abs() > 49
                        {
                            break;
                        }
                        reach = u - y;
                    }
                    if reach >= 4 && reach < (size * 0.09) as usize && u > reach + 4 {
                        let [r2, g2, b2] = at(u - reach - 4);
                        if g2 + 50 < g || (r2 - g2 - r + g).abs().max((b2 - g2 - bl + g).abs()) > 26
                        {
                            lips[usize::from(x > a / 2)].push(reach as i32);
                        }
                    }
                }
            }
            for y in (t as usize).saturating_sub(b / 8)..(t as usize).min(b) {
                let at = |i, j| index(s, i, j, w, h);
                let i = at(x, y);
                if mask[i] == 0 || y + 4 >= b || gray[i] > 160 {
                    continue;
                }
                let mut light = 0;
                let mut valid = true;
                for dx in [x - 3, x, x + 3] {
                    for dy in [y.saturating_sub(3), y, y + 3] {
                        let j = at(dx, dy);
                        let [r, g, b] = rgb[j];
                        if mask[j] == 0 || r.max(g).max(b) - r.min(g).min(b) > 18 {
                            valid = false
                        }
                        if gray[j] > gray[i].saturating_add(32) && gray[j] > 125 {
                            light += 1
                        }
                    }
                }
                if valid && light >= 4 {
                    let delta = (t - y as f32) as usize;
                    if delta < margin.len() {
                        margin[delta] += 1;
                    }
                }
            }
            if let Some(y) = (0..b).find(|&y| mask[index(s, x, y, w, h)] != 0) {
                let residual = ((t - y as f32) * 10.) as i32;
                outside.push(residual);
                let u = if s % 2 == 0 { q[s].0 } else { q[s].1 };
                let v = if s % 2 == 0 {
                    q[(s + 1) % 4].0
                } else {
                    q[(s + 1) % 4].1
                };
                let part = (x as f32 - u.min(v)) / (v - u).abs();
                if (0.02..0.98).contains(&part) {
                    ends[usize::from(part > 0.5)].push(residual)
                }
            }
        }
        let mut extra = 0.;
        for i in 3..margin.len() {
            if margin[i - 3..=i].iter().sum::<usize>() >= 5 {
                extra = i as f32
            }
        }
        if seam.is_none() && !outside.is_empty() {
            extra = extra.max((quantile(&mut outside, 90) as f32 / 10.).min(size * 0.012));
        }
        if seam.is_some() {
            extra = extra.min(2.)
        }
        let sign = if s == 1 || s == 2 { 1. } else { -1. };
        let mut spare = [extra; 2];
        for (j, values) in ends.iter_mut().enumerate() {
            if values.len() > 10 && seam.is_none() {
                let extension = quantile(values, 94) as f32 / 10.;
                if extension < 0.082 * size {
                    spare[j] = spare[j].max(extension.min(size * 0.065));
                }
            }
        }
        for (i, band) in lips.iter_mut().enumerate() {
            if band.len() >= a / 50 {
                spare[i] = spare[i].max((quantile(band, 85) as f32 + 2.) * 1.25);
            }
        }
        l.k += sign * (spare[1] - spare[0]) / a as f32;
        l.b += sign * (spare[0] + 0.004 * size);
    }
    // Clamping a line crossing the sensor can rotate it through a
    // handwritten column. Give the other endpoint the missing headroom.
    let raw = corners(&lines)?;
    let mut q = bound(raw, w, h);
    if seam.is_none() {
        for s in 0..4 {
            let j = (s + 1) % 4;
            let (x, y) = q[s];
            let (dx, dy) = (q[j].0 - x, q[j].1 - y);
            let len = dx.hypot(dy);
            let support = (4..37)
                .filter(|&n| {
                    let t = n as f32 / 40.;
                    let u = x + t * dx + dy / len * size * 0.015;
                    let v = y + t * dy - dx / len * size * 0.015;
                    u >= 0.
                        && v >= 0.
                        && u < w as f32
                        && v < h as f32
                        && mask[v as usize * w + u as usize] != 0
                })
                .count();
            if support < 10 {
                continue;
            }
            for (i, k) in [(s, j), (j, s)] {
                if s % 2 == 1 {
                    let d = raw[i].0 - q[i].0;
                    if d.abs() > size * 0.046
                        && d.abs() > len * 0.10
                        && (raw[k].1 - q[k].1).abs() > 1.
                        && ((d < 0.) == (s == 3))
                    {
                        q[k].0 += d.clamp(-size * 0.15, size * 0.15)
                    }
                } else {
                    let d = raw[i].1 - q[i].1;
                    if d.abs() > size * 0.046
                        && d.abs() > len * 0.10
                        && (raw[k].0 - q[k].0).abs() > 1.
                        && ((d < 0.) == (s == 0))
                    {
                        q[k].1 += d.clamp(-size * 0.15, size * 0.15)
                    }
                }
            }
        }
        q = bound(q, w, h);
    }
    (validate(&q, w as f32, h as f32)
        || (super::validate_reason(&q, w as f32, h as f32) == Some("aspect")
            && narrow
            && lines.iter().all(|l| l.support > 0.54)))
    .then(|| {
        if seam.is_none() {
            preserve_clipped_print(q, raw, &mask, gray, w, h)
        } else {
            q
        }
    })
}

// A fitted side may leave the sensor before it reaches the binding. Moving
// just its end onto the sensor rotates the whole line through the margin.
// Retain the measured perspective only when actual strokes would be lost.
// Small fitting/padding errors at the frame still snap to the sensor.
fn preserve_clipped_print(
    q: Quad,
    raw: Quad,
    mask: &[u8],
    gray: &[u8],
    w: usize,
    h: usize,
) -> Quad {
    let (wf, hf) = (w as f32, h as f32);
    let snap = |v: f32, n: f32| {
        let c = v.clamp(0., n);
        if (v - c).abs() < 0.02 * n {
            c
        } else {
            v
        }
    };
    let fit = raw.map(|(x, y)| (snap(x, wf), snap(y, hf)));
    // Only extrapolate the broad end of a trapezoid that actually
    // crosses both opposite borders. One protruding corner can simply
    // belong to a bent page, an adjacent book or a spiral.
    let spans = (0..4).any(|i| {
        let (a, b) = (fit[i], fit[(i + 1) % 4]);
        match i {
            0 => a.0 < 0. && b.0 > wf,
            1 => a.1 < 0. && b.1 > hf,
            2 => a.0 > wf && b.0 < 0.,
            _ => a.1 > hf && b.1 < 0.,
        }
    });
    if !spans
        || fit.iter().any(|&(x, y)| {
            !(-0.1 * wf..=1.1 * wf).contains(&x) || !(-0.1 * hf..=1.1 * hf).contains(&y)
        })
        || !super::clockwise_page(&fit)
        || polygon_area(&fit) > 1.06 * polygon_area(&q)
    {
        return q;
    }
    let mut hits = 0;
    for y in 2..h - 2 {
        for x in 2..w - 2 {
            let p = y * w + x;
            if mask[p] == 0 || gray[p] >= 160 {
                continue;
            }
            let light = gray[p - 2]
                .min(gray[p + 2])
                .max(gray[p - 2 * w].min(gray[p + 2 * w]));
            if light < 130 || light < gray[p] + 24 {
                continue;
            }
            let point = (x as f32 + 0.5, y as f32 + 0.5);
            let inside =
                |v: &Quad| (0..4).all(|i| super::cross_f(v[i], v[(i + 1) % 4], point) >= 0.);
            if !inside(&q) && inside(&fit) {
                hits += 1;
                if hits >= 5 {
                    return fit;
                }
            }
        }
    }
    q
}

// A faint shadow on white, or a distant sheet, may have no isolated mask.
// Vote for long, quiet edges. Rulings and letters have activity on both
// sides. A real page also has visible endpoints and an outside margin.
#[derive(Clone, Copy, Default)]
struct Sample {
    strength: f32,
    ink: f32,
    light: f32,
}
struct Edge {
    line: Line,
    profile: Vec<Sample>,
}
fn boundaries(rgb: &[[u8; 3]], g: &[u8], ink: &[u8], s: usize, w: usize, h: usize) -> Vec<Edge> {
    let (a, b) = axes(s, w, h);
    let mid = a as f32 / 2.;
    let mut votes: Vec<(isize, f32, f32, f32)> = Vec::new();
    let at = |x: usize, y: usize| index(s, x, y, w, h);
    let diff = |i: usize, j: usize| -> f32 {
        let [r, k, b] = std::array::from_fn(|c| rgb[i][c] as f32 - rgb[j][c] as f32);
        let tint = r.max(k).max(b) - r.min(k).min(b);
        (g[i].abs_diff(g[j]) as f32).max(1.3 * tint)
    };
    for x in 2..a - 2 {
        for y in 4..b * 4 / 5 {
            let i = at(x, y + 2);
            let j = at(x, y - 2);
            let amp = g[i].abs_diff(g[j]) as f32;
            if amp < 3.
                || g[i] < 80
                || amp < (g[at(x, y + 1)].abs_diff(g[at(x, y - 3)]) as f32)
                || amp <= (g[at(x, y + 3)].abs_diff(g[at(x, y - 1)]) as f32)
            {
                continue;
            }
            let noise = ink[at(x, (y + 10).min(b - 1))].max(ink[at(x, y.saturating_sub(10))]);
            let gain = (amp / 10.).min(1.).sqrt() * (1. - noise as f32 / 70.).max(0.06);
            if gain < 0.09 {
                continue;
            }
            let dy = g[i] as f32 - g[j] as f32;
            let dx = g[at(x + 2, y)] as f32 - g[at(x - 2, y)] as f32;
            let slope = if dy.abs() > 3. { -dx / dy } else { f32::NAN };
            votes.push((y as isize, x as f32 - mid, slope, gain))
        }
    }
    let count = b / 2;
    let mut acc = vec![0f32; count * 161];
    for (i, row) in acc.chunks_exact_mut(count).enumerate() {
        let k = (i as f32 - 80.) * 0.011;
        for &(y, x, m, v) in &votes {
            if (k - m).abs() > 0.54 {
                continue;
            }
            let j = (y - (k * x).round() as isize) as usize;
            if j < count {
                row[j] += v
            }
        }
    }
    let mut peaks = Vec::new();
    for i in 1..160 {
        for j in 3..count - 1 {
            let z = i * count + j;
            let score = acc[z]
                + 0.62 * (acc[z - 1] + acc[z + 1])
                + 0.35 * (acc[z - count] + acc[z + count]);
            if score > a as f32 * 0.067 {
                peaks.push((score, i, j))
            }
        }
    }
    peaks.sort_unstable_by(|l, r| r.0.total_cmp(&l.0));
    let mut edges: Vec<Edge> = Vec::new();
    for (score, i, j) in peaks {
        let k = (i as f32 - 80.) * 0.011;
        let l = Line {
            k,
            b: j as f32 - k * mid,
            support: score / a as f32,
        };
        let line = absolute(l, s, b);
        if edges.iter().any(|e| {
            (e.line.at(mid) - line.at(mid)).abs() < b as f32 * 0.018
                && (e.line.k - line.k).abs() < 0.084
        }) {
            continue;
        }
        let mut profile = Vec::with_capacity(a);
        for x in 0..a {
            let y = l.at(x as f32).round() as i32;
            if y < 3 || y + 4 >= b as i32 {
                profile.push(Sample::default());
                continue;
            }
            let u = |d: i32| at(x, (y + d).clamp(0, b as i32 - 1) as usize);
            let strength = (-1..=1)
                .map(|d| diff(u(d - 2), u(d + 2)))
                .fold(0., f32::max);
            let noise = ink[u(7)] as f32 + ink[u(-9)] as f32 + ink[u(-18)] as f32;
            profile.push(Sample {
                strength: (strength / 11.).min(1.),
                ink: (noise / 64.).min(1.),
                light: (g[u(5)] as f32 - 105.).clamp(0., 40.) / 40.,
            });
        }
        edges.push(Edge { line, profile });
        if edges.len() == 8 {
            break;
        }
    }
    edges
}
fn line_score(e: &Edge, x: f32, y: f32) -> Option<(f32, f32)> {
    let len = e.profile.len();
    let a = x.min(y).clamp(0., len as f32) as usize;
    let b = x.max(y).clamp(0., len as f32) as usize;
    if b - a < (len / 7).max(7) {
        return None;
    }
    let mut v = 0.;
    let mut signal = 0.;
    for p in &e.profile[a + 3..b - 3] {
        signal += p.strength;
        v += p.strength - 0.90 * p.ink - 0.72 * (1. - p.light);
    }
    let n = (b - a - 6) as f32;
    let tails = e.profile[a.saturating_sub(14)..a.saturating_sub(3)]
        .iter()
        .chain(&e.profile[(b + 3).min(len)..(b + 14).min(len)]);
    let mut cont = 0.;
    for p in tails {
        cont += p.strength;
    }
    Some((
        v / n + 0.46 * e.line.support.min(0.86) - 0.025 * cont,
        signal / n,
    ))
}
// When overlapping sheets have similar outlines, prefer the one that
// leaves fewer strokes just outside it. Only small, fully visible sheets
// have a reliable exterior band. The ranking must not admit weak lines.
fn outside_detail(q: &Quad, gray: &[u8], w: usize, h: usize) -> f32 {
    let mut strokes = 0;
    for i in 0..4 {
        let (x, y) = q[i];
        let (dx, dy) = (q[(i + 1) % 4].0 - x, q[(i + 1) % 4].1 - y);
        let len = dx.hypot(dy);
        for j in 2..30 {
            let t = j as f32 / 32.;
            for r in [4., 7., 10.] {
                let u = (x + dx * t + r * dy / len) as usize;
                let v = (y + dy * t - r * dx / len) as usize;
                if (2..w - 2).contains(&u) && (2..h - 2).contains(&v) {
                    let p = v * w + u;
                    let light = gray[p - 2]
                        .max(gray[p + 2])
                        .max(gray[p - 2 * w])
                        .max(gray[p + 2 * w]);
                    if light > gray[p].saturating_add(8) {
                        strokes += 1;
                    }
                }
            }
        }
    }
    strokes as f32 / 336.
}

fn shadow(rgb: &[[u8; 3]], gray: &[u8], w: usize, h: usize, focal: Option<u32>) -> Option<Quad> {
    let g = super::box_blur_gray(gray, w, h, 1);
    let mut tmp = vec![0; w * h];
    let mut clear = tmp.clone();
    dilate_rect(&g, w, h, 4, 4, &mut tmp, &mut clear);
    for (l, &v) in clear.iter_mut().zip(&g) {
        *l = if *l > v.saturating_add(19) { 255 } else { 0 }
    }
    let ink = super::box_blur_gray(&clear, w, h, 5);
    let edges: [Vec<Edge>; 4] = std::array::from_fn(|i| boundaries(rgb, &g, &ink, i, w, h));
    let (wf, hf) = (w as f32, h as f32);
    let mut choice = None;
    const MIN_SCORE: f32 = 2.16;
    let mut best = MIN_SCORE;
    let mut alternate = None;
    let mut alternate_score = best;
    let focal = focal.filter(|mm| (10..=200).contains(mm));
    for t in &edges[0] {
        for r in &edges[1] {
            for b in &edges[2] {
                for l in &edges[3] {
                    let Some(q) = corners(&[t.line, r.line, b.line, l.line]) else {
                        continue;
                    };
                    if q.iter().any(|&(x, y)| {
                        x < -0.035 * wf || y < -0.035 * hf || x > 1.035 * wf || y > 1.035 * hf
                    }) {
                        continue;
                    }
                    if !super::clockwise_page(&q)
                        || q[1].0 <= q[0].0
                        || q[2].1 <= q[1].1
                        || q[3].0 >= q[2].0
                        || q[0].1 >= q[3].1
                    {
                        continue;
                    }
                    let area = polygon_area(&q) / (wf * hf);
                    if !(0.045..0.94).contains(&area) {
                        continue;
                    }
                    let ratio = (dist(q[0], q[1]) + dist(q[2], q[3]))
                        / (dist(q[0], q[3]) + dist(q[1], q[2]));
                    if !(0.38..2.62).contains(&ratio) {
                        continue;
                    }
                    let mut min = 1f32;
                    let mut score = 0.;
                    for (i, e) in [t, r, b, l].into_iter().enumerate() {
                        let u = q[i];
                        let v = q[(i + 1) % 4];
                        let (x, y) = if i % 2 == 0 { (u.0, v.0) } else { (u.1, v.1) };
                        let Some((s, sig)) = line_score(e, x, y) else {
                            score = -10.;
                            break;
                        };
                        score += s;
                        min = min.min(sig);
                    }
                    if score < best - 1.95 || min < 0.16 || (area < 0.24 && min < 0.47) {
                        continue;
                    }
                    // A nominal wide lens is only a ranking prior for competing edges.
                    // Never use this value to set the aspect of an uncalibrated page.
                    let d = wf.hypot(hf) * focal.unwrap_or(24) as f32 / 43.267;
                    let p = q.map(|(x, y)| ((x - wf * 0.5) / d, (y - hf * 0.5) / d));
                    let (a, bad) = homography(&[(0., 0.), (1., 0.), (1., 1.), (0., 1.)], &p);
                    let den = a[0].hypot(a[3]).hypot(a[6]) * a[1].hypot(a[4]).hypot(a[7]);
                    let xy = a[0] * a[1] + a[3] * a[4];
                    let z = a[6] * a[7];
                    let err = (xy + z).abs() / den;
                    if bad || !err.is_finite() {
                        continue;
                    }
                    // With no EXIF, a second candidate may be rectangular under
                    // a different lens. Solve the orthogonality constraint for
                    // focal length, but never displace a good nominal match.
                    let alternative = err > 0.106;
                    let scale = if alternative {
                        if focal.is_some() || choice.is_some() || a[6].abs().min(a[7].abs()) < 0.035
                        {
                            continue;
                        }
                        let s = (-xy / z).sqrt();
                        if !(10.0..=200.0).contains(&(s * 24.)) {
                            continue;
                        }
                        s
                    } else {
                        1.
                    };
                    let physical =
                        a[0].hypot(a[3]).hypot(a[6] * scale) / a[1].hypot(a[4]).hypot(a[7] * scale);
                    let shape = physical.min(1. / physical);
                    let common = ((-0.5)
                        * (((shape - 0.707).abs().min((shape - 0.773).abs())) / 0.039).powi(2))
                    .exp();
                    let off = q
                        .iter()
                        .map(|&(x, y)| {
                            (-x / wf)
                                .max(-y / hf)
                                .max(x / wf - 1.)
                                .max(y / hf - 1.)
                                .max(0.)
                        })
                        .sum::<f32>();
                    score += 0.26 * area.sqrt() - off * 2. + 0.36 * min - 4.1 * err + 0.93 * common;
                    let (winner, threshold) = if alternative {
                        (&mut alternate, &mut alternate_score)
                    } else {
                        (&mut choice, &mut best)
                    };
                    if score > MIN_SCORE && (winner.is_none() || score > *threshold) {
                        if area < 0.28
                            && q.iter()
                                .all(|&(x, y)| x.min(y).min(wf - x).min(hf - y) >= 12.)
                        {
                            score -= 2. * outside_detail(&q, gray, w, h);
                            if winner.is_some() && score <= *threshold {
                                continue;
                            }
                        }
                        // A line running through a page can masquerade as an edge. Look
                        // for type extending well beyond it on a similarly bright support.
                        let (mut outside, mut total) = (0usize, 0usize);
                        for y in (4..h - 4).step_by(5) {
                            for x in (4..w - 4).step_by(5) {
                                let idx = y * w + x;
                                if ink[idx] < 18 || g[idx] < 125 {
                                    continue;
                                }
                                let (u, v) = (x as f32, y as f32);
                                let out = t.line.at(u) - v > 10.
                                    || u - r.line.at(v) > 10.
                                    || v - b.line.at(u) > 10.
                                    || l.line.at(v) - u > 10.;
                                total += 1;
                                outside += usize::from(out);
                            }
                        }
                        if total > 35 && outside * 100 > total * 30 && area > 0.18 {
                            continue;
                        }
                        *threshold = score;
                        let (x, y) = q
                            .iter()
                            .fold((0., 0.), |(x, y), p| (x + p.0 / 4., y + p.1 / 4.));
                        let pad = 0.008 / area.sqrt();
                        *winner = Some(bound(
                            q.map(|(u, v)| (u + (u - x) * pad, v + (v - y) * pad)),
                            w,
                            h,
                        ));
                    }
                }
            }
        }
    }
    choice.or(alternate)
}
// A printed rule can be a stronger edge than a white-on-white page.
// Widen only the risky end of a boundary close to the sensor.
fn protect_print(q: Quad, gray: &[u8], w: usize, h: usize) -> Quad {
    let mut out = q;
    for s in 0..4 {
        let (a, b) = axes(s, w, h);
        let convert = |(x, y): Pt| match s {
            0 => (x, y),
            1 => (y, w as f32 - x),
            2 => (x, h as f32 - y),
            _ => (y, x),
        };
        let l = convert(q[s]);
        let r = convert(q[(s + 1) % 4]);
        if l.1.min(r.1) > 0.105 * b as f32 || l.1.max(r.1) > 0.175 * b as f32 {
            continue;
        }
        for (i, p) in [(s, l), ((s + 1) % 4, r)] {
            let other = if i == s { r } else { l };
            let mut hits = Vec::new();
            for j in 3..49 {
                let t = j as f32 / 100.;
                let x = (p.0 + t * (other.0 - p.0)) as usize;
                let y = (p.1 + t * (other.1 - p.1)) as usize;
                if x < 4 || x + 4 >= a || y < 4 {
                    continue;
                }
                let v = |xx, yy| gray[index(s, xx, yy, w, h)] as i32;
                for z in (y.saturating_sub(b / 11).max(4)..y + 3).rev() {
                    let c = v(x, z);
                    let contrast = v(x - 4, z)
                        .min(v(x + 4, z))
                        .max(v(x, z - 4).min(v(x, z + 4)));
                    if contrast > 121 && contrast - c > 25 {
                        hits.push(y as i32 - z as i32);
                        break;
                    }
                }
            }
            if hits.len() >= 4 {
                let margin = ((quantile(&mut hits, 85) + 6) as f32 * 1.42)
                    .max((p.1 - other.1).max(0.))
                    .min(0.082 * b as f32);
                match s {
                    0 => out[i].1 -= margin,
                    1 => out[i].0 += margin,
                    2 => out[i].1 += margin,
                    _ => out[i].0 -= margin,
                }
            }
        }
    }
    let c = bound(out, w, h);
    if validate(&c, w as f32, h as f32) {
        c
    } else {
        q
    }
}

// A desk or a second object often wins when the visible outline actually
// terminates at the sensor. Do not straighten a clipped off-centre sliver
// or three sensor edges connected by an implausibly acute diagonal.
pub(super) fn ambiguous(q: &Quad, w: f32, h: f32) -> bool {
    let mut touches = 0;
    let mut miss = false;
    let mut acute = false;
    for i in 0..4 {
        let (x, y) = q[i];
        let (u, v) = q[(i + 1) % 4];
        let (a, b) = q[(i + 3) % 4];
        if x.min(w - x) < 0.004 * w || y.min(h - y) < 0.004 * h {
            touches += 1
        }
        let dx = u - x;
        let dy = v - y;
        miss |= dx * (h * 0.5 - y) - dy * (w * 0.5 - x) < 0.;
        let angle = dx * (a - x) + dy * (b - y);
        acute |= angle > 0.71 * dx.hypot(dy) * (a - x).hypot(b - y);
    }
    touches >= 2 && (miss || (touches >= 3 && acute))
}

// A white subregion can stop at an illustration. In a narrow exterior strip
// we expect a fairly uniform background across at least half the length.
// Require this only for small, separated sheets with all four sides visible.
fn cluttered(rgb: &[[u8; 3]], w: usize, h: usize, q: &Quad) -> bool {
    let scale = w.min(h) as f32 / 288.;
    for s in 0..4 {
        let (x, y) = q[s];
        let end = q[(s + 1) % 4];
        let (dx, dy) = (end.0 - x, end.1 - y);
        let len = dx.hypot(dy);
        if len < 1. {
            return true;
        }
        let mut samples = Vec::with_capacity(176);
        for step in 0..44 {
            let t = 0.07 + step as f32 * 0.02;
            for gap in [3., 7., 11., 15.] {
                let r = gap * scale / len;
                let u = x + t * dx + r * dy;
                let v = y + t * dy - r * dx;
                if u >= 1. && v >= 1. && u + 1. < w as f32 && v + 1. < h as f32 {
                    samples.push(rgb[v as usize * w + u as usize]);
                }
            }
        }
        if samples.len() < 88 {
            continue;
        }
        let bg: [i32; 3] = std::array::from_fn(|c| {
            quantile(
                &mut samples.iter().map(|p| p[c] as i32).collect::<Vec<_>>(),
                50,
            )
        });
        let irregular = samples
            .iter()
            .filter(|p| (0..3).any(|c| (p[c] as i32 - bg[c]).abs() > 24))
            .count();
        if irregular * 100 > samples.len() * 55 {
            return true;
        }
    }
    false
}

// A coloured illustration on a printed page also has four sharp sides.
// Repeated fine strokes on light paper on opposite sides invalidate it.
fn surrounded_by_print(q: &Quad, gray: &[u8], w: usize, h: usize) -> bool {
    let [left, right, above, below] = printed_sides(q, gray, w, h);
    (left && right) || (above && below)
}

fn printed_sides(q: &Quad, gray: &[u8], w: usize, h: usize) -> [bool; 4] {
    let mut ink = [0; 4];
    let mut count = [0; 4];
    let lo = q.iter().fold((w, h), |(x, y), p| {
        (x.min(p.0 as usize), y.min(p.1 as usize))
    });
    let hi = q.iter().fold((0, 0), |(x, y), p| {
        (x.max(p.0 as usize), y.max(p.1 as usize))
    });
    for y in (4..h - 4).step_by(2) {
        for x in (4..w - 4).step_by(2) {
            let side = if x + 6 < lo.0 {
                0
            } else if x > hi.0 + 6 {
                1
            } else if y + 6 < lo.1 {
                2
            } else if y > hi.1 + 6 {
                3
            } else {
                continue;
            };
            count[side] += 1;
            let i = y * w + x;
            let paper = gray[i - 3 * w]
                .min(gray[i + 3 * w])
                .max(gray[i - 3].min(gray[i + 3]));
            if paper > 135 && gray[i] < paper - 42 {
                ink[side] += 1;
            }
        }
    }
    std::array::from_fn(|i| ink[i] > 40 && ink[i] * 35 > count[i])
}

// A small sheet may have the same luminance as the desk. Look for an
// interior peak in chroma, discounted by its frequency near the frame.
#[derive(Clone, Copy, PartialEq)]
enum Tint {
    Normal,
    Narrow,
    Interior,
}

fn tint_mask(rgb: &[[u8; 3]], w: usize, h: usize, mode: Tint) -> Option<Vec<u8>> {
    let edge = if mode == Tint::Interior { 8 } else { 4 };
    let radius = if mode == Tint::Narrow { 6 } else { 13 };
    let n = w * h;
    // Each bin covers an 8-level step in red-green and blue-green.
    // Ignore common colours across the frame and isolated peaks.
    let mut density = [[0_i32; 21]; 21];
    let mut votes = [[0_i32; 21]; 21];
    for y in (0..h).step_by(3) {
        for x in (0..w).step_by(3) {
            let [r, g, b] = rgb[y * w + x].map(i32::from);
            if g < 120 || r.max(g).max(b) - r.min(g).min(b) > 66 {
                continue;
            }
            let a = ((r - g + 84) / 8) as usize;
            let c = ((b - g + 84) / 8) as usize;
            let vote = if x < w / edge || x >= w - w / edge || y < h / edge || y >= h - h / edge {
                -1
            } else {
                1
            };
            for y in a - 1..=a + 1 {
                for x in c - 1..=c + 1 {
                    votes[y][x] += vote;
                    density[y][x] += 1;
                }
            }
        }
    }
    let (i, &peak) = votes
        .iter()
        .flatten()
        .enumerate()
        .filter(|(i, v)| {
            let count = density[i / 21][i % 21];
            // Search off-centre only for a colour almost absent on the rim.
            count * 9 * 4 < n as i32 && (mode != Tint::Interior || **v * 100 >= count * 99)
        })
        .max_by_key(|(_, p)| **p)?;
    if peak * 9 * 50 < n as i32 {
        return None;
    }
    let (u, v) = ((i / 21) as i32 * 8 - 80, (i % 21) as i32 * 8 - 80);
    let mut us = Vec::new();
    let mut vs = Vec::new();
    for p in rgb.iter().step_by(5) {
        let [r, g, b] = p.map(i32::from);
        if g > 120 && (r - g - u).abs().max((b - g - v).abs()) <= 12 {
            us.push(r - g);
            vs.push(b - g);
        }
    }
    // The outermost occupied bin can be 8 + 4 levels away.
    if us.is_empty() {
        return None;
    }
    let (u, v) = (quantile(&mut us, 50), quantile(&mut vs, 50));
    let mask: Vec<_> = rgb
        .iter()
        .map(|p| {
            let [r, g, b] = p.map(i32::from);
            let (x, y) = (r - g - u, b - g - v);
            u8::from(g > 108 && x.abs().max(y.abs()).max((x - y).abs()) <= radius)
        })
        .collect();
    let hits = mask.iter().filter(|&&m| m != 0).count();
    if hits * 40 < n || hits * 3 > n {
        return None;
    }
    Some(mask)
}

// Where tint is inconclusive, a compact, distinctly lighter surface may
// still be visible. Require separation even from the brighter desk pixels.
fn light_mask(gray: &[u8], w: usize, h: usize) -> Option<Vec<u8>> {
    let mut rim = Vec::new();
    let mut middle = Vec::new();
    for y in (0..h).step_by(4) {
        for x in (0..w).step_by(4) {
            let g = i32::from(gray[y * w + x]);
            if x < w / 8 || y < h / 8 || x >= w - w / 8 || y >= h - h / 8 {
                rim.push(g);
            } else {
                middle.push(g);
            }
        }
    }
    let bg = quantile(&mut rim, 94);
    let lit = quantile(&mut middle, 94);
    if lit < 135 || lit - bg < 18 {
        return None;
    }
    let cut = ((lit + bg) / 2) as u8;
    let mask: Vec<_> = gray.iter().map(|&g| u8::from(g > cut)).collect();
    let hits = mask.iter().filter(|&&m| m != 0).count();
    (hits * 40 >= w * h && hits * 3 < w * h).then_some(mask)
}

fn distant(rgb: &[[u8; 3]], gray: &[u8], w: usize, h: usize) -> Option<(Quad, usize)> {
    let n = w * h;
    // A colour illustration may be the only saturated region on a
    // monochrome page. On a largely neutral scene search for the light
    // sheet first, so that a bright margin can enclose the illustration.
    let neutral = rgb
        .iter()
        .step_by(9)
        .filter(|&&[r, g, b]| r.max(g).max(b) - r.min(g).min(b) < 14)
        .count()
        * 9;
    let mask = if neutral * 4 > n * 3 {
        light_mask(gray, w, h).or_else(|| tint_mask(rgb, w, h, Tint::Normal))
    } else {
        tint_mask(rgb, w, h, Tint::Normal).or_else(|| light_mask(gray, w, h))
    }?;
    fit_sheet(rgb, gray, w, h, mask)
}

fn fit_sheet(
    rgb: &[[u8; 3]],
    gray: &[u8],
    w: usize,
    h: usize,
    mut mask: Vec<u8>,
) -> Option<(Quad, usize)> {
    let n = w * h;
    // Close small gaps in the print, then break thin bridges.
    let mut tmp = vec![0; n];
    let mut buf = vec![0; n];
    for (r, flip) in [(3, true), (4, true), (1, false)] {
        dilate_rect(&mask, w, h, r, r, &mut tmp, &mut buf);
        if flip {
            for a in &mut buf {
                *a ^= 1;
            }
        }
        std::mem::swap(&mut mask, &mut buf);
    }
    let mut parent = Vec::new();
    let components = label_components(
        &mask,
        w,
        h,
        &mut parent,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut Vec::new(),
    );
    let &(area, root) = components.first()?;
    if area * 38 < n as u32
        || area * 3 > n as u32
        || components.get(1).is_some_and(|c| c.0 * 2 > area)
    {
        return None;
    }
    for (i, p) in mask.iter_mut().enumerate() {
        if *p != 0 && find(&mut parent, i) != root {
            *p = 0;
        }
    }
    // A solid rectangular object without detail is insufficient evidence.
    // Require local changes within the component, away from its silhouette.
    let mut ink = 0;
    for i in w * 2..n - w * 2 {
        if mask[i] != 0
            && mask[i - 2 * w] != 0
            && mask[i + 2 * w] != 0
            && gray[i].saturating_add(12) < gray[i - 2 * w].max(gray[i + 2 * w])
        {
            ink += 1;
        }
    }
    if ink * 180 < area {
        return None;
    }
    let mut lines = [Line::default(); 4];
    let mut verified = 0;
    for (side, l) in lines.iter_mut().enumerate() {
        let (a, b) = axes(side, w, h);
        let mut pts = Vec::new();
        for x in 0..a {
            let mut first = b;
            let mut count = 0;
            for y in 0..b {
                if mask[index(side, x, y, w, h)] != 0 {
                    first = first.min(y);
                    count += 1;
                }
            }
            if count * 42 > b {
                pts.push((x as f32 + 0.5, first as f32));
            }
        }
        // A photograph or a diagram can interrupt the paper mask. Probe
        // inwards from the desk, keeping the first coherent colour edge.
        let mut steps = Vec::new();
        let reach = (w.min(h) / 10).max(10);
        for &(x, y) in &pts {
            let at = |i: usize| rgb[index(side, x as usize, i, w, h)].map(i32::from);
            for t in (y as usize).saturating_sub(reach).max(3)..(y as usize + 4).min(b - 3) {
                let a = at(t - 2);
                let d = at(t + 2);
                if (0..3).any(|i| (a[i] - d[i]).abs() > 17) {
                    steps.push((x, t as f32 + 1.9));
                    break;
                }
            }
        }
        let mut edge = fit(&pts, 3.)?;
        // Include the outer paper margin when illustration edges dominate the fit.
        let mut delta: Vec<_> = pts
            .iter()
            .map(|&(x, y)| (edge.at(x) - y).round() as i32)
            .collect();
        edge.b -= (quantile(&mut delta, 97) - 2).max(0) as f32;
        if let Some(step) = fit(&steps, 2.5) {
            let mid = pts[pts.len() / 2].0;
            let diff = edge.at(mid) - step.at(mid);
            if step.support * steps.len() as f32 > 0.52 * pts.len() as f32
                && diff > -5.
                && diff < (reach as f32)
            {
                edge = step;
                verified += 1;
            }
        }
        *l = absolute(edge, side, b);
        if l.support < 0.26 {
            return None;
        }
    }
    let q = corners(&lines)?;
    let size = polygon_area(&q);
    if size < 0.04 * n as f32
        || size > 0.28 * n as f32
        || size * 0.39 > area as f32
        || size * 1.25 < (area as f32)
    {
        return None;
    }
    if (0..4).any(|s| {
        super::cross_f(q[s], q[(s + 1) % 4], q[(s + 2) % 4]) < size * 0.35
            || dist(q[s], q[(s + 1) % 4]) < 0.45 * size.sqrt()
    }) {
        return None;
    }
    let (cx, cy) = q
        .iter()
        .fold((0., 0.), |(x, y), p| (x + p.0 / 4., y + p.1 / 4.));
    if q.iter()
        .any(|&(x, y)| x.min(y).min(w as f32 - x).min(h as f32 - y) < 4.)
    {
        return None;
    }
    Some((
        bound(
            q.map(|(x, y)| (x + 0.035 * (x - cx), y + 0.035 * (y - cy))),
            w,
            h,
        ),
        verified,
    ))
}

// An edge can pivot through a heading while each endpoint moves less
// than the displacement tolerance. Compare their signed offsets from
// the original line. Parallel shifts and extensions are not rotations.
fn edge_pivots(first: &Quad, second: &Quad, tolerance: f32) -> bool {
    (0..4).any(|i| {
        let j = (i + 1) % 4;
        let offset = |p| super::cross_f(first[i], first[j], p);
        let (a, b) = (offset(second[i]), offset(second[j]));
        a * b < 0. && (a - b).abs() > tolerance * dist(first[i], first[j])
    })
}

// A close luminance fit can run through a logo. Check the narrow strip
// around each edge for dark strokes flanked by lighter paper along the
// side. Only defer to a separately supported outline with more clearance.
fn tight_print(q: &Quad, outer: &Quad, gray: &[u8], w: usize, h: usize) -> bool {
    (0..4).any(|i| {
        let j = (i + 1) % 4;
        let (x, y) = q[i];
        let (dx, dy) = (q[j].0 - x, q[j].1 - y);
        let length = dx.hypot(dy);
        let step = if dx.abs() > dy.abs() { 2 } else { 2 * w };
        (4..(length as usize).saturating_sub(4)).any(|n| {
            [-1., 0., 1., 2.].into_iter().any(|r| {
                let u = x + (dx * n as f32 - r * dy) / length;
                let v = y + (dy * n as f32 + r * dx) / length;
                if u < 2. || v < 2. || u >= (w - 2) as f32 || v >= (h - 2) as f32 {
                    return false;
                }
                let k = v as usize * w + u as usize;
                let light = gray[k - step].min(gray[k + step]);
                light > 130
                    && gray[k] < 155
                    && light > gray[k].saturating_add(12)
                    && super::cross_f(outer[i], outer[j], (u, v))
                        > (r + 4.) * dist(outer[i], outer[j])
            })
        })
    })
}

fn primary(
    rgb: &[[u8; 3]],
    gray: &[u8],
    w: usize,
    h: usize,
    focal: Option<u32>,
) -> Option<(&'static str, Quad)> {
    if w.min(h) < 100 {
        return None;
    }
    let neutral = rgb
        .iter()
        .step_by(5)
        .filter(|&&[r, g, b]| r.max(g).max(b) - r.min(g).min(b) < 13)
        .count()
        * 5;
    let broad = rgb
        .iter()
        .zip(gray)
        .step_by(5)
        .filter(|&(&[r, g, b], &l)| l > 112 && r.max(g).max(b) - r.min(g).min(b) < 52)
        .count()
        * 5
        * 100
        > w * h * 87;
    let sheet = surface(rgb, gray, w, h, false);
    // A light tabletop can form its own large quadrilateral. When it runs
    // into the frame, also look for an isolated sheet inside it. Keep the
    // ordinary surface if the inner object is surrounded by printed text.
    let clipped = sheet.is_some_and(|q| {
        q.iter()
            .filter(|&&(x, y)| x.min(w as f32 - x).min(y).min(h as f32 - y) < 1.)
            .count()
            >= 2
    });
    let large = sheet.is_none_or(|q| polygon_area(&q) > 0.65 * (w * h) as f32);
    if large || clipped {
        if let Some(q) = surface(rgb, gray, w, h, true) {
            let noisy = cluttered(rgb, w, h, &q);
            if large
                || (!noisy
                    && polygon_area(&q) <= 0.28 * (w * h) as f32
                    && !surrounded_by_print(&q, gray, w, h))
            {
                return Some((if noisy { "hold" } else { "isolated" }, q));
            }
        }
    }
    if sheet.is_none() || neutral * 100 > w * h * 76 {
        if let Some(q) = shadow(rgb, gray, w, h, focal) {
            if broad
                && polygon_area(&q) > (w * h) as f32 * 0.695
                && (0..4).any(|s| {
                    let a = q[s];
                    let b = q[(s + 1) % 4];
                    if s % 2 == 0 {
                        (a.0 - b.0).abs() > 0.993 * w as f32
                    } else {
                        (a.1 - b.1).abs() > 0.993 * h as f32
                    }
                })
            {
                return Some(("hold", q));
            }
            let q = protect_print(q, gray, w, h);
            return Some(("outline", q));
        }
    }
    if broad && sheet.is_none() {
        return Some((
            "hold",
            [
                (0., 0.),
                (w as f32, 0.),
                (w as f32, h as f32),
                (0., h as f32),
            ],
        ));
    }
    sheet.map(|q| ("paper", q))
}

pub(super) fn detect(
    rgb: &[[u8; 3]],
    gray: &[u8],
    w: usize,
    h: usize,
    focal: Option<u32>,
) -> Option<(&'static str, Quad)> {
    let pick = page_candidate(rgb, gray, w, h, focal);
    if w.min(h) < 100 {
        return pick;
    }
    if let Some(("outline" | "distant" | "paper", q)) = pick {
        if enclosed::inner_grid(&q, rgb, gray, w, h) {
            return Some(("hold", q));
        }
    }
    let page = enclosed::recover(rgb, gray, w, h, pick).or(pick);
    support::review(rgb, gray, w, h, page)
}

fn page_candidate(
    rgb: &[[u8; 3]],
    gray: &[u8],
    w: usize,
    h: usize,
    focal: Option<u32>,
) -> Option<(&'static str, Quad)> {
    let pick = primary(rgb, gray, w, h, focal);
    if w.min(h) < 100 {
        return pick;
    }
    // A large surface with two or more interior corners can be a
    // spread or a page cut off by the camera. A highlight on one leaf
    // must not replace it. A desk outline usually tracks the frame.
    if let Some(("paper", page)) = pick {
        let interior = page
            .iter()
            .filter(|&&(x, y)| {
                x.min(w as f32 - x) > 0.01 * w as f32 && y.min(h as f32 - y) > 0.01 * h as f32
            })
            .count();
        if interior >= 2 && polygon_area(&page) >= 0.30 * (w * h) as f32 {
            return pick;
        }
    }
    let retry = |mode| fit_sheet(rgb, gray, w, h, tint_mask(rgb, w, h, mode)?);
    let mut proposal = distant(rgb, gray, w, h);
    // A broad tint can merge the sheet into a similarly lit table. Retry
    // only if the main search found no page or followed the sensor border.
    if proposal.is_none() && matches!(pick, None | Some(("paper", _))) {
        proposal = [Tint::Narrow, Tint::Interior].into_iter().find_map(|mode| {
            retry(mode).filter(|(q, edges)| {
                (*edges == 4 || (mode == Tint::Narrow && matches!(pick, Some(("paper", _)))))
                    && !cluttered(rgb, w, h, q)
            })
        });
    }
    // A union of overlapping sheets can give one long diagonal instead
    // of a page edge. A tighter cluster must agree on centre and scale.
    if let Some((outer, 0..=2)) = proposal {
        let skew = |q: &Quad| {
            (0..4)
                .map(|i| dist(q[i], q[(i + 1) % 4]) / dist(q[(i + 2) % 4], q[(i + 3) % 4]))
                .fold(1f32, f32::max)
        };
        if pick.is_none() {
            if let Some((inner, verified)) = retry(Tint::Narrow) {
                let area = polygon_area(&outer);
                // A loose cluster can also pick up the corner of the sheet
                // underneath. Keep the closer fit only if all corners agree
                // and the reduction does not expose more printed strokes.
                let close = polygon_area(&inner) < 0.97 * area
                    && inner
                        .iter()
                        .zip(outer)
                        .all(|(&a, b)| dist(a, b) < area.sqrt() * 0.075)
                    && outside_detail(&inner, gray, w, h) <= outside_detail(&outer, gray, w, h);
                if close
                    || (skew(&outer) > 1.6
                        && skew(&inner) < 1.45
                        && (0.65..1.3).contains(&(polygon_area(&inner) / area))
                        && inner
                            .iter()
                            .zip(outer)
                            .all(|(&a, b)| dist(a, b) < area.sqrt() * 0.6))
                {
                    proposal = Some((inner, verified));
                }
            }
        }
    }
    let Some((q, edges)) = proposal else {
        return pick;
    };
    if surrounded_by_print(&q, gray, w, h) {
        return match pick {
            Some((_, prev)) if polygon_area(&prev) > 0.30 * (w * h) as f32 => pick,
            _ => Some(("hold", q)),
        };
    }
    if let Some((kind, prev)) = pick {
        let area = polygon_area(&prev);
        if kind == "hold" && edges < 3 && area < 0.28 * (w * h) as f32 {
            // A second sheet can extend the envelope. Do not trim it
            // unless a tighter colour cluster supports the isolated page.
            if (1.2..1.5).contains(&(polygon_area(&q) / area))
                && !surrounded_by_print(&prev, gray, w, h)
            {
                if let Some((tight, _)) = retry(Tint::Narrow) {
                    if tight
                        .iter()
                        .zip(prev)
                        .all(|(&a, b)| dist(a, b) < 0.15 * area.sqrt())
                    {
                        // If both ends of a side move together, keep that
                        // margin rather than risk cutting a column of text.
                        let moved = |i: usize| dist(tight[i], prev[i]) > 0.10 * area.sqrt();
                        if (0..4).any(|i| moved(i) && moved((i + 1) % 4)) {
                            return Some(("distant", tight));
                        }
                        return Some(("isolated", prev));
                    }
                }
            }
        }
        if kind != "hold" && area < 0.30 * (w * h) as f32 {
            // Prefer coherent colour steps to a shadow reaching away
            // from the sheet. Conversely a tight colour mask can miss the
            // white margins, especially where illumination varies.
            let ratio = polygon_area(&q) / area;
            let tolerance = area.sqrt() * 0.075;
            let displaced = q.iter().zip(prev).any(|(&a, b)| dist(a, b) > tolerance);
            if edges >= 3 && kind == "outline" && (ratio < 0.85 || (displaced && ratio < 1.25)) {
                return Some(("distant", q));
            }
            if edges == 4
                && kind == "isolated"
                && (1.0..1.25).contains(&ratio)
                && (displaced
                    || edge_pivots(&prev, &q, tolerance)
                    || tight_print(&prev, &q, gray, w, h))
            {
                // Both fits include a safety margin. Use only the observed
                // edges plus a small allowance for quantisation.
                let cx = q.iter().map(|p| p.0).sum::<f32>() / 4.;
                let cy = q.iter().map(|p| p.1).sum::<f32>() / 4.;
                return Some((
                    "distant",
                    q.map(|(x, y)| (x + 0.025 * (cx - x), y + 0.025 * (cy - y))),
                ));
            }
            // Keep a close fit. Reconsider a small outline only if the
            // surrounding paper extends materially past the selected sides.
            // With a broken edge (stacked pages, cables) the larger envelope
            // may belong to a second page. Protect the current crop unless
            // at least a third of that envelope was left outside.
            let expansion = if edges == 4 { 1.08 } else { 1.50 };
            if polygon_area(&q) < area * expansion
                || !q.iter().any(|&(x, y)| {
                    (0..4).any(|i| {
                        let a = prev[i];
                        let b = prev[(i + 1) % 4];
                        super::cross_f(a, b, (x, y)) < -0.09 * area.sqrt() * dist(a, b)
                    })
                })
            {
                return pick;
            }
        }
    }
    Some(("distant", q))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_profiles_and_extreme_tints_have_defined_results() {
        let edge = Edge {
            line: Line {
                k: 0.,
                b: 0.,
                support: 0.75,
            },
            profile: vec![Sample::default(); 18],
        };
        for n in 0..=6 {
            assert!(line_score(&edge, n as f32, 0.).is_none());
        }
        assert!(line_score(&edge, 0., 7.).unwrap().0.is_finite());
        for color in [[54, 120, 120], [255, 189, 255], [0, 255, 0]] {
            let _ = tint_mask(&[color; 256], 16, 16, Tint::Normal);
        }
    }
    fn desk(tint: [u8; 3], print: bool, split: bool) -> (Vec<[u8; 3]>, Vec<u8>) {
        let mut pixels = vec![[168, 154, 131]; 512 * 288];
        for y in 67..221 {
            for x in 195..317 {
                if split && (247..265).contains(&x) {
                    continue;
                }
                let ink = print && (77..211).contains(&y) && (205..307).contains(&x) && y % 9 < 2;
                pixels[y * 512 + x] = if ink { [70; 3] } else { tint };
            }
        }
        let g = pixels.iter().map(|p| p[1]).collect();
        (pixels, g)
    }

    #[test]
    fn small_sheet_can_match_the_desk_luminance() {
        for tint in [[148, 154, 186], [110, 154, 143]] {
            let (rgb, g) = desk(tint, true, false);
            let (q, _) = distant(&rgb, &g, 512, 288).unwrap_or_else(|| panic!("{tint:?}"));
            for (p, want) in
                q.into_iter()
                    .zip([(195., 67.), (317., 67.), (317., 221.), (195., 221.)])
            {
                assert!(dist(p, want) < 7., "{p:?}");
            }
        }
    }

    #[test]
    fn border_contact_alone_does_not_reject_a_centered_spread() {
        let spread = [(0., 5.), (100., 5.), (100., 95.), (0., 95.)];
        let clipped = [(0., 5.), (32., 5.), (32., 95.), (0., 95.)];
        assert!(!ambiguous(&spread, 100., 100.));
        assert!(ambiguous(&clipped, 100., 100.));
        for pt in [(50., 50.), (25., 35.)] {
            assert!(super::super::quad_contains(&spread, 1., pt.0, pt.1));
        }
    }

    #[test]
    fn ambiguous_pair_and_solid_object_cannot_override_the_main_crop() {
        for (print, split) in [(true, true), (false, false)] {
            let (rgb, g) = desk([175, 181, 202], print, split);
            assert!(distant(&rgb, &g, 512, 288).is_none());
        }
    }

    #[test]
    fn illustration_does_not_replace_the_top_of_the_sheet() {
        let (mut rgb, mut g) = desk([192, 201, 232], true, false);
        for y in 72..119 {
            for x in 202..310 {
                rgb[y * 512 + x] = [41, 102, 70];
                g[y * 512 + x] = 102;
            }
        }
        let (q, _) = distant(&rgb, &g, 512, 288).unwrap();
        assert!(q[0].1 < 71. && q[1].1 < 71. && q[2].1 >= 220. && q[3].1 >= 220.);
    }
    #[test]
    fn illustration_on_grey_must_leave_the_lower_half() {
        let (rgb, g) = desk([218; 3], true, false);
        let mut p: Vec<_> = rgb
            .iter()
            .zip(g)
            .map(|(pixel, v)| if pixel[0] == 168 { [111; 3] } else { [v; 3] })
            .collect();
        for y in 72..123 {
            for x in 201..311 {
                p[y * 512 + x] = if y % 6 == 0 {
                    [144, 196, 211]
                } else {
                    [75, 123, 99]
                };
            }
        }
        let gray: Vec<_> = p.iter().map(|pixel| pixel[1]).collect();
        let (q, _) = distant(&p, &gray, 512, 288).unwrap();
        assert!(q[0].1 < 71. && q[1].1 < 71. && q[2].1 >= 219. && q[3].1 >= 219.);
    }
    #[test]
    fn keep_both_pages_when_only_one_is_bright() {
        let (w, h) = (512, 384);
        let mut pixels = vec![[53, 80, 54]; w * h];
        for y in 55..329 {
            for x in 72_usize..440 {
                let v = if x < 240 { 220 } else { 167 };
                let print =
                    y % 13 < 2 && y > 77 && y < 307 && x > 90 && x < 420 && x.abs_diff(240) > 12;
                pixels[y * w + x] = [if print { 62 } else { v }; 3];
            }
        }
        let gray: Vec<_> = pixels.iter().map(|p| p[1]).collect();
        let (kind, q) = detect(&pixels, &gray, w, h, None).unwrap();
        assert!(kind == "hold" || (q[0].0 < 90. && q[1].0 > 420. && q[2].0 > 420. && q[3].0 < 90.));
    }
    #[test]
    fn printed_rule_next_to_frame_is_not_a_page_edge() {
        let (w, h) = (512, 384);
        let mut pixels = vec![[53, 80, 54]; w * h];
        for y in 55..329 {
            for x in 0_usize..440 {
                let v = if x > 300 { 220 } else { 167 };
                let print =
                    y % 13 < 2 && y > 77 && y < 307 && x > 22 && x < 420 && x.abs_diff(300) > 12;
                pixels[y * w + x] = [if print { 62 } else { v }; 3];
            }
        }
        let gray: Vec<_> = pixels.iter().map(|p| p[1]).collect();
        let (kind, q) = detect(&pixels, &gray, w, h, None).unwrap();
        assert!(kind == "hold" || (q[0].0 < 20. && q[1].0 > 420. && q[2].0 > 420. && q[3].0 < 20.));
    }
    #[test]
    fn monochrome_page_still_has_four_edges() {
        let (_, g) = desk([218; 3], true, false);
        let mono: Vec<_> = g.iter().map(|&v| [v; 3]).collect();
        let (q, _) = distant(&mono, &g, 512, 288).unwrap();
        assert!(q[0].0 < 200. && q[0].1 < 70. && q[2].0 > 313. && q[2].1 > 218.);
        assert!(polygon_area(&q) < 22000.);
    }
    #[test]
    fn similar_tint_must_not_cut_the_print() {
        let (rgb, g) = desk([204, 181, 164], true, false);
        let pick = detect(&rgb, &g, 512, 288, None);
        if let Some((kind, q)) = pick {
            assert!(
                kind == "hold" || (q[0].0 < 204. && q[0].1 < 76. && q[2].0 > 308. && q[2].1 > 212.)
            );
        }
    }
    #[test]
    fn coloured_inset_cannot_hide_text_on_both_sides() {
        let (mut rgb, mut g) = desk([155, 180, 210], true, false);
        for y in 20..265 {
            for x in 30..460 {
                if !(195..317).contains(&x) {
                    let v = if y % 8 < 2 { 60 } else { 225 };
                    rgb[y * 512 + x] = [v; 3];
                    g[y * 512 + x] = v;
                }
            }
        }
        let pick = detect(&rgb, &g, 512, 288, None);
        assert!(matches!(pick, None | Some(("hold", _))));
    }

    #[test]
    fn unknown_focal_and_parallel_edges_keep_the_visible_ratio() {
        let q = [(22., 20.), (222., 20.), (222., 120.), (22., 120.)];
        for f in [None, Some(0), Some(65535)] {
            assert_eq!(ratio(&q, 300., 200., f, 2.), None)
        }
        assert_eq!(ratio(&[(1., 2.); 4], 300., 200., Some(24), 1.), None);
    }
    #[test]
    fn recover_tilted_rectangle_without_exif() {
        // Orthogonal 3D axes (4,0,3) and (-1.8,4,2.4); second side doubled.
        let p = |(x, y, z): (f32, f32, f32)| (500. + 700. * x / z, 400. + 700. * y / z);
        let q = [
            p((-0.2, -4., 11.)),
            p((3.8, -4., 14.)),
            p((0.2, 4., 18.8)),
            p((-3.8, 4., 15.8)),
        ];
        for f in [None, Some(24)] {
            assert!((ratio(&q, 1000., 800., f, 0.64).unwrap() - 0.5).abs() < 0.01);
        }
    }
    #[test]
    fn uniform_pixels_cannot_define_a_document() {
        assert!(matches!(
            detect(&vec![[220; 3]; 24000], &vec![220; 24000], 150, 160, None),
            None | Some(("hold", _))
        ));
    }
    #[test]
    fn border_control_does_not_exclude_a_complete_off_centre_page() {
        assert!(!ambiguous(
            &[(10., 10.), (120., 10.), (120., 200.), (10., 200.)],
            500.,
            300.
        ));
        assert!(ambiguous(
            &[(0., 10.), (120., 10.), (120., 200.), (0., 200.)],
            500.,
            300.
        ));
        assert!(!ambiguous(
            &[(0., 0.), (500., 0.), (500., 295.), (0., 299.)],
            500.,
            300.
        ));
    }
    #[test]
    fn small_page_needs_quiet_margins() {
        let q = [(90., 65.), (225., 65.), (225., 225.), (90., 225.)];
        let mut rgb = vec![[90; 3]; 320 * 288];
        assert!(!cluttered(&rgb, 320, 288, &q));
        for y in 40..65 {
            for x in 90..225 {
                rgb[y * 320 + x] = [if x % 13 < 4 {
                    20
                } else if x % 13 < 9 {
                    100
                } else {
                    180
                }; 3];
            }
        }
        assert!(cluttered(&rgb, 320, 288, &q));
    }
    #[test]
    fn nearly_filled_page_does_not_fall_back_to_an_inner_fragment() {
        let (w, h) = (256, 320);
        let mut p = vec![[202, 182, 193]; w * h];
        for y in 30..200 {
            for x in 41..218 {
                if x % 33 < 2 || y % 24 < 2 {
                    p[y * w + x] = [71; 3]
                }
            }
        }
        let g: Vec<_> = p.iter().map(|c| c[1]).collect();
        if let Some((kind, q)) = detect(&p, &g, w, h, None) {
            assert!(kind == "hold" || polygon_area(&q) > (w * h) as f32 * 0.9)
        } else {
            panic!("unreliable inner outline left to the old picker")
        }
    }
    #[test]
    fn preserve_both_leaves_and_skip_an_inner_table() {
        let (w, h) = (320, 240);
        let mut scene = vec![[25, 65, 41]; w * h];
        for y in 24..218 {
            for x in 30..290 {
                let ink = (157..=163).contains(&x)
                    || ((50..130).contains(&x)
                        && (60..190).contains(&y)
                        && (x % 19 == 0 || y % 16 == 0));
                scene[y * w + x] = [if ink { 75 } else { 216 }; 3];
            }
        }
        let gray: Vec<_> = scene.iter().map(|p| p[1]).collect();
        let (_, q) = detect(&scene, &gray, w, h, None).unwrap();
        assert!(q[0].0 < 38. && q[1].0 > 282. && q[1].1 < 32. && q[3].1 > 210.);
    }
}

#[cfg(test)]
mod crop_quality {
    use super::*;

    #[test]
    fn opposite_edge_offsets_can_clip_a_heading() {
        let page = [(10., 10.), (110., 10.), (110., 90.), (10., 90.)];
        let mut tilted = page;
        tilted[0].1 += 5.;
        tilted[1].1 -= 5.;
        assert!(edge_pivots(&tilted, &page, 8.));
        assert!(!edge_pivots(&tilted, &page, 11.));
        assert!(!edge_pivots(&page, &page.map(|(x, y)| (x, y + 9.)), 8.));
        assert!(!edge_pivots(&page, &page.map(|(x, y)| (x * 1.2, y)), 8.));
    }

    #[test]
    fn clipping_only_yields_to_ink_on_visible_paper() {
        let (w, h) = (200, 160);
        let raw = [(42., 15.), (158., 15.), (215., 145.), (-15., 145.)];
        let clipped = [(25., 15.), (175., 15.), (200., 145.), (0., 145.)];
        let mask = vec![1; w * h];
        let mut gray = vec![200; w * h];
        let correct = |g: &[u8], m: &[u8]| preserve_clipped_print(clipped, raw, m, g, w, h);
        assert_eq!(correct(&gray, &mask), clipped);
        for y in 115..121 {
            gray[y * w + 3] = 44;
        }
        assert_eq!(correct(&gray, &vec![0; w * h]), clipped);
        assert_eq!(correct(&gray, &mask), raw);
        let mut far = raw;
        far[2].0 = 242.;
        assert_eq!(
            preserve_clipped_print(clipped, far, &mask, &gray, w, h),
            clipped
        );
    }

    #[test]
    fn missing_corner_never_replicates_print() {
        let matrix = [1., 0., -2., 0., 1., 0., 0., 0., 1.];
        let row = super::super::sample_warp::<3>(&[60; 48], (4, 4), 5, 1, &matrix);
        assert_eq!(&row[..6], &[255; 6]);
        assert_eq!(&row[6..], &[60; 9]);
    }

    #[test]
    fn overlapping_outline_should_not_run_through_strokes() {
        let mut gray = vec![204; 160 * 160];
        for y in 45..110 {
            gray[y * 160 + 84] = 60;
        }
        let short = [(30., 30.), (80., 30.), (80., 130.), (30., 130.)];
        let full = [(30., 30.), (100., 30.), (100., 130.), (30., 130.)];
        assert!(outside_detail(&short, &gray, 160, 160) > outside_detail(&full, &gray, 160, 160));
    }

    #[test]
    fn touching_print_needs_a_second_edge_with_more_room() {
        let first = [(20., 20.), (110., 20.), (110., 110.), (20., 110.)];
        let second = [(20., 13.), (110., 13.), (110., 110.), (20., 110.)];
        let mut gray = vec![215; 128 * 128];
        assert!(!tight_print(&first, &second, &gray, 128, 128));
        for y in 19..=25 {
            gray[y * 128 + 60] = 82;
        }
        assert!(tight_print(&first, &second, &gray, 128, 128));
        assert!(!tight_print(&first, &first, &gray, 128, 128));
        assert!(!tight_print(&second, &first, &gray, 128, 128));
    }

    #[test]
    fn interior_colour_requires_a_printed_page() {
        let (w, h) = (400, 300);
        for printed in [false, true] {
            let mut pixels = vec![[173, 144, 130]; w * h];
            for y in 75..221 {
                for x in 248..340 {
                    let line = printed && y % 12 == 5 && (260..330).contains(&x);
                    pixels[y * w + x] = if line { [40; 3] } else { [180, 180, 212] };
                }
            }
            let gray: Vec<_> = pixels.iter().map(|p| p[1]).collect();
            let mask = tint_mask(&pixels, w, h, Tint::Interior).unwrap();
            let sheet = fit_sheet(&pixels, &gray, w, h, mask);
            assert_eq!(sheet.is_some(), printed);
            if let Some((q, _)) = sheet {
                assert!(dist(q[0], (248., 75.)) < 7. && dist(q[2], (340., 221.)) < 7.);
            }
        }
    }
}

#[cfg(test)]
mod crop_closed {
    use super::*;

    // The upper part of the receipt and the desk share a dim pool of light.
    // The paper is bluer, but the contrast reverses along the page.
    fn receipt(print: bool) -> (Vec<[u8; 3]>, Vec<u8>) {
        let mut pixels = Vec::new();
        let mut luma = Vec::new();
        for y in 0..400 {
            for x in 0..300 {
                let light = 40 + (80 * y / 400) as u8;
                let mut rgb = [light + 14, light + 3, light];
                if (82..218).contains(&x) && (68..332).contains(&y) {
                    let ink =
                        print && (95..206).contains(&x) && (82..320).contains(&y) && y % 14 < 2;
                    let v = if ink { light - 30 } else { light };
                    rgb = [v, v + 1, v + 17];
                }
                pixels.push(rgb);
                luma.push(rgb[1]);
            }
        }
        (pixels, luma)
    }

    #[test]
    fn finds_dark_receipt_across_a_gradient() {
        let (rgb, gray) = receipt(true);
        let (kind, q) = detect(&rgb, &gray, 300, 400, None).expect("missing receipt");
        assert_ne!(kind, "hold");
        for (a, b) in q
            .into_iter()
            .zip([(82., 68.), (218., 68.), (218., 332.), (82., 332.)])
        {
            assert!(dist(a, b) < 6., "{kind} {q:?}");
        }
    }

    #[test]
    fn blank_panel_is_not_print() {
        let (rgb, gray) = receipt(false);
        assert!(enclosed::recover(&rgb, &gray, 300, 400, None).is_none());
    }

    #[test]
    fn leave_two_complete_pages_alone() {
        let (w, h) = (400, 320);
        let mut rgb = vec![[106; 3]; w * h];
        for y in 50..270 {
            for x in (40..180).chain(220..360) {
                let ink = y % 13 < 2 && (54..165).contains(&(x % 180));
                rgb[y * w + x] = [if ink { 40 } else { 230 }; 3];
            }
        }
        let gray: Vec<_> = rgb.iter().map(|p| p[1]).collect();
        assert!(enclosed::recover(&rgb, &gray, w, h, None).is_none());
    }

    #[test]
    fn picks_complete_sheet_beside_partial_neighbours() {
        let (w, h) = (400, 320);
        let mut rgb = vec![[115, 72, 46]; w * h];
        for y in 0..h {
            for x in 0..w {
                if (y < 87 && (x < 173 || x > 272))
                    || ((145..265).contains(&x) && (124..290).contains(&y))
                {
                    rgb[y * w + x] =
                        if y % 12 < 2 && (158..252).contains(&x) && (139..279).contains(&y) {
                            [70; 3]
                        } else {
                            [237; 3]
                        };
                }
            }
        }
        let gray: Vec<_> = rgb.iter().map(|p| p[1]).collect();
        let (_, q) = detect(&rgb, &gray, w, h, None).expect("no separate page");
        for (a, b) in q
            .into_iter()
            .zip([(145., 124.), (265., 124.), (265., 290.), (145., 290.)])
        {
            assert!(dist(a, b) < 7., "{q:?}");
        }
    }

    #[test]
    fn keep_print_above_a_grid_only_when_there_is_no_desk_edge() {
        let (w, h) = (300, 400);
        let q = [(40., 70.), (260., 70.), (260., 340.), (40., 340.)];
        let mut rgb = vec![[220; 3]; w * h];
        let check = |rgb: &[[u8; 3]]| {
            let g: Vec<_> = rgb.iter().map(|p| p[1]).collect();
            enclosed::inner_grid(&q, rgb, &g, w, h)
        };
        for y in 70..341 {
            for x in 40..261 {
                if x == 40 || x == 260 || y == 70 || y == 340 || x == 180 {
                    rgb[y * w + x] = [50; 3];
                }
            }
        }
        assert!(!check(&rgb));
        for x in 55..245 {
            rgb[30 * w + x] = [60; 3];
        }
        assert!(check(&rgb));
        for y in 0..h {
            for x in 0..40 {
                rgb[y * w + x] = [45; 3];
            }
        }
        assert!(!check(&rgb));
    }
}
