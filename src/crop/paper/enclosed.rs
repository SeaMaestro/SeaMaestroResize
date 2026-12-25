//! Recover a whole sheet when a shadow split it or the previous outline
//! followed texture on the desk. All coordinates refer to the detector proxy.
use super::super::{
    clockwise_page, convex_hull, cross_f, line_cross, order_corners, quad_center, quad_contains,
    simplify_to_4,
};
use super::{bound, dilate_rect, dist, fit, polygon_area, quantile, surrounded_by_print, Quad};

pub(super) fn recover(
    rgb: &[[u8; 3]],
    gray: &[u8],
    w: usize,
    h: usize,
    pick: Option<(&str, Quad)>,
) -> Option<(&'static str, Quad)> {
    let prev = pick
        .map(|(_, q)| separation(&q, rgb, w, h))
        .unwrap_or([0; 4]);
    // Try the complete outline first. A failed recovery is not a reason
    // to replace a well-supported page, or a deliberate full-frame hold.
    if let Some(found) = outline(rgb, gray, w, h, pick, prev) {
        return Some(found);
    }
    let Some((kind, q)) = pick else {
        if let Some(r) = fragmented(rgb, gray, w, h) {
            return Some(("enclosed", r));
        }
        // One real edge with paper running out on three sides gives no
        // direction for cutting through the printed part of the frame.
        // A fully uniform background offers no such edge evidence.
        let q = envelope(rgb, gray, w, h, 64, 110)?;
        let (inside, outside) = strokes(&q, gray, w, h);
        return (frame_sides(&q, w, h) >= 3
            && inside > 200
            && outside * 10 < inside
            && separation(&q, rgb, w, h)[3] >= 48)
            .then_some(("hold", q));
    };
    if kind == "paper" {
        // A fold can form the only weak side and leave several columns
        // of ink on the desk side. Require a complete, stronger outline
        // around the original centre, recovering most of those strokes.
        if prev[0] < 20 && prev[1] > 48 {
            let (inside, outside) = strokes(&q, gray, w, h);
            if outside > 200 && outside * 3 > inside {
                let mask = light_mask(rgb, 64, 110);
                if let Some((actual, _)) = surface(mask, gray, w, h, Edge::Opened) {
                    let (x, y) = quad_center(&q);
                    if quad_contains(&actual, 1., x, y)
                        && polygon_area(&actual) > polygon_area(&q) * 1.25
                        && strokes(&actual, gray, w, h).1 * 10 < outside
                        && separation(&actual, rgb, w, h)[0] > 32
                    {
                        return Some(("enclosed", actual));
                    }
                }
            }
        }
        if let Some(r) = outer_margin(q, rgb, w, h) {
            return Some(("paper", r));
        }
    }
    if !matches!(kind, "paper" | "distant") || prev[1] >= 12 {
        return None;
    }
    let large = polygon_area(&q) > 0.45 * (w * h) as f32;
    if kind == "distant" && prev[2] < 16 {
        if let Some(r) = fragmented(rgb, gray, w, h) {
            return Some(("enclosed", r));
        }
    }
    // A portrait inside a close-up can look like the end of a card.
    // Require two actual desk edges and a larger surface covering the old
    // centre. Do not extend an intact sheet towards a similar-coloured desk.
    if kind == "paper"
        && large
        && q.iter()
            .any(|&(x, y)| x.min(y).min(w as f32 - x).min(h as f32 - y) < 3.)
    {
        if let Some(r) = envelope(rgb, gray, w, h, 32, 110) {
            let (x, y) = quad_center(&q);
            if polygon_area(&r) > polygon_area(&q) * 1.15
                && quad_contains(&r, 1., x, y)
                && separation(&r, rgb, w, h)[2] > 48
                && strokes(&r, gray, w, h).1 < strokes(&q, gray, w, h).1
            {
                return Some(("enclosed", r));
            }
        }
    }
    // A glint can have a stronger boundary than the actual page. When
    // it excludes most strokes, prefer the source. The same applies to
    // a border-to-border crop that cuts through a substantial text block.
    let (inside, outside) = strokes(&q, gray, w, h);
    let glint = prev[3] < 20 && outside > inside * 3 && outside > 120;
    let cut =
        large && frame_sides(&q, w, h) > 0 && prev[2] < 20 && outside > 100 && outside * 8 > inside;
    (glint || cut).then_some(("hold", q))
}

