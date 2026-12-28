#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use skrifa::raw::TableProvider;


use resvg::usvg;
use usvg::tiny_skia_path::PathSegment;

pub(crate) struct ShadingRes {
    pub name: String,
    pub kind: u8,
    pub coords: [f32; 6],
    pub matrix: [f32; 6],
    pub stops: Vec<(f32, [f32; 3])>,
}

pub(crate) struct PatternRes {
    pub name: String,
    pub shading: String,
    pub in_form: bool,
}

use crate::decode::{SvgSpace, MAX_SVG_DEPTH, vector_peak_cap, vector_peak_estimate};
use crate::util::fmt_num;
pub(crate) struct VectorPage {
    pub width: u32,
    pub height: u32,
    pub page_w: f64,
    pub page_h: f64,
    pub content: Vec<u8>,
    pub groups: Vec<String>,
    pub content_height: f32,
    pub ext_gs: Vec<(String, f32, f32)>,
    pub shadings: Vec<ShadingRes>,
    pub patterns: Vec<PatternRes>,
    pub images: Vec<ImageRes>,
    pub fonts: Vec<FontRes>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImageColorSpace {
    Gray,
    Rgb,
    Cmyk,
}

pub(crate) struct ImageRes {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub colorspace: ImageColorSpace,
    pub dct: bool,
    pub data: Vec<u8>,
    pub smask: Option<Vec<u8>>,
    pub cmyk_inverted: bool,
    pub icc: Option<Vec<u8>>,
}

pub(crate) struct FontRes {
    pub font_id: usvg::FontKey,
    pub name: String,
    pub subset: Vec<u8>,
    pub is_cff: bool,
    pub upem: u16,
    pub bbox: [i16; 4],
    pub ascent: i16,
    pub descent: i16,
    pub cids: BTreeMap<u16, u16>,
    pub to_unicode: BTreeMap<u16, String>,
    pub widths: BTreeMap<u16, u32>,
}

struct ResolvedPaint {
    color: Option<[f32; 3]>,
    pattern: Option<String>,
    alpha: f32,
}

enum GradientPaint {
    Solid([f32; 3]),
    Pattern(String),
}

/// A non-finite number cannot be written into a PDF content stream: `fmt_num` would emit `NaN`/`inf`,
/// which is not a valid PDF number, and the page would be broken without anybody noticing. The two
/// correct results of this generator are "vector, correct" and "raster, correct"; vector is preferred
/// only when it is *also* correct. So the whole page is validated once, at the single point where the
/// stream is finished, instead of trusting six emit sites to remember the rule.
///
/// The scan is sound because every token in this stream is a number, an operator, a `/Name` or a
/// `<hex>` string: text is written as hex (`0-9A-F`), so the words `NaN` and `inf` cannot occur by
/// accident — if they are present, a non-finite value leaked in.
fn content_is_finite(content: &str) -> bool {
    !content.contains("NaN") && !content.contains("inf")
}

struct PageImages<'a> {
    resources: Vec<ImageRes>,
    cmyk: &'a crate::decode::CmykSources,
}

#[cfg(test)]
pub(crate) fn build_vector_page(tree: &usvg::Tree, target_w: u32, target_h: u32, grayscale: bool) -> Option<VectorPage> {
    build_page(tree, &Default::default(), target_w, target_h, grayscale, &SvgSpace::default())
}

#[cfg(test)]
fn build_svg_page(svg: &crate::decode::ParsedSvg, w: u32, h: u32, grayscale: bool) -> Option<VectorPage> {
    build_svg_charged(svg, w, h, grayscale, &SvgSpace::default())
}

pub(crate) fn build_svg_charged(
    svg: &crate::decode::ParsedSvg, w: u32, h: u32, grayscale: bool, space: &SvgSpace<'_>,
) -> Option<VectorPage> {
    if !svg.images_valid { return None; }
    build_page(&svg.tree, &svg.cmyk, w, h, grayscale, space)
}

fn build_page(tree: &usvg::Tree, cmyk: &crate::decode::CmykSources,
              target_w: u32, target_h: u32, grayscale: bool, space: &SvgSpace<'_>) -> Option<VectorPage> {
    let size = tree.size();
    let sw = size.width();
    if sw <= 0.0 || size.height() <= 0.0 {
        return None;
    }
    let tw = target_w.max(1) as f32;
    let s = tw / sw;
    let th = size.height() * s;
    let y_scale = target_h.max(1) as f32 / th;
    if !th.is_finite() || !y_scale.is_finite() || y_scale < 0.000001 {
        return None;
    }
    let mut groups = Vec::new();

    let mut out = String::new();
    if y_scale != 1.0 {
        out.push_str(&format!("q\n1 0 0 {:.9} 0 0 cm\n", y_scale));
    }
    let mut ext_gs: Vec<(String, f32, f32)> = Vec::new();
    let mut gs_names: BTreeMap<(u16, u16), String> = BTreeMap::new();
    let mut shadings: Vec<ShadingRes> = Vec::new();
    let mut patterns: Vec<PatternRes> = Vec::new();
    let mut images = PageImages { resources: Vec::new(), cmyk };
    let mut fonts: Vec<FontRes> = Vec::new();

    let root = tree.root();
    if root.should_isolate() {
        return None;
    }

    let mut plan = TextPlan::default();
    for node in root.children() {
        if !collect_texts(node, 0, s, &mut plan) {
            return None;
        }
    }
    let vec_need = vector_peak_estimate(tree, grayscale)?.checked_add(plan.raster_bytes)?;
    if vec_need > vector_peak_cap() {
        return None;
    }
    space.claim(vec_need, false)?;
    let text_glyphs = plan.glyphs;
    for (font_id, texts) in &text_glyphs {
        if let Some(r) = tree.font(*font_id).and_then(|face| subset_font(face, texts)) {
            let name = format!("F{}", fonts.len());
            fonts.push(FontRes {
                font_id: *font_id,
                name,
                subset: r.subset,
                is_cff: r.is_cff,
                upem: r.upem,
                bbox: r.bbox,
                ascent: r.ascent,
                descent: r.descent,
                cids: r.cids,
                to_unicode: r.to_unicode,
                widths: r.widths,
            });
        }
    }
    for node in root.children() {
        if !emit_node(node, s, th, grayscale, &mut out, &mut ext_gs, &mut gs_names, &mut shadings, &mut patterns, &mut images, &mut fonts, &mut groups, 0) {
            return None;
        }
    }

    if y_scale != 1.0 {
        out.push_str("Q\n");
    }
    if !content_is_finite(&out) || groups.iter().any(|g| !content_is_finite(g))
        || shadings.iter().any(|sh| !sh.coords.iter().chain(&sh.matrix).all(|x| x.is_finite())
            || sh.stops.iter().any(|(t, color)| !t.is_finite() || color.iter().any(|x| !x.is_finite())))
    {
        return None;
    }

    Some(VectorPage {
        width: target_w.max(1),
        height: target_h.max(1),
        page_w: target_w.max(1) as f64,
        page_h: target_h.max(1) as f64,
        content: out.into_bytes(),
        groups,
        content_height: th,
        ext_gs,
        shadings,
        patterns,
        images: images.resources,
        fonts,
    })
}