fn outline(
    rgb: &[[u8; 3]],
    gray: &[u8],
    w: usize,
    h: usize,
    pick: Option<(&str, Quad)>,
    prev: [i32; 4],
) -> Option<(&'static str, Quad)> {
    // A moderate step on all sides can also be an inset panel. Extend
    // a small card only with stronger edges and corroborating geometry.
    if let Some(("distant" | "isolated", old)) = pick.filter(|_| prev[0] >= 20 && prev[3] < 64) {
        let q = enclosed(rgb, gray, w, h)?;
        let area = polygon_area(&old);
        let matches = (0..4)
            .filter(|&s| dist(q[s], old[s]) < 0.08 * area.sqrt())
            .count();
        let now = separation(&q, rgb, w, h);
        // If only one corner is shared, require the central part of
        // the old detection inside a stronger, high-contrast outline.
        let (cx, cy) = quad_center(&old);
        let overlaps = old
            .iter()
            .all(|&(x, y)| quad_contains(&q, 1., 0.88 * x + 0.12 * cx, 0.88 * y + 0.12 * cy));
        let stronger = now[0] >= prev[0] + 8;
        let contains = overlaps && matches >= 1 && now[0] > prev[0] && now[0] >= 32;
        return ((matches >= 2 && stronger || contains) && polygon_area(&q) > area * 1.15)
            .then_some(("enclosed", q));
    }

    // Keep supported outlines and deliberate holds on a particular sheet.
    // A hold on the entire sensor can still conceal a low-contrast receipt.
    if prev[0] >= 20
        || pick.is_some_and(|(kind, q)| {
            kind == "hold" && (prev[1] >= 10 || polygon_area(&q) < (w * h) as f32)
        })
    {
        return None;
    }
    if let Some(("paper", old)) = pick {
        if prev[0] < 4 && frame_sides(&old, w, h) > 0 {
            if let Some(q) = clipped(rgb, gray, w, h, Some(old)) {
                return Some(("enclosed", q));
            }
        }
    }
    let Some(q) = enclosed(rgb, gray, w, h) else {
        return if pick.is_none() {
            clipped(rgb, gray, w, h, None).map(|p| ("enclosed", p))
        } else {
            None
        };
    };
    let steps = colour_steps(&q, rgb, w, h, [4., 7., 10.]);
    // A dark panel printed on a lighter page often has stronger edges
    // than the page itself. Preserve the larger proposal (or the frame)
    // if print continues past the panel. A dark card alone is valid.
    if steps.iter().all(|s| s.iter().all(|&v| v <= -20))
        && super::printed_sides(&q, gray, w, h).contains(&true)
    {
        return pick.is_none().then_some(("hold", q));
    }
    let now = strengths(steps);
    // A table rule has paper on both sides. Demand a sustained step on
    // every side, allowing one weak edge where illumination changes.
    if now[0] < 4 || now[1] < 10 {
        return None;
    }
    if let Some((kind, old)) = pick.filter(|(kind, _)| *kind != "hold") {
        let ratio = polygon_area(&q) / polygon_area(&old);
        // Ignore small movements. For a single bad edge require an actual
        // contrast gain there. Do not shrink a spread to whichever leaf
        // happens to have a more distinct boundary.
        if (0.80..=1.12).contains(&ratio)
            || (prev[1] >= 10 && now[0] < prev[0] + 8)
            || (ratio < 1. && (prev[1] > 24 || (prev[2] > 24 && kind == "paper")))
        {
            return None;
        }
        let (x, y) = quad_center(&q);
        if !quad_contains(&old, 1., x, y) {
            return None;
        }
    }
    Some(("enclosed", q))
}

// Signed median colour change. Alternating light and dark threads on
// fabric have a large absolute gradient but little consistent direction.
fn separation(q: &Quad, rgb: &[[u8; 3]], w: usize, h: usize) -> [i32; 4] {
    separation_at(q, rgb, w, h, [4., 7., 10.])
}
fn separation_at(q: &Quad, rgb: &[[u8; 3]], w: usize, h: usize, offsets: [f32; 3]) -> [i32; 4] {
    strengths(colour_steps(q, rgb, w, h, offsets))
}

fn strengths(steps: [[i32; 3]; 4]) -> [i32; 4] {
    let mut scores = steps.map(|s| s[0].abs().max(s[1].abs()).max(s[2].abs()));
    scores.sort_unstable();
    scores
}

fn colour_steps(q: &Quad, rgb: &[[u8; 3]], w: usize, h: usize, offsets: [f32; 3]) -> [[i32; 3]; 4] {
    std::array::from_fn(|s| {
        let (x, y) = q[s];
        let end = q[(s + 1) % 4];
        let (dx, dy) = (end.0 - x, end.1 - y);
        let len = dx.hypot(dy).max(1.);
        let mut changes = [[0; 32]; 3];
        for j in 0..32 {
            let t = (j + 4) as f32 / 40.;
            let at = |r: f32| {
                let u = x + dx * t - r * dy / len;
                let v = y + dy * t + r * dx / len;
                ((0.0..w as f32).contains(&u) && (0.0..h as f32).contains(&v))
                    .then(|| rgb[v as usize * w + u as usize])
            };
            for r in offsets {
                // A missing half of a pair contributes no evidence.
                let (Some(a), Some(b)) = (at(r), at(-r)) else {
                    continue;
                };
                for c in 0..3 {
                    changes[c][j] += a[c] as i32 - b[c] as i32;
                }
            }
        }
        changes.map(|mut v| quantile(&mut v, 50) / 3)
    })
}

// Start at the perimeter and stop at a colour step. Ink and folds inside
// an unbroken outline stay inside even when they divide the page in two.
fn exterior(gradient: &[u8], w: usize, limit: u8, mask: &mut [u8], stack: &mut Vec<usize>) {
    let n = mask.len();
    mask.fill(0);
    stack.clear();
    for y in (0..n).step_by(w) {
        mask[y] = 1;
        mask[y + w - 1] = 1;
        stack.extend([y, y + w - 1]);
    }
    mask[..w].fill(1);
    mask[n - w..].fill(1);
    stack.extend(1..w - 1);
    stack.extend(n - w + 1..n - 1);
    while let Some(i) = stack.pop() {
        // The left and right columns are already marked, so linear
        // neighbours across a row boundary can never join two regions.
        for j in [i.wrapping_sub(w), i + w, i.wrapping_sub(1), i + 1] {
            if j < n && mask[j] == 0 && gradient[j] < limit {
                mask[j] = 1;
                stack.push(j);
            }
        }
    }
}

fn enclosed(rgb: &[[u8; 3]], gray: &[u8], w: usize, h: usize) -> Option<Quad> {
    let n = w * h;
    let mut gradient = vec![0; n];
    let change = |a: usize, b: usize| (0..3).map(|c| rgb[a][c].abs_diff(rgb[b][c])).max().unwrap();
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            gradient[i] = change(i - 1, i + 1).max(change(i - w, i + w));
        }
    }
    let mut queue = Vec::new();
    let mut outside = vec![0; n];
    let mut tmp = vec![0; n];
    let mut visited = vec![0; n];
    // Start with strong edges on a textured desk, then try progressively
    // fainter borders. If the page touches the frame, the exterior can
    // leak in. In that case also check a large connected smooth surface.
    for limit in [Some(48), Some(24), Some(12), Some(6), None] {
        if let Some(step) = limit {
            exterior(&gradient, w, step, &mut outside, &mut queue);
            dilate_rect(&outside, w, h, 2, 2, &mut tmp, &mut visited);
        } else {
            for (i, p) in visited.iter_mut().enumerate() {
                let (x, y) = (i % w, i / w);
                *p = u8::from(gradient[i] >= 32 || x < 2 || x >= w - 2 || y < 2 || y >= h - 2);
            }
        }
        let mut pick = None;
        for start in 0..n {
            if visited[start] != 0 {
                continue;
            }
            visited[start] = 1;
            queue.clear();
            queue.push(start);
            let mut head = 0;
            // Both masks exclude a two-pixel rim, including the neighbours
            // used to check for printed strokes below.
            while head < queue.len() {
                let i = queue[head];
                head += 1;
                for j in [i - w, i + w, i - 1, i + 1] {
                    if visited[j] == 0 {
                        visited[j] = 1;
                        queue.push(j);
                    }
                }
            }
            let min_area = if limit.is_some() {
                n.div_ceil(25)
            } else {
                n.div_ceil(4)
            };
            if queue.len() < min_area || queue.len() * 4 > n * 3 {
                continue;
            }
            let edge = if limit.is_some() {
                Edge::Inset
            } else {
                Edge::Smooth
            };
            if let Some(q) = silhouette(&queue, gray, w, h, edge) {
                // Two complete sheets are ambiguous.
                if pick.is_some() {
                    return None;
                }
                pick = Some(q);
            }
        }
        if pick.is_some() {
            return pick;
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq)]
enum Edge {
    Strip,    // A narrow sheet can span two opposite sides of the sensor.
    Envelope, // Use the enclosing rectangle as a seed for a fragmented surface.
    Inset,    // Exterior dilated two pixels into the page.
    Smooth,   // Boundary of the smooth component.
    Opened,   // Opening restores straight edges. The page may curve.
}

// Find four approximate corners on the hull, then refit each side using
// the full component in local coordinates. Horizontal and diagonal pages
// use the same line fitter.
fn silhouette(points: &[usize], gray: &[u8], w: usize, h: usize, edge: Edge) -> Option<Quad> {
    let curl = matches!(edge, Edge::Strip | Edge::Opened);
    let rim_offset = if edge == Edge::Inset { 2.5 } else { 0.5 };
    let mut span = vec![(w, 0); h];
    let mut ink = 0;
    for &i in points {
        let (x, y) = (i % w, i / w);
        span[y].0 = span[y].0.min(x);
        span[y].1 = span[y].1.max(x);
        // An opened component can reach the actual edge of the sensor.
        if x < 2 || y < 2 || x + 2 >= w || y + 2 >= h {
            continue;
        }
        let light = gray[i - 2]
            .min(gray[i + 2])
            .max(gray[i - 2 * w].min(gray[i + 2 * w]));
        ink += usize::from(light > gray[i].saturating_add(10));
    }
    if ink * 200 < points.len() || ink * 5 > points.len() {
        return None;
    }
    let mut rim = Vec::new();
    for (y, (left, right)) in span.into_iter().enumerate() {
        if left <= right {
            rim.extend([(left as i32, y as i32), (right as i32, y as i32)]);
        }
    }
    let hull: Vec<_> = convex_hull(&mut rim)
        .into_iter()
        .map(|(x, y)| (x as f32 + 0.5, y as f32 + 0.5))
        .collect();
    if edge == Edge::Envelope {
        let q = super::super::min_area_rect(&hull)?;
        return (polygon_area(&q) <= points.len() as f32 * 1.4 && plausible(&q, w, h)).then_some(q);
    }
    let rough: Quad = simplify_to_4(&hull).try_into().ok()?;
    let area = polygon_area(&rough);
    if area < points.len() as f32 * 0.85 || area > points.len() as f32 * 1.20 {
        return None;
    }
    let mut lines = [(0., 0., 0., 0.); 4];
    for (s, line) in lines.iter_mut().enumerate() {
        let (u, v) = (rough[s], rough[(s + 1) % 4]);
        let len = dist(u, v);
        if len < area.sqrt() * 0.4 || cross_f(u, v, rough[(s + 2) % 4]) < 0.45 * area {
            return None;
        }
        let (dx, dy) = ((v.0 - u.0) / len, (v.1 - u.1) / len);
        let mut projection = vec![f32::INFINITY; len.ceil() as usize];
        for &p in points {
            let (x, y) = ((p % w) as f32 + 0.5 - u.0, (p / w) as f32 + 0.5 - u.1);
            let t = (x * dx + y * dy).floor() as isize;
            if let Some(r) = projection.get_mut(t as usize) {
                *r = r.min(y * dx - x * dy);
            }
        }
        let pts: Vec<_> = projection
            .iter()
            .enumerate()
            .filter(|(_, r)| r.is_finite())
            .map(|(x, &r)| (x as f32 + 0.5, r))
            .collect();
        let fitted = fit(&pts, 2.5);
        if curl && fitted.as_ref().is_none_or(|l| l.support < 0.85) {
            if (pts.iter().filter(|&&(_, r)| r.abs() < len * 0.09).count() as f32) < len * 0.80 {
                return None;
            }
            // A bent edge can bow inwards. Use its outer support, but
            // exclude isolated glints connected to the paper.
            let mut offsets: Vec<_> = pts.iter().map(|&(_, r)| r).collect();
            let k = offsets.len() / 20;
            let r = offsets.select_nth_unstable_by(k, f32::total_cmp).1.min(0.) - rim_offset;
            *line = (u.0 - r * dy, u.1 + r * dx, dx, dy);
            continue;
        }
        let l = fitted?;
        if l.support < 0.65 {
            return None;
        }
        let r = l.b - rim_offset;
        *line = (u.0 - r * dy, u.1 + r * dx, dx - dy * l.k, dy + dx * l.k);
    }
    let mut q = rough;
    for s in 0..4 {
        q[s] = line_cross(lines[(s + 3) % 4], lines[s])?;
    }
    if !clockwise_page(&q)
        || q.iter().any(|&(x, y)| {
            x.min(y).min(w as f32 - x).min(h as f32 - y)
                < if curl { -0.05 * w.max(h) as f32 } else { -3. }
        })
    {
        return None;
    }
    // A clipped sheet can have corners just outside the sensor. Clamping
    // these independently tilts a whole edge and can cut off the heading.
    let q = order_corners(&if curl { q } else { bound(q, w, h) });
    if !clockwise_page(&q) || surrounded_by_print(&q, gray, w, h) {
        return None;
    }
    Some(q)
}