#[allow(clippy::too_many_arguments)]
fn emit_node(
    node: &usvg::Node,
    s: f32,
    th: f32,
    grayscale: bool,
    out: &mut String,
    ext_gs: &mut Vec<(String, f32, f32)>,
    gs_names: &mut BTreeMap<(u16, u16), String>,
    shadings: &mut Vec<ShadingRes>,
    patterns: &mut Vec<PatternRes>,
    images: &mut PageImages<'_>,
    fonts: &mut Vec<FontRes>,
    groups: &mut Vec<String>,
    depth: usize,
) -> bool {
    if depth > MAX_SVG_DEPTH {
        return false;
    }
    match node {
        usvg::Node::Group(g) => {
            if let Some(clip) = g.clip_path() {
                if g.mask().is_some()
                    || !g.filters().is_empty()
                    || g.blend_mode() != usvg::BlendMode::Normal
                    || g.opacity().get() < 0.999
                {
                    return false;
                }
                let group_abs = g.abs_transform();
                out.push_str("q\n");
                // References between clipPaths intersect. Each one needs
                // its own clipping operator in the target group's space.
                let mut current = Some(clip);
                let mut level = depth;
                while let Some(layer) = current {
                    level += 1;
                    let mut paths = None;
                    if !emit_clip_children(layer.root(), &layer.transform(), &group_abs, s, th, out, &mut paths, level) {
                        return false;
                    }
                    let Some((rule, _)) = paths else { return false };
                    out.push_str(if rule == usvg::FillRule::EvenOdd { "W*\nn\n" } else { "W\nn\n" });
                    current = layer.clip_path();
                }
                for child in g.children() {
                    if !emit_node(child, s, th, grayscale, out, ext_gs, gs_names, shadings, patterns, images, fonts, groups, depth + 1) {
                        return false;
                    }
                }
                out.push_str("Q\n");
                true
            } else if g.should_isolate() {
                let op = g.opacity().get();
                let opacity_only = op < 1.0
                    && !g.isolate()
                    && g.clip_path().is_none()
                    && g.mask().is_none()
                    && g.filters().is_empty()
                    && g.blend_mode() == usvg::BlendMode::Normal;
                if !opacity_only {
                    return false;
                }
                let mut content = String::new();
                let first_pattern = patterns.len();
                for child in g.children() {
                    if !emit_node(child, s, th, grayscale, &mut content, ext_gs, gs_names, shadings, patterns, images, fonts, groups, depth + 1) {
                        return false;
                    }
                }
                // Each gradient paint has its own pattern, including nested forms.
                for pattern in &mut patterns[first_pattern..] {
                    pattern.in_form = true;
                }
                let name = format!("GSg{}", ext_gs.len());
                out.push_str(&format!("q\n/{name} gs\n/Grp{} Do\nQ\n", groups.len()));
                ext_gs.push((name, op, op));
                groups.push(content);
                true
            } else {
                for child in g.children() {
                    if !emit_node(child, s, th, grayscale, out, ext_gs, gs_names, shadings, patterns, images, fonts, groups, depth + 1) {
                        return false;
                    }
                }
                true
            }
        }
        usvg::Node::Path(p) => emit_path(p, s, th, grayscale, out, ext_gs, gs_names, shadings, patterns),
        usvg::Node::Image(img) => emit_image(img, s, th, grayscale, out, images),
        usvg::Node::Text(t) if complex_glyphs(t) => {
            emit_text_image(node, t, s, th, grayscale, out, images).is_some()
        }
        usvg::Node::Text(t) => emit_text(t, s, th, grayscale, out, ext_gs, gs_names, shadings, patterns, images, fonts, groups, depth),
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_clip_children(
    parent: &usvg::Group,
    clip_t: &usvg::Transform,
    group_abs: &usvg::Transform,
    s: f32,
    th: f32,
    out: &mut String,
    paths: &mut Option<(usvg::FillRule, usvg::tiny_skia_path::Rect)>,
    depth: usize,
) -> bool {
    if depth > MAX_SVG_DEPTH {
        return false;
    }
    for child in parent.children() {
        match child {
            usvg::Node::Path(p) => {
                if !p.is_visible() {
                    continue;
                }
                let fill = match p.fill() {
                    Some(f) => f,
                    None => return false,
                };
                let t = compose(group_abs, clip_t);
                let t = compose(&t, &p.abs_transform());
                let m = usvg::Transform::from_row(
                    s * t.sx,
                    -s * t.ky,
                    s * t.kx,
                    -s * t.sy,
                    s * t.tx,
                    th - s * t.ty,
                );
                let data = match p.data().clone().transform(m) {
                    Some(d) => d,
                    None => return false,
                };
                if data.segments().next().is_none() {
                    continue;
                }
                // Sibling clip shapes form a union in SVG. Combining
                // overlapping paths under one PDF winding rule can punch
                // holes. Leave those cases to the raster renderer.
                let bounds = data.bounds();
                let union = if let Some((rule, previous)) = *paths {
                    if rule != fill.rule() || previous.intersect(&bounds).is_some() {
                        return false;
                    }
                    let Some(joined) = previous.join(&bounds) else { return false };
                    joined
                } else {
                    bounds
                };
                *paths = Some((fill.rule(), union));
                emit_path_data(&data, out);
            }
            usvg::Node::Group(g) => {
                if g.should_isolate() {
                    return false;
                }
                if !emit_clip_children(g, clip_t, group_abs, s, th, out, paths, depth + 1) {
                    return false;
                }
            }
            usvg::Node::Text(t) => {
                if !emit_clip_children(t.flattened(), clip_t, group_abs, s, th, out, paths, depth + 1) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn emit_path(
    p: &usvg::Path,
    s: f32,
    th: f32,
    grayscale: bool,
    out: &mut String,
    ext_gs: &mut Vec<(String, f32, f32)>,
    gs_names: &mut BTreeMap<(u16, u16), String>,
    shadings: &mut Vec<ShadingRes>,
    patterns: &mut Vec<PatternRes>,
) -> bool {
    if !p.is_visible() {
        return true;
    }

    let fill = p.fill();
    let stroke = p.stroke();
    if fill.is_none() && stroke.is_none() {
        return true;
    }

    let t = p.abs_transform();
    let m = usvg::Transform::from_row(
        s * t.sx,
        -s * t.ky,
        s * t.kx,
        -s * t.sy,
        s * t.tx,
        th - s * t.ty,
    );
    let fill_res = match fill {
        None => None,
        Some(f) => match resolve_paint(f.paint(), f.opacity().get(), &m, grayscale, shadings, patterns) {
            Some(rp) => Some((rp, f.rule())),
            None => return false,
        },
    };
    let stroke_res = match stroke {
        None => None,
        Some(st) => match resolve_paint(st.paint(), st.opacity().get(), &m, grayscale, shadings, patterns) {
            Some(rp) => Some(rp),
            None => return false,
        },
    };

    let fill_alpha = fill_res.as_ref().map(|(rp, _)| rp.alpha).unwrap_or(1.0);
    let stroke_alpha = stroke_res.as_ref().map(|rp| rp.alpha).unwrap_or(1.0);

    let gs_name = if fill_alpha < 0.999 || stroke_alpha < 0.999 {
        let key = (alpha_key(fill_alpha), alpha_key(stroke_alpha));
        if let Some(n) = gs_names.get(&key) {
            Some(n.clone())
        } else {
            let n = format!("GS{}", ext_gs.len());
            gs_names.insert(key, n.clone());
            ext_gs.push((n.clone(), fill_alpha, stroke_alpha));
            Some(n)
        }
    } else {
        None
    };

    out.push_str("q\n");
    if let Some(n) = &gs_name {
        out.push_str(&format!("/{} gs\n", n));
    }

    let transformed;
    let data = if stroke.is_some() {
        out.push_str(&format!("{:.9} {:.9} {:.9} {:.9} {:.9} {:.9} cm\n",
            m.sx, m.ky, m.kx, m.sy, m.tx, m.ty));
        p.data()
    } else {
        let Some(path) = p.data().clone().transform(m) else { return false };
        transformed = path;
        &transformed
    };
    emit_path_data(data, out);

    match (&fill_res, &stroke_res, stroke) {
        (Some((fp, rule)), Some(sp), Some(st)) => {
            set_stroke_params(st, 1.0, out);
            set_fill(fp, grayscale, out);
            set_stroke_paint(sp, grayscale, out);
            let even_odd = *rule == usvg::FillRule::EvenOdd;
            if p.paint_order() == usvg::PaintOrder::StrokeAndFill {
                out.push_str("S\n");
                emit_path_data(data, out);
                out.push_str(if even_odd { "f*\n" } else { "f\n" });
            } else {
                out.push_str(if even_odd { "B*\n" } else { "B\n" });
            }
        }
        (Some((fp, rule)), None, _) => {
            set_fill(fp, grayscale, out);
            out.push_str(if *rule == usvg::FillRule::EvenOdd { "f*\n" } else { "f\n" });
        }
        (None, Some(sp), Some(st)) => {
            set_stroke_params(st, 1.0, out);
            set_stroke_paint(sp, grayscale, out);
            out.push_str("S\n");
        }
        _ => {}
    }

    out.push_str("Q\n");
    true
}

struct SubsetResult {
    subset: Vec<u8>,
    is_cff: bool,
    upem: u16,
    bbox: [i16; 4],
    ascent: i16,
    descent: i16,
    cids: BTreeMap<u16, u16>,
    to_unicode: BTreeMap<u16, String>,
    widths: BTreeMap<u16, u32>,
}

fn table_offset(data: &[u8], want: &[u8; 4]) -> Option<usize> {
    if data.len() < 12 {
        return None;
    }
    let num = u16::from_be_bytes([data[4], data[5]]) as usize;
    let mut i = 12usize;
    for _ in 0..num {
        if i + 16 > data.len() {
            return None;
        }
        if &data[i..i + 4] == want {
            return Some(u32::from_be_bytes([data[i + 8], data[i + 9], data[i + 10], data[i + 11]]) as usize);
        }
        i += 16;
    }
    None
}

fn is_color_font(font: &skrifa::FontRef<'_>) -> bool {
    [b"COLR", b"sbix", b"CBDT", b"CBLC", b"SVG "]
        .iter()
        .any(|tag| font.table_data(skrifa::Tag::new(tag)).is_some())
}

fn font_head(data: &[u8]) -> Option<(u16, [i16; 4], i16, i16)> {
    let head = table_offset(data, b"head")?;
    let hhea = table_offset(data, b"hhea")?;
    if head + 44 > data.len() || hhea + 8 > data.len() {
        return None;
    }
    let upem = u16::from_be_bytes([data[head + 18], data[head + 19]]);
    if upem == 0 {
        return None;
    }
    let bbox = [
        i16::from_be_bytes([data[head + 36], data[head + 37]]),
        i16::from_be_bytes([data[head + 38], data[head + 39]]),
        i16::from_be_bytes([data[head + 40], data[head + 41]]),
        i16::from_be_bytes([data[head + 42], data[head + 43]]),
    ];
    let ascent = i16::from_be_bytes([data[hhea + 4], data[hhea + 5]]);
    let descent = i16::from_be_bytes([data[hhea + 6], data[hhea + 7]]);
    Some((upem, bbox, ascent, descent))
}

fn extract_cff_table(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 12 {
        return None;
    }
    let num = u16::from_be_bytes([data[4], data[5]]) as usize;
    let mut i = 12usize;
    for _ in 0..num {
        if i + 16 > data.len() {
            return None;
        }
        if &data[i..i + 4] == b"CFF " {
            let off = u32::from_be_bytes([data[i + 8], data[i + 9], data[i + 10], data[i + 11]]) as usize;
            let len = u32::from_be_bytes([data[i + 12], data[i + 13], data[i + 14], data[i + 15]]) as usize;
            let end = off.checked_add(len)?;
            if end > data.len() {
                return None;
            }
            return Some(data[off..end].to_vec());
        }
        i += 16;
    }
    None
}

fn subset_font(
    face: &usvg::FontData,
    texts: &BTreeMap<u16, String>,
) -> Option<SubsetResult> {
    let data = face.as_bytes();
    if is_color_font(&skrifa::FontRef::from_index(data, face.index).ok()?) {
        return None;
    }
    let glyphs: Vec<u16> = texts.keys().copied().collect();
    let remapper = subsetter::GlyphRemapper::new_from_glyphs_sorted(&glyphs);
    let subset = subsetter::subset(data, face.index, &remapper).ok()?;
    let is_cff = subset.starts_with(b"OTTO");
    let (upem, bbox, ascent, descent) = font_head(&subset)?;
    // All PDF metrics must use remapped CIDs, including the space glyph.
    let embedded = skrifa::FontRef::from_index(&subset, 0).ok()?;
    let metrics = embedded.hmtx().ok()?;
    let mut cids = BTreeMap::new();
    let mut to_unicode = BTreeMap::new();
    let mut widths = BTreeMap::new();
    for (gid, text) in texts {
        let cid = remapper.get(*gid)?;
        let advance = metrics.advance(skrifa::GlyphId::new(cid.into()))?;
        let em = u32::from(upem);
        widths.insert(cid, (u32::from(advance) * 1000 + em / 2) / em);
        cids.insert(*gid, cid);
        let u = if text.is_empty() { "\u{FFFD}".to_string() } else { text.clone() };
        to_unicode.insert(cid, u);
    }
    let subset = if is_cff { extract_cff_table(&subset)? } else { subset };
    Some(SubsetResult { subset, is_cff, upem, bbox, ascent, descent, cids, to_unicode, widths })
}

fn span_native_paint(span: &usvg::layout::Span) -> bool {
    if let Some(f) = &span.fill {
        if !matches!(f.paint(), usvg::Paint::Color(_)) {
            return false;
        }
    }
    if let Some(st) = &span.stroke {
        if !matches!(st.paint(), usvg::Paint::Color(_)) {
            return false;
        }
    }
    for dec in [&span.underline, &span.overline, &span.line_through] {
        if let Some(d) = dec.as_ref() {
            if let Some(f) = d.fill() {
                if !matches!(f.paint(), usvg::Paint::Color(_)) {
                    return false;
                }
            }
            if let Some(st) = d.stroke() {
                if !matches!(st.paint(), usvg::Paint::Color(_)) {
                    return false;
                }
            }
        }
    }
    true
}

#[derive(Default)]
struct TextPlan {
    glyphs: BTreeMap<usvg::FontKey, BTreeMap<u16, String>>,
    raster_bytes: u64,
}

fn complex_glyphs(t: &usvg::Text) -> bool {
    // usvg keeps COLR, SVG and bitmap glyphs as groups with local transforms
    // and clips. Treating their paths as page coordinates corrupts the glyph.
    t.flattened().children().iter().any(|n| !matches!(n, usvg::Node::Path(_)))
}

fn text_rect(t: &usvg::Text, s: f32) -> Option<usvg::tiny_skia_path::IntRect> {
    let b = t.abs_stroke_bounding_box();
    let x = (b.left() * s).floor() - 2.0;
    let y = (b.top() * s).floor() - 2.0;
    let r = (b.right() * s).ceil() + 2.0;
    let bottom = (b.bottom() * s).ceil() + 2.0;
    if [x, y, r, bottom].iter().any(|v| !v.is_finite() || v.abs() > 8_388_608.0) {
        return None;
    }
    usvg::tiny_skia_path::IntRect::from_ltrb(x as i32, y as i32, r as i32, bottom as i32)
}

fn collect_texts(
    node: &usvg::Node,
    depth: usize,
    s: f32,
    plan: &mut TextPlan,
) -> bool {
    if depth > MAX_SVG_DEPTH {
        return false;
    }
    match node {
        usvg::Node::Image(img) if img.is_visible() => {
            if let usvg::ImageKind::PNG(raw) = img.kind() {
                let Some(meta) = png_meta(raw) else { return false };
                if meta.icc.is_some() {
                    let Some(bytes) = plan.raster_bytes.checked_add((ICC_LIMIT + 1) as u64) else {
                        return false;
                    };
                    plan.raster_bytes = bytes;
                    return bytes <= vector_peak_cap();
                }
            }
            true
        }
        usvg::Node::Group(g) => {
            for child in g.children() {
                if !collect_texts(child, depth + 1, s, plan) {
                    return false;
                }
            }
            true
        }
        usvg::Node::Text(t) => {
            if complex_glyphs(t) {
                let Some(rect) = text_rect(t, s) else { return false };
                let pixels = u64::from(rect.width()) * u64::from(rect.height());
                // Pixmap, straight RGB/alpha, zlib buffers and PDF image resources.
                let Some(bytes) = pixels.checked_mul(20).and_then(|n| n.checked_add(4096))
                    .and_then(|n| n.checked_add(plan.raster_bytes)) else { return false };
                plan.raster_bytes = bytes;
                return bytes <= vector_peak_cap();
            }
            let spans = t.layouted();
            if spans.is_empty() {
                return true;
            }
            let mut eligible = true;
            for span in spans {
                if !span.visible {
                    continue;
                }
                if !span_native_paint(span) {
                    eligible = false;
                    break;
                }
                for pg in &span.positioned_glyphs {
                    if pg.id.0 > u16::MAX as u32 {
                        eligible = false;
                        break;
                    }
                }
                if !eligible {
                    break;
                }
            }
            if eligible {
                for span in spans {
                    if !span.visible {
                        continue;
                    }
                    for pg in &span.positioned_glyphs {
                        plan.glyphs.entry(pg.font)
                            .or_default()
                            .entry(pg.id.0 as u16)
                            .or_insert_with(|| pg.text.clone());
                    }
                }
            }
            true
        }
        _ => true,
    }
}

pub(crate) fn to_unicode_cmap(map: &BTreeMap<u16, String>) -> Vec<u8> {
    let mut s = String::new();
    s.push_str("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n");
    s.push_str("/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n");
    s.push_str("/CMapName /Adobe-Identity-UCS def\n");
    s.push_str("/CMapType 2 def\n");
    s.push_str("1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n");
    // ISO 32000-1 §9.10.3 / Adobe TN #5014: at most 100 entries per beginbfchar..endbfchar block.
    let entries: Vec<(u16, &str)> = map.iter().map(|(cid, text)| (*cid, text.as_str())).collect();
    if entries.is_empty() {
        s.push_str("0 beginbfchar\nendbfchar\n");
    } else {
        for chunk in entries.chunks(100) {
            s.push_str(&format!("{} beginbfchar\n", chunk.len()));
            for (cid, text) in chunk {
                let mut hex = String::new();
                for u in text.encode_utf16() {
                    hex.push_str(&format!("{:04X}", u));
                }
                if hex.is_empty() {
                    hex.push_str("FFFD");
                }
                s.push_str(&format!("<{:04X}> <{}>\n", cid, hex));
            }
            s.push_str("endbfchar\n");
        }
    }
    s.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    s.into_bytes()
}

#[allow(clippy::too_many_arguments)]
fn emit_text_flattened(
    t: &usvg::Text,
    s: f32,
    th: f32,
    grayscale: bool,
    out: &mut String,
    ext_gs: &mut Vec<(String, f32, f32)>,
    gs_names: &mut BTreeMap<(u16, u16), String>,
    shadings: &mut Vec<ShadingRes>,
    patterns: &mut Vec<PatternRes>,
    images: &mut PageImages<'_>,
    fonts: &mut Vec<FontRes>,
    groups: &mut Vec<String>,
    depth: usize,
) -> bool {
    let mut stack: Vec<usvg::Node> = t.flattened().children().to_vec();
    stack.reverse();
    while let Some(node) = stack.pop() {
        if let usvg::Node::Group(ref group) = node {
            let mut children: Vec<usvg::Node> = group.children().to_vec();
            children.reverse();
            stack.extend(children);
            continue;
        }
        if !matches!(node, usvg::Node::Path(_)) {
            return false;
        }
        if !emit_node(&node, s, th, grayscale, out, ext_gs, gs_names, shadings, patterns, images, fonts, groups, depth + 1) {
            return false;
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn emit_text(
    t: &usvg::Text,
    s: f32,
    th: f32,
    grayscale: bool,
    out: &mut String,
    ext_gs: &mut Vec<(String, f32, f32)>,
    gs_names: &mut BTreeMap<(u16, u16), String>,
    shadings: &mut Vec<ShadingRes>,
    patterns: &mut Vec<PatternRes>,
    images: &mut PageImages<'_>,
    fonts: &mut Vec<FontRes>,
    groups: &mut Vec<String>,
    depth: usize,
) -> bool {
    if depth > MAX_SVG_DEPTH {
        return false;
    }
    let spans = t.layouted();
    if spans.is_empty() {
        return true;
    }

    for span in spans {
        if !span.visible {
            continue;
        }
        if !span_native_paint(span) {
            return emit_text_flattened(t, s, th, grayscale, out, ext_gs, gs_names, shadings, patterns, images, fonts, groups, depth);
        }
    }

    let mut idx_by_font: HashMap<usvg::FontKey, usize> = HashMap::new();
    for span in spans {
        if !span.visible {
            continue;
        }
        for pg in &span.positioned_glyphs {
            if pg.id.0 > u16::MAX as u32 {
                return emit_text_flattened(t, s, th, grayscale, out, ext_gs, gs_names, shadings, patterns, images, fonts, groups, depth);
            }
            if let std::collections::hash_map::Entry::Vacant(e) = idx_by_font.entry(pg.font) {
                match fonts.iter().position(|f| f.font_id == pg.font) {
                    Some(pos) => {
                        e.insert(pos);
                    }
                    None => return emit_text_flattened(t, s, th, grayscale, out, ext_gs, gs_names, shadings, patterns, images, fonts, groups, depth),
                }
            }
        }
    }

    let m0 = usvg::Transform::default();
    let abs = t.abs_transform();
    let abs_scale = ((abs.sx * abs.sx + abs.ky * abs.ky).sqrt() * (abs.kx * abs.kx + abs.sy * abs.sy).sqrt()).sqrt();
    let stroke_scale = s * abs_scale;

    for span in spans {
        if !span.visible || span.positioned_glyphs.is_empty() {
            continue;
        }
        let fill_res = span.fill.as_ref().and_then(|f| {
            resolve_paint(f.paint(), f.opacity().get(), &m0, grayscale, shadings, patterns)
        });
        let stroke_res = span.stroke.as_ref().and_then(|st| {
            resolve_paint(st.paint(), st.opacity().get(), &m0, grayscale, shadings, patterns)
        });

        let fill_alpha = fill_res.as_ref().map(|r| r.alpha).unwrap_or(1.0);
        let stroke_alpha = stroke_res.as_ref().map(|r| r.alpha).unwrap_or(1.0);
        let gs_name = if fill_alpha < 0.999 || stroke_alpha < 0.999 {
            let key = (alpha_key(fill_alpha), alpha_key(stroke_alpha));
            if let Some(n) = gs_names.get(&key) {
                Some(n.clone())
            } else {
                let n = format!("GS{}", ext_gs.len());
                gs_names.insert(key, n.clone());
                ext_gs.push((n.clone(), fill_alpha, stroke_alpha));
                Some(n)
            }
        } else {
            None
        };
        let mut passes: Vec<bool> = Vec::new();
        let fill_first = !matches!(span.paint_order, usvg::PaintOrder::StrokeAndFill);
        if fill_first {
            if fill_res.is_some() {
                passes.push(true);
            }
            if stroke_res.is_some() {
                passes.push(false);
            }
        } else {
            if stroke_res.is_some() {
                passes.push(false);
            }
            if fill_res.is_some() {
                passes.push(true);
            }
        }

        for dec in [&span.underline, &span.overline] {
            if let Some(d) = dec.as_ref() {
                if !emit_path(d, s, th, grayscale, out, ext_gs, gs_names, shadings, patterns) {
                    return false;
                }
            }
        }

        // Decorations have their own paint, possibly inherited from <text>.
        // Their q/Q scopes must start with neither the glyph alpha nor its dash.
        out.push_str("q\n");
        if let Some(n) = &gs_name {
            out.push_str(&format!("/{} gs\n", n));
        }
        for do_fill in passes {
            if do_fill {
                if let Some(fp) = &fill_res {
                    set_fill(fp, grayscale, out);
                }
                out.push_str("BT\n0 Tr\n");
            } else {
                if let (Some(sp), Some(st)) = (&stroke_res, span.stroke.as_ref()) {
                    set_stroke_params(st, stroke_scale, out);
                    set_stroke_paint(sp, grayscale, out);
                }
                out.push_str("BT\n1 Tr\n");
            }
            for pg in &span.positioned_glyphs {
                let pos = match idx_by_font.get(&pg.font) {
                    Some(p) => *p,
                    None => return false,
                };
                let f = &fonts[pos];
                let cid = match f.cids.get(&(pg.id.0 as u16)) {
                    Some(c) => *c,
                    None => return false,
                };
                let sx = pg.font_size() / f.upem as f32;
                let o = abs.pre_concat(pg.outline_transform());
                let d = usvg::Transform::from_row(
                    s * o.sx,
                    -s * o.ky,
                    s * o.kx,
                    -s * o.sy,
                    s * o.tx,
                    th - s * o.ty,
                );
                let tm = usvg::Transform::from_row(
                    d.sx / sx,
                    d.ky / sx,
                    d.kx / sx,
                    d.sy / sx,
                    d.tx,
                    d.ty,
                );
                out.push_str(&format!(
                    "/{} {} Tf {} {} {} {} {} {} Tm <{:04X}> Tj\n",
                    f.name,
                    fmt_num(pg.font_size()),
                    fmt_num(tm.sx),
                    fmt_num(tm.ky),
                    fmt_num(tm.kx),
                    fmt_num(tm.sy),
                    fmt_num(tm.tx),
                    fmt_num(tm.ty),
                    cid
                ));
            }
            out.push_str("ET\n");
        }

        out.push_str("Q\n");
        if let Some(d) = &span.line_through {
            if !emit_path(d, s, th, grayscale, out, ext_gs, gs_names, shadings, patterns) {
                return false;
            }
        }
    }
    true
}

fn set_fill(rp: &ResolvedPaint, gray: bool, out: &mut String) {
    match (&rp.pattern, &rp.color) {
        (Some(name), _) => out.push_str(&format!("/Pattern cs /{} scn\n", name)),
        (None, Some(c)) if gray => out.push_str(&format!("{} g\n", fmt_num(c[0]))),
        (None, Some(c)) => out.push_str(&format!("{} {} {} rg\n", fmt_num(c[0]), fmt_num(c[1]), fmt_num(c[2]))),
        (None, None) => {}
    }
}

fn set_stroke_paint(rp: &ResolvedPaint, gray: bool, out: &mut String) {
    match (&rp.pattern, &rp.color) {
        (Some(name), _) => out.push_str(&format!("/Pattern CS /{} SCN\n", name)),
        (None, Some(c)) if gray => out.push_str(&format!("{} G\n", fmt_num(c[0]))),
        (None, Some(c)) => out.push_str(&format!("{} {} {} RG\n", fmt_num(c[0]), fmt_num(c[1]), fmt_num(c[2]))),
        (None, None) => {}
    }
}

fn resolve_paint(
    paint: &usvg::Paint,
    alpha: f32,
    m: &usvg::Transform,
    grayscale: bool,
    shadings: &mut Vec<ShadingRes>,
    patterns: &mut Vec<PatternRes>,
) -> Option<ResolvedPaint> {
    match paint {
        usvg::Paint::Color(c) => Some(ResolvedPaint {
            color: Some(if grayscale {
                gray3(c.red, c.green, c.blue)
            } else {
                [fr(c.red), fr(c.green), fr(c.blue)]
            }),
            pattern: None,
            alpha,
        }),
        usvg::Paint::LinearGradient(lg) => {
            let g: &usvg::BaseGradient = lg;
            resolve_gradient(g, 2, [lg.x1(), lg.y1(), lg.x2(), lg.y2(), 0.0, 0.0], m, grayscale, shadings, patterns)
                .map(|gp| into_resolved(gp, alpha))
        }
        usvg::Paint::RadialGradient(rg) => {
            let g: &usvg::BaseGradient = rg;
            resolve_gradient(
                g,
                3,
                [rg.fx(), rg.fy(), rg.fr().get(), rg.cx(), rg.cy(), rg.r().get()],
                m,
                grayscale,
                shadings,
                patterns,
            )
            .map(|gp| into_resolved(gp, alpha))
        }
        _ => None,
    }
}

fn into_resolved(gp: GradientPaint, alpha: f32) -> ResolvedPaint {
    match gp {
        GradientPaint::Solid(c) => ResolvedPaint { color: Some(c), pattern: None, alpha },
        GradientPaint::Pattern(name) => ResolvedPaint { color: None, pattern: Some(name), alpha },
    }
}

fn resolve_gradient(
    base: &usvg::BaseGradient,
    kind: u8,
    coords: [f32; 6],
    m: &usvg::Transform,
    grayscale: bool,
    shadings: &mut Vec<ShadingRes>,
    patterns: &mut Vec<PatternRes>,
) -> Option<GradientPaint> {
    if base.spread_method() != usvg::SpreadMethod::Pad {
        return None;
    }
    let stops = base.stops();
    if stops.is_empty() {
        return None;
    }
    for st in stops {
        if st.opacity().get() < 1.0 {
            return None;
        }
    }

    let degenerate = match kind {
        2 => (coords[0] - coords[2]).abs() < 1e-6 && (coords[1] - coords[3]).abs() < 1e-6,
        3 => coords[5] <= 0.0,
        _ => true,
    };

    if degenerate || stops.len() == 1 {
        let last = stops.last().unwrap().color();
        let c = if grayscale {
            gray3(last.red, last.green, last.blue)
        } else {
            [fr(last.red), fr(last.green), fr(last.blue)]
        };
        return Some(GradientPaint::Solid(c));
    }

    let gt = base.transform();
    let matrix = compose(m, &gt);

    let sname = format!("Sh{}", shadings.len());
    let pname = format!("P{}", patterns.len());

    let mut collected = Vec::with_capacity(stops.len());
    for st in stops {
        let c = st.color();
        let col = if grayscale {
            gray3(c.red, c.green, c.blue)
        } else {
            [fr(c.red), fr(c.green), fr(c.blue)]
        };
        collected.push((st.offset().get(), col));
    }

    if collected[0].0 > 0.0 {
        collected.insert(0, (0.0, collected[0].1));
    }
    let &(offset, color) = collected.last()?;
    if offset < 1.0 {
        collected.push((1.0, color));
    }
    shadings.push(ShadingRes {
        name: sname.clone(),
        kind,
        coords,
        matrix: [matrix.sx, matrix.ky, matrix.kx, matrix.sy, matrix.tx, matrix.ty],
        stops: collected,
    });
    patterns.push(PatternRes {
        name: pname.clone(),
        shading: sname,
        in_form: false,
    });

    Some(GradientPaint::Pattern(pname))
}

fn compose(a: &usvg::Transform, b: &usvg::Transform) -> usvg::Transform {
    usvg::Transform::from_row(
        a.sx * b.sx + a.kx * b.ky,
        a.ky * b.sx + a.sy * b.ky,
        a.sx * b.kx + a.kx * b.sy,
        a.ky * b.kx + a.sy * b.sy,
        a.sx * b.tx + a.kx * b.ty + a.tx,
        a.ky * b.tx + a.sy * b.ty + a.ty,
    )
}

fn set_stroke_params(st: &usvg::Stroke, scale: f32, out: &mut String) {
    out.push_str(&format!("{} w\n", fmt_num(st.width().get() * scale)));
    out.push_str(match st.linecap() {
        usvg::LineCap::Butt => "0 J\n",
        usvg::LineCap::Round => "1 J\n",
        usvg::LineCap::Square => "2 J\n",
    });
    out.push_str(match st.linejoin() {
        usvg::LineJoin::Miter | usvg::LineJoin::MiterClip => "0 j\n",
        usvg::LineJoin::Round => "1 j\n",
        usvg::LineJoin::Bevel => "2 j\n",
    });
    out.push_str(&format!("{} M\n", fmt_num(st.miterlimit().get())));
    if let Some(dash) = st.dasharray() {
        if !dash.is_empty() {
            let list: Vec<String> = dash.iter().map(|v| fmt_num(v * scale)).collect();
            out.push_str(&format!("[{}] {} d\n", list.join(" "), fmt_num(st.dashoffset() * scale)));
        }
    }
}

fn emit_path_data(path: &usvg::tiny_skia_path::Path, out: &mut String) {
    let mut cur = (0.0f32, 0.0f32);
    let mut sub_start = (0.0f32, 0.0f32);
    for seg in path.segments() {
        match seg {
            PathSegment::MoveTo(p) => {
                out.push_str(&format!("{} {} m\n", fmt_num(p.x), fmt_num(p.y)));
                cur = (p.x, p.y);
                sub_start = cur;
            }
            PathSegment::LineTo(p) => {
                out.push_str(&format!("{} {} l\n", fmt_num(p.x), fmt_num(p.y)));
                cur = (p.x, p.y);
            }
            PathSegment::QuadTo(c, e) => {
                let c1x = cur.0 + 2.0 / 3.0 * (c.x - cur.0);
                let c1y = cur.1 + 2.0 / 3.0 * (c.y - cur.1);
                let c2x = e.x + 2.0 / 3.0 * (c.x - e.x);
                let c2y = e.y + 2.0 / 3.0 * (c.y - e.y);
                out.push_str(&format!("{} {} {} {} {} {} c\n", fmt_num(c1x), fmt_num(c1y), fmt_num(c2x), fmt_num(c2y), fmt_num(e.x), fmt_num(e.y)));
                cur = (e.x, e.y);
            }
            PathSegment::CubicTo(c1, c2, e) => {
                out.push_str(&format!("{} {} {} {} {} {} c\n", fmt_num(c1.x), fmt_num(c1.y), fmt_num(c2.x), fmt_num(c2.y), fmt_num(e.x), fmt_num(e.y)));
                cur = (e.x, e.y);
            }
            PathSegment::Close => {
                out.push_str("h\n");
                cur = sub_start;
            }
        }
    }
}

fn fr(v: u8) -> f32 {
    v as f32 / 255.0
}

fn gray3(r: u8, g: u8, b: u8) -> [f32; 3] {
    let l = (r as u32 * 2126 + g as u32 * 7152 + b as u32 * 722) / 10000;
    let y = l as f32 / 255.0;
    [y, y, y]
}

fn alpha_key(a: f32) -> u16 {
    (a.clamp(0.0, 1.0) * 255.0).round() as u16
}

fn emit_text_image(
    node: &usvg::Node,
    t: &usvg::Text,
    s: f32,
    th: f32,
    grayscale: bool,
    out: &mut String,
    images: &mut PageImages<'_>,
) -> Option<()> {
    let bounds = text_rect(t, s)?;
    let bbox = node.abs_layer_bounding_box()?;
    let (w, h) = (bounds.width(), bounds.height());
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    // render_node translates by -bbox.origin internally. Cancel that shift,
    // retain the parent transform, and align to the page's output pixel grid.
    let m = usvg::Transform::from_row(
        s, 0.0, 0.0, s, -(bounds.x() as f32), -(bounds.y() as f32),
    ).pre_concat(t.abs_transform()).pre_translate(bbox.x(), bbox.y());
    resvg::render_node(node, m, &mut pixmap.as_mut())?;
    crate::decode::unpremultiply_rgba(pixmap.data_mut());
    let rgba = image::RgbaImage::from_raw(w, h, pixmap.take())?;
    // A clipped glyph or invalid local render must defer to the full renderer.
    if !rgba.pixels().any(|p| p[3] != 0)
        || (0..w).any(|x| rgba[(x, 0)][3] != 0 || rgba[(x, h - 1)][3] != 0)
        || (0..h).any(|y| rgba[(0, y)][3] != 0 || rgba[(w - 1, y)][3] != 0)
    {
        return None;
    }
    let (colorspace, (data, smask)) = if grayscale {
        (ImageColorSpace::Gray, gray_streams(&rgba)?)
    } else {
        (ImageColorSpace::Rgb, rgba_streams(&rgba, None)?)
    };
    let name = format!("Im{}", images.resources.len());
    out.push_str(&format!("q\n{w} 0 0 {h} {} {} cm\n/{name} Do\nQ\n",
        bounds.x(), fmt_num(th - bounds.bottom() as f32)));
    images.resources.push(ImageRes { name, width: w, height: h, colorspace, dct: false, data,
        smask, cmyk_inverted: false, icc: None });
    Some(())
}

fn emit_image(
    img: &usvg::Image,
    s: f32,
    th: f32,
    grayscale: bool,
    out: &mut String,
    images: &mut PageImages<'_>,
) -> bool {
    if !img.is_visible() {
        return true;
    }

    let size = img.size();
    let wf = size.width().ceil().max(1.0);
    let hf = size.height().ceil().max(1.0);

    let expected = (wf as u32, hf as u32);
    let (colorspace, dct, data, smask, cmyk_inverted, icc) = if grayscale {
        match img.kind() {
            usvg::ImageKind::JPEG(raw)
            | usvg::ImageKind::PNG(raw)
            | usvg::ImageKind::GIF(raw)
            | usvg::ImageKind::WEBP(raw) => match decode_image_gray(raw.as_slice(), expected) {
                Some((gray, smask)) => (ImageColorSpace::Gray, false, gray, smask, false, None),
                None => return false,
            },
            _ => return false,
        }
    } else {
        match images.cmyk.original(img.kind()) {
            usvg::ImageKind::JPEG(raw) => {
                let icc = jpeg_icc(raw.as_slice());
                let class = classify_jpeg(raw.as_slice());
                let Some(stripped) = crate::metadata::strip_jpeg_metadata(raw.as_slice(), false) else {
                    return false;
                };
                match class {
                    Some(JpegClass::Gray) => (ImageColorSpace::Gray, true, stripped, None, false, icc),
                    Some(JpegClass::Rgb) => (ImageColorSpace::Rgb, true, stripped, None, false, icc),
                    Some(JpegClass::CmykInverted) => (ImageColorSpace::Cmyk, true, stripped, None, true, icc),
                    Some(JpegClass::CmykNonInverted) => (ImageColorSpace::Cmyk, true, stripped, None, false, icc),
                    _ => return false,
                }
            },
            usvg::ImageKind::PNG(raw) => {
                let Some(PngMeta { icc, gama, srgb }) = png_meta(raw) else { return false };
                let icc = match icc {
                    Some(compressed) => {
                        let Some(profile) = inflate_profile(compressed) else { return false };
                        // IHDR color type determines the samples, even if
                        // an embedded profile claims a different space.
                        let compatible = matches!((raw.get(25), icc_color_space(&profile)),
                            (Some(0 | 4), Some(ImageColorSpace::Gray))
                            | (Some(2 | 3 | 6), Some(ImageColorSpace::Rgb)));
                        compatible.then_some(profile)
                    }
                    None => None,
                };
                match icc {
                    Some(icc) => match icc_color_space(&icc) {
                        Some(ImageColorSpace::Gray) => match decode_image_gray_raw(raw.as_slice(), expected) {
                            Some((data, smask)) => (ImageColorSpace::Gray, false, data, smask, false, Some(icc)),
                            None => return false,
                        },
                        Some(_) => match decode_image_rgba(raw.as_slice(), expected, None) {
                            Some((data, smask)) => (ImageColorSpace::Rgb, false, data, smask, false, Some(icc)),
                            None => return false,
                        },
                        None => match decode_image_rgba(raw.as_slice(), expected, None) {
                            Some((data, smask)) => (ImageColorSpace::Rgb, false, data, smask, false, None),
                            None => return false,
                        },
                    },
                    None if srgb => match decode_image_rgba(raw.as_slice(), expected, None) {
                        Some((data, smask)) => (ImageColorSpace::Rgb, false, data, smask, false, None),
                        None => return false,
                    },
                    None => {
                        let gama_i = gama.unwrap_or(0) as i64;
                        let lut = if gama_i > 0 && (gama_i - 45455).abs() > 100 {
                            gamma_lut(gama_i as u32)
                        } else {
                            None
                        };
                        match decode_image_rgba(raw.as_slice(), expected, lut.as_ref()) {
                            Some((data, smask)) => (ImageColorSpace::Rgb, false, data, smask, false, None),
                            None => return false,
                        }
                    }
                }
            }
            usvg::ImageKind::WEBP(raw) => {
                let icc = webp_icc(raw.as_slice()).and_then(|i| match icc_color_space(&i) {
                    Some(ImageColorSpace::Rgb) => Some(i),
                    _ => None,
                });
                match decode_image_rgba(raw.as_slice(), expected, None) {
                    Some((data, smask)) => (ImageColorSpace::Rgb, false, data, smask, false, icc),
                    None => return false,
                }
            }
            usvg::ImageKind::GIF(raw) => match decode_image_rgba(raw.as_slice(), expected, None) {
                Some((data, smask)) => (ImageColorSpace::Rgb, false, data, smask, false, None),
                None => return false,
            },
            _ => return false,
        }
    };

    let t = img.abs_transform();
    let m = usvg::Transform::from_row(
        s * t.sx,
        -s * t.ky,
        s * t.kx,
        -s * t.sy,
        s * t.tx,
        th - s * t.ty,
    );

    let name = format!("Im{}", images.resources.len());
    images.resources.push(ImageRes {
        name: name.clone(),
        width: wf as u32,
        height: hf as u32,
        colorspace,
        dct,
        data,
        smask,
        cmyk_inverted,
        // PDF /N must agree with both the embedded profile and the pixels.
        icc: icc.filter(|bytes| icc_color_space(bytes) == Some(colorspace)),
    });

    out.push_str("q\n");
    out.push_str(&format!("{} {} {} {} {} {} cm\n", fmt_num(m.sx), fmt_num(m.ky), fmt_num(m.kx), fmt_num(m.sy), fmt_num(m.tx), fmt_num(m.ty)));
    out.push_str(&format!("{} 0 0 {} 0 {} cm\n", fmt_num(wf), fmt_num(-hf), fmt_num(hf)));
    out.push_str(&format!("/{} Do\n", name));
    out.push_str("Q\n");
    true
}

enum JpegClass {
    Gray,
    Rgb,
    CmykInverted,
    CmykNonInverted,
    Other,
}

fn classify_jpeg(raw: &[u8]) -> Option<JpegClass> {
    let (marker, body) = crate::jpeg_frame_body(raw)?;
    if !matches!(marker, 0xC0..=0xC2) || body.first() != Some(&8) { return None; }
    let nf = crate::metadata::parse_jpeg_sof_body(marker, body, None)?.components;
    let mut adobe_transform: Option<u8> = None;

    let mut i = 2usize;
    while i + 4 <= raw.len() {
        if raw[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = raw[i + 1];
        if marker == 0xFF {
            i += 1;
            continue;
        }
        if marker == 0xD8 || marker == 0xD9 {
            i += 2;
            continue;
        }
        if (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        let len = ((raw[i + 2] as usize) << 8) | (raw[i + 3] as usize);
        if len < 2 || i + 2 + len > raw.len() {
            break;
        }
        match marker {
            0xEE => {
                if len >= 14 && &raw[i + 4..i + 9] == b"Adobe" {
                    adobe_transform = Some(raw[i + 15]);
                }
            }
            0xDA => break,
            _ => {}
        }
        i += 2 + len;
    }

    match nf {
        1 => Some(JpegClass::Gray),
        3 => match adobe_transform {
            None | Some(0 | 1) => Some(JpegClass::Rgb),
            Some(_) => Some(JpegClass::Other),
        },
        4 => match adobe_transform {
            Some(0 | 2) => Some(JpegClass::CmykInverted),
            Some(_) => Some(JpegClass::Other),
            None => Some(JpegClass::CmykNonInverted),
        },
        _ => Some(JpegClass::Other),
    }
}

pub(crate) fn jpeg_icc(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() < 4 || raw[0] != 0xFF || raw[1] != 0xD8 {
        return None;
    }
    let mut chunks = BTreeMap::new();
    let mut total: u8 = 0;
    let mut i = 2usize;
    while i + 4 <= raw.len() {
        if raw[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = raw[i + 1];
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if marker == 0xD8 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            i += 2;
            continue;
        }
        if marker == 0x00 || marker == 0xFF {
            i += 1;
            continue;
        }
        let len = ((raw[i + 2] as usize) << 8) | raw[i + 3] as usize;
        if len < 2 {
            break;
        }
        let seg_end = i + 2 + len;
        if seg_end > raw.len() {
            break;
        }
        if marker == 0xE2 {
            let payload = &raw[i + 4..seg_end];
            if payload.len() > 14 && &payload[..12] == b"ICC_PROFILE\0" {
                let seq = payload[12];
                let count = payload[13];
                if seq >= 1 && count >= 1 && seq <= count {
                    total = count;
                    chunks.insert(seq, payload[14..].to_vec());
                }
            }
        }
        i = seg_end;
    }
    if total == 0 {
        return None;
    }
    let mut icc = Vec::new();
    for seq in 1..=total {
        {
            let c = chunks.get(&seq)?;
            icc.extend_from_slice(c)
        }
    }
    if icc.is_empty() { None } else { Some(icc) }
}

pub(crate) const ICC_LIMIT: usize = 4 * 1024 * 1024;

fn inflate_profile(data: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = flate2::Decompress::new(true);
    let mut profile = Vec::new();
    profile.try_reserve_exact(ICC_LIMIT + 1).ok()?;
    let status = decoder.decompress_vec(data, &mut profile, flate2::FlushDecompress::Finish).ok()?;
    if status != flate2::Status::StreamEnd || decoder.total_in() != data.len() as u64
        || profile.is_empty() || profile.len() > ICC_LIMIT {
        return None;
    }
    profile.shrink_to_fit();
    Some(profile)
}

struct PngMeta<'a> {
    icc: Option<&'a [u8]>,
    gama: Option<u32>,
    srgb: bool,
}

fn png_meta(raw: &[u8]) -> Option<PngMeta<'_>> {
    const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if raw.len() < 8 || &raw[0..8] != SIG {
        return None;
    }
    let mut meta = PngMeta { icc: None, gama: None, srgb: false };
    let mut i = 8usize;
    while i + 8 <= raw.len() {
        let len = u32::from_be_bytes([raw[i], raw[i + 1], raw[i + 2], raw[i + 3]]) as usize;
        let tag = &raw[i + 4..i + 8];
        let data_start = i + 8;
        let payload = raw.get(data_start..data_start.checked_add(len)?)?;
        if tag == b"iCCP" {
            let nul = payload.iter().position(|&b| b == 0)?;
            if meta.icc.is_some() || !(1..=79).contains(&nul) || payload.get(nul + 1) != Some(&0) {
                return None;
            }
            meta.icc = Some(&payload[nul + 2..]);
        } else if tag == b"gAMA" {
            if len >= 4 && meta.gama.is_none() {
                meta.gama = Some(u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]));
            }
        } else if tag == b"sRGB" {
            meta.srgb = true;
        }
        i = data_start + len + 4;
    }
    Some(meta)
}

pub(crate) fn icc_color_space(icc: &[u8]) -> Option<ImageColorSpace> {
    if icc.len() < 128 || &icc[36..40] != b"acsp" {
        return None;
    }
    match &icc[16..20] {
        b"RGB " => Some(ImageColorSpace::Rgb),
        b"GRAY" => Some(ImageColorSpace::Gray),
        b"CMYK" => Some(ImageColorSpace::Cmyk),
        _ => None,
    }
}

#[allow(clippy::neg_cmp_op_on_partial_ord)]
fn gamma_lut(gama: u32) -> Option<[u8; 256]> {
    let g = gama as f64 / 100000.0;
    if !(g > 0.0) || !g.is_finite() {
        return None;
    }
    let mut lut = [0u8; 256];
    for (i, entry) in lut.iter_mut().enumerate() {
        let x = i as f64 / 255.0;
        let linear = x.powf(1.0 / g);
        let srgb = if linear <= 0.0031308 {
            12.92 * linear
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        };
        *entry = (srgb * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    Some(lut)
}

fn webp_icc(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() < 12 || &raw[0..4] != b"RIFF" || &raw[8..12] != b"WEBP" {
        return None;
    }
    let mut i = 12usize;
    while i + 8 <= raw.len() {
        let tag = &raw[i..i + 4];
        let size = u32::from_le_bytes([raw[i + 4], raw[i + 5], raw[i + 6], raw[i + 7]]) as usize;
        let data_start = i + 8;
        if data_start + size > raw.len() {
            break;
        }
        if tag == b"ICCP" {
            return Some(raw[data_start..data_start + size].to_vec());
        }
        i = data_start + size + (size & 1);
    }
    None
}

fn embedded_rgba(raw: &[u8], expected: (u32,u32)) -> Option<image::RgbaImage> {
    let (img, _) = crate::decode::decode_with_limits(raw).ok()?;
    if (img.width(), img.height()) != expected { return None; }
    Some(img.into_rgba8())
}

fn decode_image_rgba(raw: &[u8], expected: (u32,u32), lut: Option<&[u8; 256]>) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    let rgba = embedded_rgba(raw, expected)?;
    rgba_streams(&rgba, lut)
}

fn rgba_streams(rgba: &image::RgbaImage, lut: Option<&[u8; 256]>) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    let mut rgb = Vec::with_capacity((rgba.width() as usize) * (rgba.height() as usize) * 3);
    let mut alpha = Vec::with_capacity((rgba.width() as usize) * (rgba.height() as usize));
    let mut has_alpha = false;
    for px in rgba.pixels() {
        let (r, g, b) = match lut {
            Some(l) => (l[px[0] as usize], l[px[1] as usize], l[px[2] as usize]),
            None => (px[0], px[1], px[2]),
        };
        rgb.push(r);
        rgb.push(g);
        rgb.push(b);
        alpha.push(px[3]);
        if px[3] != 255 {
            has_alpha = true;
        }
    }
    let rgb = crate::util::deflate_zlib(&rgb, 6);
    let smask = if has_alpha {
        Some(crate::util::deflate_zlib(&alpha, 6))
    } else {
        None
    };
    Some((rgb, smask))
}

fn decode_image_gray_raw(raw: &[u8], expected: (u32,u32)) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    let rgba = embedded_rgba(raw, expected)?;
    let mut gray = Vec::with_capacity((rgba.width() as usize) * (rgba.height() as usize));
    let mut alpha = Vec::with_capacity((rgba.width() as usize) * (rgba.height() as usize));
    let mut has_alpha = false;
    for px in rgba.pixels() {
        gray.push(px[0]);
        alpha.push(px[3]);
        if px[3] != 255 {
            has_alpha = true;
        }
    }
    let gray = crate::util::deflate_zlib(&gray, 6);
    let smask = if has_alpha {
        Some(crate::util::deflate_zlib(&alpha, 6))
    } else {
        None
    };
    Some((gray, smask))
}

fn decode_image_gray(raw: &[u8], expected: (u32,u32)) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    let rgba = embedded_rgba(raw, expected)?;
    gray_streams(&rgba)
}

fn gray_streams(rgba: &image::RgbaImage) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    let mut gray = Vec::with_capacity((rgba.width() as usize) * (rgba.height() as usize));
    let mut alpha = Vec::with_capacity((rgba.width() as usize) * (rgba.height() as usize));
    let mut has_alpha = false;
    for px in rgba.pixels() {
        let l = (px[0] as u32 * 2126 + px[1] as u32 * 7152 + px[2] as u32 * 722) / 10000;
        gray.push(l as u8);
        alpha.push(px[3]);
        if px[3] != 255 {
            has_alpha = true;
        }
    }
    let gray = crate::util::deflate_zlib(&gray, 6);
    let smask = if has_alpha {
        Some(crate::util::deflate_zlib(&alpha, 6))
    } else {
        None
    };
    Some((gray, smask))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stroke_order_transform_and_inset_gradient_survive_export() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120">
          <defs><linearGradient id="l"><stop offset="25%" stop-color="red"/>
          <stop offset="75%" stop-color="blue"/></linearGradient></defs>
          <rect x="14" y="24" width="78" height="72" transform="scale(3 1)"
            fill="url(#l)" stroke="black" stroke-width="10" paint-order="stroke fill"/></svg>"##;
        let parsed = crate::decode::parse_svg(svg, None).unwrap();
        let vp = build_vector_page(&parsed.tree, 320, 120, false).unwrap();
        let ops = String::from_utf8(vp.content).unwrap();
        assert!(ops.contains(" cm\n") && ops.contains("10 w\n"), "{ops}");
        assert!(ops.find("\nS\n").unwrap() < ops.find("\nf\n").unwrap());
        let stops = &vp.shadings[0].stops;
        assert_eq!(stops.iter().map(|s| s.0).collect::<Vec<_>>(), [0., 0.25, 0.75, 1.]);
        assert_eq!(stops[0].1, stops[1].1);
        assert_eq!(stops[2].1, stops[3].1);
    }

    #[cfg(windows)]
    #[test]
    fn text_transparency_is_scoped_to_its_span() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120">
          <text x="20" y="86" font-family="Arial" font-size="63"><tspan fill-opacity="0">AAA</tspan><tspan x="173" fill-opacity="1">BBB</tspan></text></svg>"#;
        let parsed = crate::decode::parse_svg(svg, None).unwrap();
        let vp = build_vector_page(&parsed.tree, 320, 120, false).unwrap();
        let ops = String::from_utf8(vp.content).unwrap();
        let after = ops.split_once(" gs\n").unwrap().1;
        let (_, second) = after.split_once("ET\n").unwrap();
        assert!(second.find("Q\n").unwrap() < second.find("BT\n").unwrap(), "{ops}");
    }

    #[test]
    fn review_all_referenced_clips_are_applied() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80">
            <defs>
              <clipPath id="a"><rect width="25" height="80"/></clipPath>
              <clipPath id="b" clip-path="url(#a)"><rect width="50" height="80"/></clipPath>
              <clipPath id="c" clip-path="url(#b)"><rect width="75" height="80"/></clipPath>
            </defs><rect width="100" height="80" clip-path="url(#c)"/></svg>"##;
        let svg = crate::decode::parse_svg(svg, None).unwrap();
        let vp = build_vector_page(&svg.tree, 100, 80, false).unwrap();
        assert_eq!(String::from_utf8(vp.content).unwrap().matches("W\nn\n").count(), 3);
    }

    #[test]
    fn review_overlapping_clip_shapes_do_not_become_a_single_even_odd_path() {
        for (x, vector) in [(20, false), (58, true)] {
            let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80">
                <defs><clipPath id="c" clip-rule="evenodd"><rect width="40" height="80"/>
                <rect x="{x}" width="40" height="80"/></clipPath></defs>
                <rect width="100" height="80" clip-path="url(#c)"/></svg>"##);
            let svg = crate::decode::parse_svg(svg.as_bytes(), None).unwrap();
            assert_eq!(build_vector_page(&svg.tree, 100, 80, false).is_some(), vector);
        }
    }

    #[test]
    fn nested_opacity_uses_transparency_forms_on_a_fractional_canvas() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10.6" height="300">
            <g opacity=".5"><rect width="8" height="300"/>
              <g opacity=".7"><rect x="3" width="7" height="300"/></g>
            </g></svg>"#;
        let parsed = crate::decode::parse_svg(svg, None).unwrap();
        let vp = build_vector_page(&parsed.tree, 11, 300, false).unwrap();
        assert!(vp.images.is_empty());
        assert_eq!(vp.groups.len(), 2);
        assert!((vp.content_height - 300.0 * 11.0 / 10.6).abs() < 0.001);
        let pdf = crate::pdf::page_pdf(crate::pdf::PdfPage::Vector(vp)).unwrap();
        assert_eq!(pdf.windows(14).filter(|v| *v == b"/Subtype /Form").count(), 2);
    }

    #[test]
    fn png_profile_checks_size_end_and_integrity() {
        let compressed = crate::util::deflate_zlib(&[9; 256], 1);
        assert_eq!(inflate_profile(&compressed).unwrap(), [9; 256]);
        assert!(inflate_profile(&compressed[..compressed.len() - 2]).is_none());
        assert!(inflate_profile(b"invalid").is_none());
        for size in [ICC_LIMIT, ICC_LIMIT + 1] {
            let data = crate::util::deflate_zlib(&vec![1; size], 1);
            assert_eq!(inflate_profile(&data).is_some(), size == ICC_LIMIT);
        }
    }

    #[test]
    #[cfg(windows)]
    fn missing_font_keeps_searchable_vector_text() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="360" height="140">
          <text x="12" y="34" font-family="Arial" font-size="24">Search here</text>
          <g transform="translate(30 12) rotate(5)">
           <text x="5" y="82" font-family="UnavailableFixtureFamilyXYZ, Arial" font-size="24">Fallback</text>
          </g>
        </svg>"#;
        let parsed = crate::decode::parse_svg(svg, None).expect("fixture parses");
        let page = build_vector_page(&parsed.tree, 360, 140, false).expect("mixed page");
        assert!(page.images.is_empty());
        assert!(!page.fonts.is_empty());
        assert!(page.content.windows(2).filter(|v| *v == b"Tj").count() > "Search here".len());
    }

    #[test]
    #[cfg(windows)]
    fn oversized_text_rect_is_refused() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200">
          <text x="0" y="50" font-family="Arial" font-size="40">Reject oversized tile</text>
        </svg>"#;
        let parsed = crate::decode::parse_svg(svg, None).expect("fixture parses");
        let usvg::Node::Text(t) = &parsed.tree.root().children()[0] else { panic!("expected text") };
        assert!(text_rect(t, 1.0).is_some());
        assert!(text_rect(t, 1_000_000.0).is_none());
    }

    #[test]
    fn a_non_finite_number_never_reaches_the_pdf_stream() {
        assert!(content_is_finite("1 0 0 1 10 20 cm"));
        assert!(content_is_finite("/P0 scn 0 0 100 100 re f"));
        assert!(!content_is_finite("1 0 0 1 NaN 20 cm"));
        assert!(!content_is_finite("1 0 0 1 inf 20 cm"));
        assert!(!content_is_finite("-inf 0 0 -inf 0 0 cm"));
        assert!(!content_is_finite("0 0 m 10 NaN l"));
    }

    #[test]
    fn hex_encoded_nan_bytes_do_not_trip_the_gate() {
        // The gate checks the stream as text and never decodes hex: those bytes are data, not a value,
        // so a page whose text happens to spell "NaN" must stay vector. If somebody ever "improves"
        // the gate to decode hex first, this test goes red on purpose.
        assert!(
            content_is_finite("BT /F0 12 Tf <4E614E> Tj ET"),
            "hex-encoded text is data, not a value - it must not trigger the raster fallback"
        );
    }

    #[test]
    fn small_embedded_images_still_decode_through_the_limits() {
        let png = include_bytes!("../tests/fixtures/8x8.png");
        assert!(decode_image_rgba(png, (8,8), None).is_some(), "rgba path must keep working");
        assert!(decode_image_gray(png, (8,8)).is_some(), "gray path must keep working");
        assert!(decode_image_gray_raw(png, (8,8)).is_some(), "gray raw path must keep working");
        assert!(decode_image_rgba(png, (9,8), None).is_none());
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

    fn inject_after_soi(jpeg: &[u8], segments: &[u8]) -> Vec<u8> {
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
        let mut out = Vec::with_capacity(jpeg.len() + segments.len());
        out.extend_from_slice(&jpeg[..2]);
        out.extend_from_slice(segments);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    fn make_metadata_segments(exif_sentinel: &[u8], com_sentinel: &[u8], icc_payload: Option<&[u8]>) -> Vec<u8> {
        let mut segs = Vec::new();
        // APP1 Exif
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II\x2a\x00");
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x010Fu16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&(exif_sentinel.len() as u32).to_le_bytes());
        tiff.extend_from_slice(&26u32.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(exif_sentinel);
        let app1_len = (2 + 6 + tiff.len()) as u16;
        segs.extend_from_slice(&[0xFF, 0xE1]);
        segs.extend_from_slice(&app1_len.to_be_bytes());
        segs.extend_from_slice(b"Exif\0\0");
        segs.extend_from_slice(&tiff);
        // COM
        let com_len = (2 + com_sentinel.len()) as u16;
        segs.extend_from_slice(&[0xFF, 0xFE]);
        segs.extend_from_slice(&com_len.to_be_bytes());
        segs.extend_from_slice(com_sentinel);
        // Optional valid 1-based APP2 ICC_PROFILE
        if let Some(icc) = icc_payload {
            let app2_len = (2 + 14 + icc.len()) as u16;
            segs.extend_from_slice(&[0xFF, 0xE2]);
            segs.extend_from_slice(&app2_len.to_be_bytes());
            segs.extend_from_slice(b"ICC_PROFILE\0");
            segs.extend_from_slice(&[1, 1]);
            segs.extend_from_slice(icc);
        }
        segs
    }

    #[cfg(windows)]
    #[test]
    fn revision_decorations_are_outside_glyph_opacity_and_dash() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="360" height="140">
          <text x="10" y="95" font-family="Arial" font-size="72" fill="red" stroke="red"
                text-decoration="underline line-through"><tspan fill="black" stroke="black"
                fill-opacity=".3" stroke-dasharray="6 6">ABC</tspan></text></svg>"#;
        let parsed = crate::decode::parse_svg(svg, None).unwrap();
        let vp = build_svg_page(&parsed, 360, 140, false).unwrap();
        let ops = String::from_utf8(vp.content).unwrap();
        let (before, glyphs) = ops.split_once(" gs\n").unwrap();
        assert!(before.contains("1 0 0 rg"), "{ops}");
        let (_, dash) = glyphs.split_once("[6 6] 0 d").unwrap();
        let (text, after) = dash.split_once("\nQ\n").unwrap();
        assert!(text.contains("ET") && after.contains("1 0 0 RG"), "{ops}");
    }

    fn revision_svg_image(jpeg: &[u8]) -> Vec<u8> {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"
            width="96" height="64"><image width="96" height="64" xlink:href="data:image/jpeg;base64,{}"/></svg>"#,
            base64_encode(jpeg)).into_bytes()
    }

    fn padded_marker(jpeg: &[u8], marker: u8) -> Vec<u8> {
        let pos = jpeg.windows(2).position(|p| p == [0xff, marker]).unwrap();
        let mut out = jpeg.to_vec();
        out.splice(pos..pos, [0xff; 3]);
        out
    }

    #[test]
    fn audit3_fill_before_markers_preserves_pixels_metadata_and_dct() {
        let rgb = image::RgbImage::from_pixel(96, 64, image::Rgb([17, 181, 34]));
        let mut raw = Vec::new();
        rgb.write_to(&mut std::io::Cursor::new(&mut raw), image::ImageFormat::Jpeg).unwrap();
        let mut icc = [0; 128];
        icc[16..20].copy_from_slice(b"RGB ");
        icc[36..40].copy_from_slice(b"acsp");
        icc[60..64].copy_from_slice(&[0xff, 0xff, 0xdd, 0x23]);
        let source = std::sync::Arc::new(inject_after_soi(&raw, &make_metadata_segments(
            b"EXIF", b"COMMENT", Some(&icc))));
        let untouched = crate::metadata::jpeg_for_svg(&source).unwrap();
        assert!(std::sync::Arc::ptr_eq(&source, &untouched));
        for marker in [0xe0, 0xe2, 0xdb, 0xc0, 0xc4, 0xda, 0xd9] {
            let filled = std::sync::Arc::new(padded_marker(&source, marker));
            assert!(matches!(classify_jpeg(&filled), Some(JpegClass::Rgb)));
            assert_eq!(jpeg_icc(&filled).unwrap(), icc);
            assert_eq!(crate::metadata::jpeg_for_svg(&filled).unwrap(), source);
            let svg = crate::decode::parse_svg_for_render(&revision_svg_image(&filled), None).unwrap();
            let pixels = crate::decode::decode_svg(&svg.tree, 96, 64).unwrap().to_rgba8();
            let [r, g, b, a] = pixels.get_pixel(48, 32).0;
            assert!(r < 25 && g > 170 && b < 41 && a == 255, "marker {marker:x}");
            let vp = build_svg_page(&svg, 96, 64, false).unwrap();
            assert_eq!(vp.images.len(), 1);
            assert!(vp.images[0].dct);
            assert_eq!(vp.images[0].icc.as_deref(), Some(icc.as_slice()));
        }
    }

    #[test]
    fn file3_cmyk_icc_and_adobe_inversion_reach_the_final_pdf() {
        let jpeg = include_bytes!("../tests/fixtures/cmyk-bars.jpg");
        let mut profile = [0; 132];
        profile[0..4].copy_from_slice(&132u32.to_be_bytes());
        profile[16..20].copy_from_slice(b"CMYK");
        profile[36..40].copy_from_slice(b"acsp");
        let tagged = inject_after_soi(jpeg, &make_metadata_segments(b"EXIF", b"COM", Some(&profile)));
        let padded = padded_marker(&padded_marker(&tagged, 0xee), 0xe2);
        assert!(matches!(classify_jpeg(&padded), Some(JpegClass::CmykInverted)));
        assert_eq!(jpeg_icc(&padded).unwrap(), profile);
        let svg = crate::decode::parse_svg_for_render(&revision_svg_image(&padded), None).unwrap();
        let vp = build_svg_page(&svg, 96, 64, false).unwrap();
        let pdf = crate::pdf::page_pdf(crate::pdf::PdfPage::Vector(vp)).unwrap();
        for key in ["/ICCBased", "/N 4 /Alternate /DeviceCMYK", "/Decode [1 0 1 0 1 0 1 0]", "/DCTDecode"] {
            assert!(pdf.windows(key.len()).any(|v| v == key.as_bytes()), "{key}");
        }
        assert!(pdf.windows(profile.len()).any(|v| v == profile));
    }

    #[test]
    fn revision_jpeg_icc_must_agree_with_the_channels() {
        let img = image::RgbImage::from_pixel(96, 64, image::Rgb([12, 210, 52]));
        let mut jpg = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
        for signature in [b"GRAY", b"CMYK", b"RGB "] {
            let mut icc = vec![0; 128];
            icc[16..20].copy_from_slice(signature);
            icc[36..40].copy_from_slice(b"acsp");
            let tagged = inject_after_soi(&jpg, &make_metadata_segments(b"exif", b"com", Some(&icc)));
            let parsed = crate::decode::parse_svg(&revision_svg_image(&tagged), None).unwrap();
            let vp = build_svg_page(&parsed, 96, 64, false).unwrap();
            assert_eq!(vp.images.len(), 1);
            assert!(vp.images[0].dct);
            assert_eq!(vp.images[0].icc.is_some(), signature == b"RGB ");
        }
    }

    #[test]
    fn revision_truncated_and_unknown_jpegs_fail_the_document() {
        let img = image::RgbImage::from_pixel(96, 64, image::Rgb([0, 255, 10]));
        let mut jpg = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
        let at = |m| jpg.windows(2).position(|w| w == [0xff, m]).unwrap();
        let frame = at(0xc0);
        let scan = at(0xda);
        let start = scan + 2 + usize::from(u16::from_be_bytes([jpg[scan + 2], jpg[scan + 3]]));
        let mut unknown = jpg.clone();
        unknown[frame + 1] = 0xc5;
        let mut tiny = jpg[..start+1].to_vec();
        tiny.extend_from_slice(&[0xff, 0xd9]);
        for bad in [&jpg[..frame], &unknown, &jpg[..start], &tiny, &jpg[..jpg.len() - 2]] {
            let raw = revision_svg_image(bad);
            let parsed = crate::decode::parse_svg(&raw, None).unwrap();
            assert!(!parsed.images_valid);
            assert!(build_svg_page(&parsed, 96, 64, false).is_none());
            assert!(crate::decode::parse_svg_for_render(&raw, None).is_err());
            assert!(crate::decode::probe_svg_dims(&raw).is_none());
        }
        assert!(crate::decode::parse_svg_for_render(&revision_svg_image(&jpg), None).is_ok());
    }

    #[test]
    fn vector_pdf_strips_embedded_jpeg_exif_preserves_progressive_and_icc() {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(16, 12, |x, y| {
            image::Rgb([(x * 11) as u8, (y * 13) as u8, 90])
        }));
        let exif_sentinel = b"PRIVATE_GPS_SENTINEL\0";
        let com_sentinel = b"PRIVATE_COM_SENTINEL";
        let mut fake_icc = vec![0u8; 128];
        fake_icc[16..20].copy_from_slice(b"RGB ");
        fake_icc[36..40].copy_from_slice(b"acsp");

        // 1. Baseline SOF0 JPEG with EXIF + COM + APP2 ICC.
        let mut baseline = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut baseline), image::ImageFormat::Jpeg)
            .unwrap();
        let baseline_tagged = inject_after_soi(
            &baseline,
            &make_metadata_segments(exif_sentinel, com_sentinel, Some(&fake_icc)),
        );

        // 2. Progressive SOF2 JPEG with EXIF + COM.
        let mut pcfg = crate::config_default();
        pcfg.format = crate::ImageFormat::Jpeg;
        pcfg.progressive = true;
        let progressive = crate::encode::encode_to_vec(&img, &pcfg, None, None).unwrap();
        assert!(
            progressive.windows(2).any(|w| w == [0xFF, 0xC2]),
            "fixture must be a progressive SOF2 JPEG"
        );
        let progressive_tagged = inject_after_soi(
            &progressive,
            &make_metadata_segments(exif_sentinel, com_sentinel, None),
        );

        for (label, jpeg, expect_icc) in [
            ("baseline", &baseline_tagged, true),
            ("progressive", &progressive_tagged, false),
        ] {
            let b64 = base64_encode(jpeg);
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="12"><image width="16" height="12" href="data:image/jpeg;base64,{b64}"/></svg>"#
            );
            let tree = usvg::Tree::from_data(svg.as_bytes(), &usvg::Options::default(), &usvg::Resolvers::default()).unwrap();
            let vp = build_vector_page(&tree, 16, 12, false)
                .unwrap_or_else(|| panic!("{label} JPEG in SVG must stay vector"));
            assert_eq!(vp.images.len(), 1);
            assert!(vp.images[0].dct, "{label} JPEG must remain DCTDecode");
            assert_eq!(vp.images[0].icc.is_some(), expect_icc, "{label} ICC presence");
            assert!(
                !vp.images[0].data.windows(exif_sentinel.len()).any(|w| w == exif_sentinel),
                "{label} EXIF sentinel must be stripped from DCT stream"
            );
            assert!(
                !vp.images[0].data.windows(com_sentinel.len()).any(|w| w == com_sentinel),
                "{label} COM sentinel must be stripped from DCT stream"
            );
            assert!(
                crate::decode::extract_exif(&vp.images[0].data).is_none(),
                "{label} stripped DCT stream must have no EXIF APP1"
            );
            let decoded = image::load_from_memory(&vp.images[0].data)
                .unwrap_or_else(|e| panic!("{label} stripped DCT stream must decode cleanly: {e}"));
            assert_eq!((decoded.width(), decoded.height()), (16, 12));

            let pdf = crate::pdf::page_pdf(crate::pdf::PdfPage::Vector(vp)).unwrap();
            assert!(!pdf.windows(exif_sentinel.len()).any(|w| w == exif_sentinel));
            assert!(!pdf.windows(com_sentinel.len()).any(|w| w == com_sentinel));
            if expect_icc {
                assert!(String::from_utf8_lossy(&pdf).contains("/ICCBased"));
            }
        }

        // 3. Truncated embedded JPEG must trigger clean raster fallback (None).
        let truncated = &baseline_tagged[..baseline_tagged.len() - 6];
        let b64 = base64_encode(truncated);
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="12"><image width="16" height="12" href="data:image/jpeg;base64,{b64}"/></svg>"#
        );
        let tree = usvg::Tree::from_data(svg.as_bytes(), &usvg::Options::default(), &usvg::Resolvers::default()).unwrap();
        assert!(
            build_vector_page(&tree, 16, 12, false).is_none(),
            "truncated embedded JPEG must fall back to raster instead of embedding broken DCT bytes"
        );
    }

    #[test]
    fn to_unicode_cmap_chunks_bfchar_blocks_to_at_most_100_entries() {
        let mut map = BTreeMap::new();
        for cid in 1u16..=150 {
            map.insert(cid, "A".to_string());
        }
        let cmap = String::from_utf8(to_unicode_cmap(&map)).unwrap();
        assert!(cmap.contains("100 beginbfchar\n"), "first block must have 100 entries");
        assert!(cmap.contains("50 beginbfchar\n"), "second block must have 50 entries");
        assert_eq!(cmap.matches("beginbfchar").count(), 2);
        assert_eq!(cmap.matches("endbfchar").count(), 2);
    }
}