fn paper_light([r, g, b]: [u8; 3], spread: u8) -> bool {
    let dark = r.min(g).min(b);
    // Allow a gradual warm cast, without treating saturated surfaces
    // (or a bright single colour channel) as a sheet of paper.
    dark > 128
        && (r.max(g).max(b) - dark < spread || (r >= g && g >= b && r - g <= 36 && g - b <= 36))
}

// When the old outline runs down the sensor edge it can include a
// second document. Conversely, one clipped sheet lets the flood run
// through the page. In both cases look for a contiguous neutral surface.
fn clipped(rgb: &[[u8; 3]], gray: &[u8], w: usize, h: usize, old: Option<Quad>) -> Option<Quad> {
    let n = w * h;
    let mut mask: Vec<_> = rgb
        .iter()
        .map(|&[r, g, b]| {
            let lo = r.min(g).min(b);
            u8::from(lo > 128 && r.max(g).max(b) - lo < 24)
        })
        .collect();
    // A warm desk next to neutral paper must not become part of the page.
    // Broaden the colour range only if the neutral area is insufficient.
    if mask.iter().map(|&x| x as usize).sum::<usize>() < n / 5 {
        for (m, &p) in mask.iter_mut().zip(rgb) {
            *m = u8::from(paper_light(p, 24));
        }
    }
    let (q, area) = surface(mask, gray, w, h, Edge::Opened)?;
    let touching = frame_sides(&bound(q, w, h), w, h);
    if let Some(orig) = old {
        let (x, y) = quad_center(&q);
        let frac = polygon_area(&q) / polygon_area(&orig);
        if !quad_contains(&orig, 1., x, y) || !(0.45..0.92).contains(&frac) || touching != 0 {
            return None;
        }
        let near = separation(&q, rgb, w, h);
        if near[1] < 24 || near[2] < 48 {
            return None;
        }
        return Some(q);
    }
    let q = bound(q, w, h);
    if touching != 1 {
        return None;
    }
    // Look across the curl rather than just across the line joining
    // the corners. The fourth side can coincide with the camera frame.
    let radius = (area as f32).sqrt() * 0.05;
    let scores = separation_at(&q, rgb, w, h, [radius * 0.5, radius, radius * 1.5]);
    if scores[1] < 10 || scores[2] < 20 {
        return None;
    }
    Some(q)
}

fn surface(
    mut mask: Vec<u8>,
    gray: &[u8],
    w: usize,
    h: usize,
    edge: Edge,
) -> Option<(Quad, usize)> {
    let n = w * h;
    // Open the mask before filling holes, so a narrow channel of desk
    // between two pages stays connected to the outside.
    let mut tmp = vec![0; n];
    let mut buf = vec![0; n];
    for v in &mut mask {
        *v ^= 1;
    }
    dilate_rect(&mask, w, h, 2, 2, &mut tmp, &mut buf);
    for v in &mut buf {
        *v ^= 1;
    }
    dilate_rect(&buf, w, h, 2, 2, &mut tmp, &mut mask);
    // Bridge gaps in fragmented print only on a small surface. Closing
    // a near-full page can connect it to its surroundings.
    if edge == Edge::Envelope && mask.iter().filter(|&&v| v != 0).count() < n / 2 {
        let r = w.min(h) / 60;
        dilate_rect(&mask, w, h, r, r, &mut tmp, &mut buf);
        for p in &mut buf {
            *p ^= 1;
        }
        dilate_rect(&buf, w, h, r, r, &mut tmp, &mut mask);
        for p in &mut mask {
            *p ^= 1;
        }
    }
    // Restore enclosed letters and dense text blocks. Otherwise the bright
    // mask itself prevents silhouette from ever sampling black strokes.
    exterior(&mask, w, 1, &mut tmp, &mut Vec::new());
    for (p, outside) in mask.iter_mut().zip(tmp) {
        *p |= 1 - outside;
    }
    let mut parent = Vec::new();
    let components = super::label_components(
        &mask,
        w,
        h,
        &mut parent,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut Vec::new(),
    );
    let &(count, root) = components.first()?;
    let area = count as usize;
    let (minimum, maximum) = match edge {
        Edge::Envelope => (n / 20, n),
        Edge::Strip => (n / 20, n / 4),
        _ => (n / 5, 3 * n / 4),
    };
    if !(minimum..=maximum).contains(&area)
        || components.get(1).is_some_and(|z| 4 * z.0 >= 3 * count)
    {
        return None;
    }
    let pts: Vec<_> = (0..n)
        .filter(|&i| mask[i] != 0 && super::find(&mut parent, i) == root)
        .collect();
    Some((silhouette(&pts, gray, w, h, edge)?, area))
}

// Count dark strokes with lighter paper on both sides. Use this only to
// reject weak proposals, never to force a tighter crop around the ink.
fn strokes(q: &Quad, g: &[u8], w: usize, h: usize) -> (usize, usize) {
    let (mut inside, mut outside) = (0, 0);
    for y in 3..h - 3 {
        for x in 3..w - 3 {
            let i = y * w + x;
            let light = g[i - 3].min(g[i + 3]).max(g[i - 3 * w].min(g[i + 3 * w]));
            if light > 125 && light > g[i].saturating_add(36) {
                if quad_contains(q, 1., x as f32 + 0.5, y as f32 + 0.5) {
                    inside += 1;
                } else {
                    outside += 1;
                }
            }
        }
    }
    (inside, outside)
}

fn light_mask(rgb: &[[u8; 3]], spread: u8, level: u8) -> Vec<u8> {
    rgb.iter()
        .map(|&[r, g, b]| u8::from(g > level && r.max(g).max(b) - r.min(g).min(b) <= spread))
        .collect()
}

// Reuse the clipped-sheet component and hole filling. This time the
// mask supplies an initial envelope only. Require visible edges and a
// concentration of print before replacing a weak or absent outline.
fn envelope(
    rgb: &[[u8; 3]],
    gray: &[u8],
    w: usize,
    h: usize,
    spread: u8,
    level: u8,
) -> Option<Quad> {
    let mask = light_mask(rgb, spread, level);
    surface(mask, gray, w, h, Edge::Envelope).map(|(q, _)| q)
}
fn fragmented(rgb: &[[u8; 3]], gray: &[u8], w: usize, h: usize) -> Option<Quad> {
    // Neutral paper on warm fabric, tinted paper on a dark desk, then
    // a bright strip crossing the entire field of view.
    for (spread, level) in [(6, 110), (64, 110), (64, 160)] {
        let Some(q) = envelope(rgb, gray, w, h, spread, level) else {
            continue;
        };
        let contrast = separation(&q, rgb, w, h);
        let (inside, outside) = strokes(&q, gray, w, h);
        // An end-to-end receipt has only two real edges. Require a
        // narrow connected strip with print, not an arbitrary panel.
        if contrast[2] > 64
            && frame_sides(&q, w, h) == 2
            && polygon_area(&q) < 0.25 * (w * h) as f32
            && inside > outside
        {
            return Some(bound(q, w, h));
        }
        if level > 110
            || contrast[1] < 5
            || contrast[3] < 12
            || inside < 100
            || outside * 5 >= inside
        {
            continue;
        }
        if let Some(result) = refit(q, rgb, w, h) {
            if strokes(&result, gray, w, h).0 * 100 >= inside * 99 {
                return Some(result);
            }
        }
    }
    // A diagonal strip may be too thin for an axis-aligned opening.
    // Recheck the adaptive centre colour on the two visible edges.
    let mask = super::paper_mask(rgb, w, h, true)?;
    let (q, area) = surface(mask, gray, w, h, Edge::Strip)?;
    let (inside, outside) = strokes(&q, gray, w, h);
    if area * 4 < w * h
        && frame_sides(&q, w, h) == 2
        && separation(&q, rgb, w, h)[2] >= 64
        && inside > outside
    {
        return Some(bound(q, w, h));
    }
    None
}

// A shadow may end the paper mask on the page itself. Conversely the
// envelope of a broken mask is a loose rectangle, not the perspective
// transform. Measure a straight edge across many independent scan lines.
#[derive(Clone, Copy, PartialEq)]
enum Search {
    BeyondShadow,
    NearEnvelope,
}

fn fit_side(
    q: &Quad,
    s: usize,
    rgb: &[[u8; 3]],
    w: usize,
    h: usize,
    mode: Search,
) -> Option<(f32, f32)> {
    let a = q[s];
    let b = q[(s + 1) % 4];
    let len = dist(a, b);
    if len < 12. {
        return None;
    }
    let (dx, dy) = ((b.0 - a.0) / len, (b.1 - a.1) / len);
    let area = polygon_area(q);
    let depth = area / len;
    let extent = area.sqrt() * 0.16;
    let (first, last, radius, threshold, tolerance) = match mode {
        Search::BeyondShadow => (-10, (depth * 0.5) as i32, 4, 32, 6.),
        Search::NearEnvelope => (-(extent as i32), extent as i32, 3, 14, 5.),
    };
    let mut points = Vec::with_capacity(34);
    let mut continuous = 0;
    for j in 3..37 {
        let t = len * j as f32 / 40.;
        let sample = |offset: f32| {
            let x = a.0 + t * dx + offset * dy;
            let y = a.1 + t * dy - offset * dx;
            ((0.0..w as f32).contains(&x) && (0.0..h as f32).contains(&y))
                .then(|| rgb[y as usize * w + x as usize].map(i32::from))
        };
        if mode == Search::BeyondShadow {
            if let (Some(inner), Some(outer)) = (sample(-3.), sample(3.)) {
                let [r, g, b] = outer;
                let lo = r.min(g).min(b);
                if lo > 80
                    && r.max(g).max(b) - lo < 48
                    && (0..3).all(|i| (inner[i] - outer[i]).abs() < 20)
                {
                    continuous += 1;
                }
            }
        }
        let mut best = (0, 0_i32);
        // A black stroke can have more contrast than the edge of the
        // sheet. Among strong steps favour the one nearest the mask.
        const STRONG: i32 = 96;
        for d in first..=last {
            let Some(inner) = sample((d - radius) as f32) else {
                continue;
            };
            let Some(outer) = sample((d + radius) as f32) else {
                continue;
            };
            let [r, g, b] = std::array::from_fn(|i| inner[i] - outer[i]);
            let low = r.min(g).min(b);
            let score = match mode {
                // A luminance step alone could be the shadow itself.
                Search::BeyondShadow => r.max(g).max(b) - low,
                Search::NearEnvelope => low.min(STRONG),
            };
            if score > best.0
                || (mode == Search::NearEnvelope && score == STRONG && d.abs() < best.1.abs())
            {
                best = (score, d);
            }
        }
        if best.0 >= threshold {
            points.push((t, best.1 as f32));
        }
    }
    let line = fit(&points, tolerance)?;
    let (left, right) = (line.at(0.), line.at(len));
    let votes = line.support * points.len() as f32;
    let supported = match mode {
        Search::BeyondShadow => {
            continuous >= 12
                && points.len() >= 24
                && votes >= 22.
                && left.min(right) >= -10.
                && left.max(right) >= depth * 0.05
        }
        Search::NearEnvelope => votes >= 18. && left.abs().max(right.abs()) < extent,
    };
    // Leave the outer half of the transition in the image.
    supported.then_some((left + 3., right + 3.))
}

pub(super) fn shifted(q: &Quad, s: usize, (left, right): (f32, f32)) -> (f32, f32, f32, f32) {
    let a = q[s];
    let b = q[(s + 1) % 4];
    let len = dist(a, b);
    let (nx, ny) = ((b.1 - a.1) / len, (a.0 - b.0) / len);
    let start = (a.0 + nx * left, a.1 + ny * left);
    let end = (b.0 + nx * right, b.1 + ny * right);
    (start.0, start.1, end.0 - start.0, end.1 - start.1)
}

// Extend a single weak side along its neighbours. Never pull a corner
// inwards, replace an intentionally off-sensor corner or join two sheets.
fn outer_margin(q: Quad, rgb: &[[u8; 3]], w: usize, h: usize) -> Option<Quad> {
    if bound(q, w, h) != q || !clockwise_page(&q) {
        return None;
    }
    let mut sides =
        (0..4).filter_map(|s| fit_side(&q, s, rgb, w, h, Search::BeyondShadow).map(|r| (s, r)));
    let (s, offsets) = sides.next()?;
    if sides.next().is_some() {
        return None;
    }
    let edge = shifted(&q, s, offsets);
    let limit = 0.6 * polygon_area(&q) / dist(q[s], q[(s + 1) % 4]);
    let mut out = q;
    for (i, other) in [(s, (s + 3) % 4), ((s + 1) % 4, (s + 2) % 4)] {
        let (x, y) = q[i];
        let (u, v) = q[other];
        let p = line_cross(edge, (x, y, x - u, y - v))?;
        if (p.0 - x) * (x - u) + (p.1 - y) * (y - v) > 0. {
            if dist(p, (x, y)) >= limit {
                return None;
            }
            out[i] = p;
        }
    }
    (out != q && bound(out, w, h) == out && clockwise_page(&out)).then_some(out)
}

pub(super) fn refit(q: Quad, rgb: &[[u8; 3]], w: usize, h: usize) -> Option<Quad> {
    let mut supported = 0;
    // A clipped component has lost the end of one or more rows.
    // Keep a wider margin where an edge cannot be fitted independently.
    let pad = polygon_area(&q).sqrt() * if bound(q, w, h) != q { 0.10 } else { 0.04 };
    let lines: [_; 4] = std::array::from_fn(|s| {
        let offsets = fit_side(&q, s, rgb, w, h, Search::NearEnvelope);
        supported += usize::from(offsets.is_some());
        shifted(&q, s, offsets.unwrap_or((pad, pad)))
    });
    if supported < 2 {
        return None;
    }
    let mut result = q;
    for i in 0..4 {
        result[i] = line_cross(lines[(i + 3) % 4], lines[i])?;
    }
    (plausible(&result, w, h) && (0.7..=1.4).contains(&(polygon_area(&result) / polygon_area(&q))))
        .then_some(result)
}

fn plausible(q: &Quad, w: usize, h: usize) -> bool {
    clockwise_page(q)
        && q.iter()
            .all(|&(x, y)| x.min(y).min(w as f32 - x).min(h as f32 - y) >= -0.1 * w.max(h) as f32)
}

fn frame_sides(q: &Quad, w: usize, h: usize) -> usize {
    let edges = [
        (0., 1., 0.),
        (0., 1., h as f32),
        (1., 0., 0.),
        (1., 0., w as f32),
    ];
    edges
        .into_iter()
        .filter(|&(a, b, c)| {
            q.iter()
                .filter(|&&(x, y)| (x * a + y * b - c).abs() <= 3.)
                .count()
                >= 2
        })
        .count()
}

// A table inside a close-up can have four straight borders but no
// transition to a desk on any of them. If the camera mostly sees light
// paper and there is print beyond that outline, preserve the entire image.
pub(super) fn inner_grid(q: &Quad, rgb: &[[u8; 3]], gray: &[u8], w: usize, h: usize) -> bool {
    if polygon_area(q) > 0.9 * (w * h) as f32 {
        return false;
    }
    let edges = separation_at(q, rgb, w, h, [8., 14., 20.]);
    if edges[2] >= 20 {
        return false;
    }
    // One strong inside edge could be a shaded header. Require light
    // paper across the outside margin in that case, not a strip of desk.
    let mut outside = 0;
    let mut paper = 0;
    let mut light = 0;
    let mut print = 0;
    let widths: [f32; 4] = std::array::from_fn(|s| -4. * dist(q[s], q[(s + 1) % 4]));
    for y in 2..h - 2 {
        for x in 2..w - 2 {
            let i = y * w + x;
            let bright = paper_light(rgb[i], 32);
            if bright {
                light += 1;
            }
            let stroke = gray[i] < 160
                && gray[i - 2]
                    .min(gray[i + 2])
                    .max(gray[i - 2 * w].min(gray[i + 2 * w]))
                    > gray[i] + 35;
            if (stroke || edges[3] >= 20)
                && (0..4).any(|s| {
                    let (a, b) = (q[s], q[(s + 1) % 4]);
                    cross_f(a, b, (x as f32, y as f32)) < widths[s]
                })
            {
                print += usize::from(stroke);
                outside += 1;
                paper += usize::from(bright);
            }
        }
    }
    light * 5 > (w - 4) * (h - 4) * 4
        && print * 2000 > w * h
        && (edges[3] < 20 || paper * 5 > outside * 4)
}

#[cfg(test)]
mod crop_surface {
    use super::*;

    #[test]
    fn dark_card_and_inset_panel_are_distinguished_by_surrounding_print() {
        let (w, h) = (300, 400);
        let mut px = vec![[215; 3]; w * h];
        for y in 50..140 {
            for x in 70..230 {
                let ink = y % 15 < 2 && (90..200).contains(&x);
                px[y * w + x] = [if ink { 12 } else { 82 }; 3];
            }
        }
        let check = |pixels: &[[u8; 3]]| {
            let g: Vec<_> = pixels.iter().map(|p| p[0]).collect();
            recover(pixels, &g, w, h, None).map(|(kind, _)| kind)
        };
        assert_eq!(check(&px), Some("enclosed"));
        for y in (170..370).step_by(12) {
            px[y * w + 70..y * w + 230].fill([20; 3]);
        }
        assert_eq!(check(&px), Some("hold"));
    }

    #[test]
    fn a_dark_sensor_rim_is_not_a_page_boundary() {
        let (w, h) = (180, 210);
        let mut pixels = vec![[230; 3]; w * h];
        pixels[..w].fill([35; 3]);
        let q = [(20., 0.), (160., 0.), (160., 180.), (20., 180.)];
        assert_eq!(separation(&q, &pixels, w, h), [0; 4]);
    }

    #[test]
    fn shaded_header_has_paper_outside_it() {
        let (w, h) = (300, 400);
        let mut p = vec![[235, 207, 176]; w * h];
        let q = [(40., 70.), (260., 70.), (260., 340.), (40., 340.)];
        for y in 70..100 {
            p[y * w + 40..y * w + 260].fill([105; 3]);
        }
        let check = |p: &[[u8; 3]]| {
            let g: Vec<_> = p.iter().map(|v| v[1]).collect();
            inner_grid(&q, p, &g, w, h)
        };
        assert!(!check(&p));
        p[30 * w + 50..30 * w + 250].fill([40; 3]);
        assert!(check(&p));
        for y in 0..h {
            p[y * w..y * w + 40].fill([45; 3]);
        }
        assert!(!check(&p));
    }

    #[test]
    fn smooth_component_has_no_dilation_to_undo() {
        let (w, h) = (240, 240);
        let mut gray = vec![225; w * h];
        let mut pts = vec![];
        for y in 25..215 {
            for x in 40..200 {
                pts.push(y * w + x);
                if y % 9 == 0 && (54..185).contains(&x) {
                    gray[y * w + x] = 40;
                }
            }
        }
        let q = silhouette(&pts, &gray, w, h, Edge::Smooth).unwrap();
        assert!(
            dist(q[0], (40., 25.)) < 1. && dist(q[2], (200., 215.)) < 1.,
            "{q:?}"
        );
    }

    // The lower edge is outside the photograph. No antialiasing around
    // the ink: every stroke is completely absent in the bright mask.
    fn page(tint: [u8; 3], text: Option<u8>, curve: bool) -> Option<Quad> {
        let (w, h) = (300, 400);
        let mut rgb = vec![[45, 62, 78]; w * h];
        for x in 50..250 {
            let u = (x as f32 - 50.) / 199.;
            let bow = if curve {
                (48. * u * (1. - u)).round() as usize
            } else {
                0
            };
            for y in 90 + bow..h {
                let glyph =
                    (67..233).contains(&x) && x % 10 < 7 && (118..370).contains(&y) && y % 6 < 2;
                rgb[y * w + x] = if glyph {
                    text.map_or(tint, |v| [v; 3])
                } else {
                    tint
                };
            }
        }
        let gray: Vec<_> = rgb.iter().map(|p| p[1]).collect();
        clipped(&rgb, &gray, w, h, None)
    }

    #[test]
    fn dense_black_text_survives_paper_mask() {
        let q = page([232; 3], Some(0), false).expect("missing page");
        assert!(frame_sides(&q, 300, 400) == 1);
        assert!(page([232; 3], None, false).is_none());
    }

    #[test]
    fn opening_does_not_shrink_straight_edges() {
        let q = page([232; 3], Some(171), false).unwrap();
        for (a, b) in q
            .into_iter()
            .zip([(50., 90.), (250., 90.), (250., 400.), (50., 400.)])
        {
            assert!(dist(a, b) < 1., "{q:?}");
        }
    }

    #[test]
    fn curled_sheet_keeps_the_outer_corners() {
        let q = page([232; 3], Some(0), true).expect("missing curved page");
        assert!(
            q[0].1 <= 92. && q[1].1 <= 92. && q[0].1 > 85. && q[1].1 > 85.,
            "{q:?}"
        );
        assert_eq!(frame_sides(&q, 300, 400), 1);
    }

    #[test]
    fn warm_paper_with_print_and_blank_control() {
        assert!(page([235, 207, 176], Some(0), false).is_some());
        assert!(page([235, 207, 176], None, false).is_none());
    }
}

#[cfg(test)]
mod crop_develop {
    use super::*;

    #[test]
    fn continue_through_a_shadow_but_not_across_a_desk() {
        let (w, h) = (300, 240);
        let old = [(30., 20.), (210., 20.), (210., 220.), (30., 220.)];
        let sheet = |desk: [u8; 3], end| {
            let mut rgb = vec![desk; w * h];
            for y in 20..220 {
                for x in 30..end {
                    rgb[y * w + x] = if x < 150 { [210; 3] } else { [140; 3] };
                }
            }
            rgb
        };
        let blue = [36, 82, 137];
        let out = outer_margin(old, &sheet(blue, 248), w, h).expect("lost the outer edge");
        assert!(out[1].0 >= 247. && out[2].0 >= 247. && out[1].0 < 255.);
        assert_eq!((out[0], out[3]), (old[0], old[3]));
        // A second strong step outside the real paper is not an extension.
        let mut desk = sheet([70; 3], 210);
        for row in desk.chunks_mut(w) {
            row[248..].fill(blue);
        }
        assert!(outer_margin(old, &desk, w, h).is_none());
        assert!(outer_margin(old, &sheet([60; 3], 248), w, h).is_none());
    }

    #[test]
    fn partial_colour_stripe_is_not_a_page_edge() {
        let mut rgb = vec![[180; 3]; 300 * 240];
        for y in 70..150 {
            rgb[y * 300 + 230..(y + 1) * 300].fill([80, 145, 160]);
        }
        let q = [(30., 20.), (210., 20.), (210., 220.), (30., 220.)];
        assert!(outer_margin(q, &rgb, 300, 240).is_none());
    }

    #[test]
    fn blank_region_does_not_displace_text() {
        let (w, h) = (300, 240);
        let mut gray = vec![150; w * h];
        let patch = [(208., 44.), (275., 45.), (274., 102.), (208., 102.)];
        let rgb = vec![[150; 3]; w * h];
        assert!(recover(&rgb, &gray, w, h, Some(("distant", patch))).is_none());
        for y in (45..185).step_by(10) {
            for x in 40..150 {
                if x % 7 < 4 {
                    gray[y * w + x] = 30;
                }
            }
        }
        let rgb: Vec<_> = gray.iter().map(|&v| [v; 3]).collect();
        assert_eq!(
            recover(&rgb, &gray, w, h, Some(("distant", patch))),
            Some(("hold", patch))
        );
    }

    #[test]
    fn a_printed_strip_can_reach_both_sensor_edges() {
        let (w, h) = (320, 300);
        let mut gray = vec![80; w * h];
        gray[120 * w..180 * w].fill(220);
        let run = |g: &[u8]| fragmented(&g.iter().map(|&v| [v; 3]).collect::<Vec<_>>(), g, w, h);
        assert!(run(&gray).is_none());
        for y in (130..171).step_by(10) {
            for x in 12..305 {
                if x % 8 < 4 {
                    gray[y * w + x] = 30;
                }
            }
        }
        let q = run(&gray).expect("receipt crossing the sensor");
        assert_eq!(frame_sides(&q, w, h), 2);
        for (x, y) in [(12., 130.), (304., 170.)] {
            assert!(quad_contains(&q, 1., x, y));
        }
    }

    #[test]
    fn envelope_needs_supported_edges_and_keeps_outer_strokes() {
        let (w, h) = (360, 320);
        let mut rgb = vec![[70; 3]; w * h];
        let q = [(75., 80.), (282., 80.), (282., 239.), (75., 239.)];
        assert!(refit(q, &rgb, w, h).is_none());
        for y in 75..245 {
            for x in 70..290 {
                let ink = y % 13 < 2 && x % 10 < 5;
                rgb[y * w + x] = if ink { [25; 3] } else { [188; 3] };
            }
        }
        let gray: Vec<_> = rgb.iter().map(|p| p[0]).collect();
        let out = fragmented(&rgb, &gray, w, h).expect("mask with broken rows");
        assert!(quad_contains(&out, 1., 71., 78.) && quad_contains(&out, 1., 284., 235.));
        assert!(!quad_contains(&out, 1., 55., 110.));
    }

    #[test]
    fn missing_edges_keep_the_last_row_on_a_clipped_sheet() {
        let (w, h) = (360, 320);
        let mut rgb = vec![[170; 3]; w * h];
        // Two visible transitions only. The bottom of the bright component
        // blends into the desk before the actual end of the print.
        for y in 0..h {
            for x in 0..w {
                if y < 45 || x >= 280 {
                    rgb[y * w + x] = [65; 3];
                }
            }
        }
        let q = [(-8., 45.), (280., 45.), (280., 254.), (-8., 254.)];
        let out = refit(q, &rgb, w, h).unwrap();
        assert!(quad_contains(&out, 1., 30., 272.), "{out:?}");
        assert!(!quad_contains(&out, 1., 320., 100.));
    }

    #[test]
    fn printed_half_cannot_be_discarded_at_a_colour_fold() {
        let (w, h) = (400, 320);
        let mut rgb = vec![[42; 3]; w * h];
        let mut gray = vec![42; w * h];
        for y in 40..280 {
            for x in 50usize..350 {
                let paper = if x < 200 {
                    [216, 200, 168]
                } else {
                    [202, 193, 185]
                };
                let p = if y % 17 < 2 && x % 9 < 4 && x.abs_diff(200) > 10 && (60..340).contains(&x)
                {
                    [40; 3]
                } else {
                    paper
                };
                rgb[y * w + x] = p;
                gray[y * w + x] = p[1];
            }
        }
        let old = [(50., 40.), (200., 40.), (200., 280.), (50., 280.)];
        let (_, actual) = recover(&rgb, &gray, w, h, Some(("paper", old))).expect("second column");
        assert!(quad_contains(&actual, 1., 333., 220.) && quad_contains(&actual, 1., 66., 130.));
    }
}
