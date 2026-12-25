use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use anyhow::Result;
use image::DynamicImage;

use crate::encode::encode_pdf_jpeg;
use crate::svg_pdf::{to_unicode_cmap, FontRes, ImageColorSpace, ShadingRes, VectorPage};
use crate::Config;
use crate::util::{fmt_num, fmt_num3, fmt_num6};

const SRGB_CALRGB: &str = "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] /Matrix [0.4124 0.2126 0.0193 0.3576 0.7152 0.1192 0.1805 0.0722 0.9505] >>]";

// Group contiguous CIDs, leaving unused gaps at the default width.
fn cid_widths(widths: &BTreeMap<u16, u32>) -> String {
    use std::fmt::Write as _;
    let mut result = String::from("[");
    let mut next = None;
    for (&cid, &width) in widths {
        if next != Some(cid) {
            if result.len() > 1 {
                result.push_str("] ");
            }
            write!(result, "{cid} [").unwrap();
        } else {
            result.push(' ');
        }
        write!(result, "{width}").unwrap();
        next = cid.checked_add(1);
    }
    if result.len() > 1 {
        result.push(']');
    }
    result.push(']');
    result
}

fn document_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:032x}", nanos ^ fastrand::u128(..))
}

pub(crate) enum PdfPage {
    Raster {
        width: u32,
        height: u32,
        page_w: f64,
        page_h: f64,
        gray: bool,
        dct: bool,
        icc: Option<Vec<u8>>,
        data: Vec<u8>,
    },
    Vector(VectorPage),
}

const PT_PER_CM: f64 = 72.0 / 2.54;

fn page_points(config: &Config, w_px: u32, h_px: u32) -> (f64, f64) {
    let w = w_px.max(1) as f64;
    let h = h_px.max(1) as f64;
    match (config.print_w_cm, config.print_h_cm) {
        (Some(cw), Some(ch)) => (cw * PT_PER_CM, ch * PT_PER_CM),
        (Some(cw), None) => {
            let pw = cw * PT_PER_CM;
            (pw, pw * h / w)
        }
        (None, Some(ch)) => {
            let ph = ch * PT_PER_CM;
            (ph * w / h, ph)
        }
        (None, None) => (w, h),
    }
}

fn scale_pattern_matrix(m: [f32; 6], sx: f64, sy: f64) -> [f32; 6] {
    if (sx - 1.0).abs() < 1e-12 && (sy - 1.0).abs() < 1e-12 {
        return m;
    }
    [
        (m[0] as f64 * sx) as f32,
        (m[1] as f64 * sy) as f32,
        (m[2] as f64 * sx) as f32,
        (m[3] as f64 * sy) as f32,
        (m[4] as f64 * sx) as f32,
        (m[5] as f64 * sy) as f32,
    ]
}

impl PdfPage {
    pub(crate) fn apply_print_page(&mut self, config: &Config) {
        let (w, h) = match self {
            PdfPage::Raster { width, height, .. } => (*width, *height),
            PdfPage::Vector(vp) => (vp.width, vp.height),
        };
        let (page_w, page_h) = page_points(config, w, h);
        match self {
            PdfPage::Raster { page_w: pw, page_h: ph, .. } => {
                *pw = page_w;
                *ph = page_h;
            }
            PdfPage::Vector(vp) => {
                vp.page_w = page_w;
                vp.page_h = page_h;
            }
        }
    }
}

impl PdfPage {
    pub(crate) fn size_hint(&self) -> usize {
        match self {
            PdfPage::Raster { data, icc, .. } => data.len().saturating_add(icc.as_ref().map_or(0, Vec::len)),
            PdfPage::Vector(vp) => {
                let mut n = vp.content.len();
                for group in &vp.groups {
                    n = n.saturating_add(group.len());
                }
                for img in &vp.images {
                    n = n.saturating_add(img.data.len());
                    if let Some(smask) = &img.smask {
                        n = n.saturating_add(smask.len());
                    }
                    if let Some(icc) = &img.icc {
                        n = n.saturating_add(icc.len());
                    }
                }
                n
            }
        }
    }
}

pub(crate) fn raster_profile(icc: &[u8], gray: bool) -> Option<&[u8]> {
    if !(132..=crate::svg_pdf::ICC_LIMIT).contains(&icc.len())
        || !matches!(icc[8], 2 | 4)
        || !matches!(&icc[12..16], b"mntr" | b"prtr" | b"scnr" | b"spac")
        || !matches!(&icc[20..24], b"XYZ " | b"Lab ")
        || !matches!((crate::svg_pdf::icc_color_space(icc)?, gray),
            (ImageColorSpace::Gray, true) | (ImageColorSpace::Rgb, false))
    {
        return None;
    }
    let field = |i: usize| u32::from_be_bytes(icc[i..i+4].try_into().unwrap()) as usize;
    let count = field(128);
    if field(0) != icc.len() || count == 0 || count > (icc.len() - 132) / 12 {
        return None;
    }
    let end = 132 + count * 12;
    for tag in (132..end).step_by(12) {
        let start = field(tag + 4);
        let len = field(tag + 8);
        if start < end || len < 8 || start.checked_add(len)? > icc.len() {
            return None;
        }
    }
    Some(icc)
}

pub(crate) fn make_page(img: &DynamicImage, config: &Config, icc: Option<&[u8]>) -> Result<PdfPage> {
    let owned;
    let img: &DynamicImage = if img.color().has_alpha() {
        let rgb = match config.bg_color.as_deref() {
            Some(text) => crate::bgcolor::parse_color(text)?.unwrap_or(crate::bgcolor::WHITE),
            None => crate::bgcolor::WHITE,
        };
        owned = crate::bgcolor::flatten_to_color(img, rgb);
        &owned
    } else {
        img
    };
    let (w, h) = (img.width(), img.height());
    let (page_w, page_h) = page_points(config, w, h);
    let gray = img.as_luma8().is_some();
    let icc = icc.and_then(|p| raster_profile(p, gray)).map(<[u8]>::to_vec);
    if config.lossless {
        let raw: Vec<u8> = if let Some(g) = img.as_luma8() {
            g.as_raw().to_vec()
        } else {
            img.to_rgb8().into_raw()
        };
        let data = crate::util::deflate_zlib(&raw, 6);
        Ok(PdfPage::Raster { width: w, height: h, page_w, page_h, gray, dct: false, icc, data })
    } else {
        let data = encode_pdf_jpeg(img, config.quality, config.baseline)?;
        Ok(PdfPage::Raster { width: w, height: h, page_w, page_h, gray, dct: true, icc, data })
    }
}

pub(crate) fn page_pdf(page: PdfPage) -> Result<Vec<u8>> {
    let mut sink = PdfSink::new(Vec::new())?;
    sink.write_page(&page, 0)?;
    sink.finish(1)?;
    Ok(sink.into_inner())
}

pub(crate) fn single_page_pdf(img: &DynamicImage, config: &Config, icc: Option<&[u8]>) -> Result<Vec<u8>> {
    page_pdf(make_page(img, config, icc)?)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct WrittenPage {
    pub(crate) bytes_written: u64,
    pub(crate) raster_stream: Option<(u64, usize)>,
    pub(crate) icc_stream: Option<(u64, usize)>,
}

pub(crate) struct PdfSink<W: Write> {
    w: W,
    pos: u64,
    offsets: BTreeMap<u32, u64>,
    next_id: u32,
    page_ids: Vec<u32>,
    needs_v17: bool,
    last_profile: Option<(Vec<u8>, u32, u64)>,
}

impl<W: Write> PdfSink<W> {
    pub(crate) fn new(mut w: W) -> Result<Self> {
        let header = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n";
        w.write_all(header)?;
        Ok(Self {
            w,
            pos: header.len() as u64,
            offsets: BTreeMap::new(),
            next_id: 3,
            page_ids: Vec::new(),
            needs_v17: false,
            last_profile: None,
        })
    }

    fn raw(&mut self, s: &str) -> Result<()> {
        self.w.write_all(s.as_bytes())?;
        self.pos += s.len() as u64;
        Ok(())
    }

    fn bytes(&mut self, b: &[u8]) -> Result<()> {
        self.w.write_all(b)?;
        self.pos += b.len() as u64;
        Ok(())
    }

    fn begin_obj(&mut self, id: u32) -> Result<()> {
        self.offsets.insert(id, self.pos);
        self.raw(&format!("{} 0 obj\n", id))
    }

    fn end_obj(&mut self) -> Result<()> {
        self.raw("endobj\n")
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn write_profile(&mut self, id: u32, data: &[u8], channels: u8, alternate: &str) -> Result<u64> {
        self.needs_v17 |= data.get(8) == Some(&4);
        self.begin_obj(id)?;
        self.raw(&format!(
            "<< /N {channels} /Alternate {alternate} /Length {} >>\nstream\n",
            data.len()
        ))?;
        let offset = self.pos;
        self.bytes(data)?;
        self.raw("\nendstream\n")?;
        self.end_obj()?;
        Ok(offset)
    }

    fn raster_profile_ref(&mut self, profile: &[u8], gray: bool) -> Result<(u32, u64)> {
        if let Some((bytes, id, offset)) = &self.last_profile {
            if bytes == profile {
                return Ok((*id, *offset));
            }
        }
        let id = self.alloc_id();
        let (channels, alternate) = if gray { (1, "/DeviceGray") } else { (3, "/DeviceRGB") };
        let offset = self.write_profile(id, profile, channels, alternate)?;
        if profile.len() <= 65536 {
            self.last_profile = Some((profile.to_vec(), id, offset));
        }
        Ok((id, offset))
    }

    pub(crate) fn write_page(&mut self, page: &PdfPage, _index: usize) -> Result<WrittenPage> {
        let start_pos = self.pos;
        let mut icc_stream = None;
        let raster_stream = match page {
            PdfPage::Raster { width, height, page_w, page_h, gray, dct, icc, data } => {
                let profile = if let Some(bytes) = icc {
                    let (id, offset) = self.raster_profile_ref(bytes, *gray)?;
                    icc_stream = Some((offset, bytes.len()));
                    Some(format!("[/ICCBased {id} 0 R]"))
                } else {
                    None
                };
                let space = profile.as_deref().unwrap_or(if *gray { "/DeviceGray" } else { SRGB_CALRGB });
                self.write_raster_page(*width, *height, *page_w, *page_h, space, *dct, data)?
            }
            PdfPage::Vector(vp) => {
                self.write_vector_page(vp)?;
                None
            }
        };
        Ok(WrittenPage {
            bytes_written: self.pos.saturating_sub(start_pos),
            raster_stream,
            icc_stream,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn write_raster_page(
        &mut self,
        width: u32,
        height: u32,
        page_w: f64,
        page_h: f64,
        cs: &str,
        dct: bool,
        data: &[u8],
    ) -> Result<Option<(u64, usize)>> {
        let page_w = fmt_num3(page_w);
        let page_h = fmt_num3(page_h);
        let page_id = self.alloc_id();
        self.page_ids.push(page_id);
        let content_id = self.alloc_id();
        let image_id = self.alloc_id();

        let filter = if dct { "/DCTDecode" } else { "/FlateDecode" };

        self.begin_obj(page_id)?;
        self.raw(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /XObject << /Im {} 0 R >> >> /Contents {} 0 R >>\n",
            page_w, page_h, image_id, content_id
        ))?;
        self.end_obj()?;

        let content = format!("q\n{} 0 0 {} 0 0 cm\n/Im Do\nQ\n", page_w, page_h);
        let content_data = crate::util::deflate_zlib(content.as_bytes(), 6);
        self.begin_obj(content_id)?;
        self.raw(&format!("<< /Filter /FlateDecode /Length {} >>\nstream\n", content_data.len()))?;
        self.bytes(&content_data)?;
        self.raw("\nendstream\n")?;
        self.end_obj()?;

        self.begin_obj(image_id)?;
        self.raw(&format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {} /BitsPerComponent 8 /Filter {} /Length {} >>\nstream\n",
            width, height, cs, filter, data.len()
        ))?;
        let stream_offset = self.pos;
        self.bytes(data)?;
        self.raw("\nendstream\n")?;
        self.end_obj()?;
        Ok(Some((stream_offset, data.len())))
    }

    fn write_vector_page(&mut self, vp: &VectorPage) -> Result<()> {
        let sx = vp.page_w / vp.width.max(1) as f64;
        let sy = vp.page_h / f64::from(vp.content_height);
        let mut gs_refs: Vec<(String, u32)> = Vec::new();
        for (name, fa, sa) in &vp.ext_gs {
            let id = self.alloc_id();
            gs_refs.push((name.clone(), id));
            let mut dict = String::from("<< /Type /ExtGState");
            if *fa < 0.999 {
                dict.push_str(&format!(" /ca {}", fmt_num(*fa)));
            }
            if *sa < 0.999 {
                dict.push_str(&format!(" /CA {}", fmt_num(*sa)));
            }
            dict.push_str(" >>\n");
            self.begin_obj(id)?;
            self.raw(&dict)?;
            self.end_obj()?;
        }

        let mut sh_refs: Vec<(String, u32)> = Vec::new();
        for sh in &vp.shadings {
            let sh_id = self.write_shading(sh)?;
            sh_refs.push((sh.name.clone(), sh_id));
        }

        let mut pat_refs: Vec<(String, u32)> = Vec::new();
        for pat in &vp.patterns {
            let sh_obj_id = sh_refs
                .iter()
                .find(|(n, _)| n == &pat.shading)
                .map(|(_, i)| *i)
                .ok_or_else(|| anyhow::anyhow!("shading '{}' not found", pat.shading))?;
            let shading = vp.shadings.iter().find(|s| s.name == pat.shading).unwrap();
            // A Form's default user space already includes the CTM at Do.
            let m = if pat.in_form { shading.matrix } else {
                scale_pattern_matrix(shading.matrix, sx, sy)
            };

            let id = self.alloc_id();
            pat_refs.push((pat.name.clone(), id));
            self.begin_obj(id)?;
            self.raw(&format!(
                "<< /Type /Pattern /PatternType 2 /Matrix [{} {} {} {} {} {}] /Shading {} 0 R >>\n",
                fmt_num(m[0]), fmt_num(m[1]), fmt_num(m[2]), fmt_num(m[3]), fmt_num(m[4]), fmt_num(m[5]), sh_obj_id
            ))?;
            self.end_obj()?;
        }

        let mut img_refs: Vec<(String, u32)> = Vec::new();
        for img in &vp.images {
            let smask_opt_id = if img.smask.is_some() {
                Some(self.alloc_id())
            } else {
                None
            };
            let id = self.alloc_id();
            img_refs.push((img.name.clone(), id));

            let device_cs = match img.colorspace {
                ImageColorSpace::Gray => "/DeviceGray",
                ImageColorSpace::Rgb => "/DeviceRGB",
                ImageColorSpace::Cmyk => "/DeviceCMYK",
            };
            let filter = if img.dct { "/DCTDecode" } else { "/FlateDecode" };
            let icc_opt_id = if img.icc.is_some() {
                Some(self.alloc_id())
            } else {
                None
            };
            let cs = match (icc_opt_id, img.colorspace) {
                (Some(icc_id), _) => format!("[/ICCBased {} 0 R]", icc_id),
                (None, ImageColorSpace::Rgb) => SRGB_CALRGB.to_string(),
                (None, ImageColorSpace::Gray) => "/DeviceGray".to_string(),
                (None, ImageColorSpace::Cmyk) => "/DeviceCMYK".to_string(),
            };

            if let (Some(smask_data), Some(smask_id)) = (&img.smask, smask_opt_id) {
                self.begin_obj(smask_id)?;
                self.raw(&format!(
                    "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
                    img.width, img.height, smask_data.len()
                ))?;
                self.bytes(smask_data)?;
                self.raw("\nendstream\n")?;
                self.end_obj()?;
            }

            if let (Some(icc_data), Some(icc_id)) = (&img.icc, icc_opt_id) {
                let n = match img.colorspace {
                    ImageColorSpace::Gray => 1,
                    ImageColorSpace::Rgb => 3,
                    ImageColorSpace::Cmyk => 4,
                };
                self.write_profile(icc_id, icc_data, n, device_cs)?;
            }

            let mut dict = format!(
                "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {} ",
                img.width, img.height, cs
            );
            if let ImageColorSpace::Cmyk = img.colorspace {
                dict.push_str(if img.cmyk_inverted {
                    "/Decode [1 0 1 0 1 0 1 0] "
                } else {
                    "/Decode [0 1 0 1 0 1 0 1] "
                });
            }
            dict.push_str(&format!("/BitsPerComponent 8 /Filter {} /Length {}", filter, img.data.len()));
            if let Some(smask_id) = smask_opt_id {
                dict.push_str(&format!(" /SMask {} 0 R", smask_id));
            }
            dict.push_str(" >>\nstream\n");

            self.begin_obj(id)?;
            self.raw(&dict)?;
            self.bytes(&img.data)?;
            self.raw("\nendstream\n")?;
            self.end_obj()?;
        }

        let mut font_refs: Vec<(String, u32)> = Vec::new();
        for font in &vp.fonts {
            let id = self.write_text_font(font)?;
            font_refs.push((font.name.clone(), id));
        }

        let group_resources = if vp.groups.is_empty() { None } else { Some(self.alloc_id()) };
        if let Some(res) = group_resources {
            for (i, content) in vp.groups.iter().enumerate() {
                let id = self.alloc_id();
                img_refs.push((format!("Grp{i}"), id));
                let data = crate::util::deflate_zlib(content.as_bytes(), 6);
                self.begin_obj(id)?;
                self.raw(&format!(
                    "<< /Type /XObject /Subtype /Form /BBox [0 0 {} {}] /Resources {res} 0 R /Group << /S /Transparency /I true /K false >> /Filter /FlateDecode /Length {} >>\nstream\n",
                    vp.width, fmt_num6(vp.content_height.into()), data.len()
                ))?;
                self.bytes(&data)?;
                self.raw("\nendstream\n")?;
                self.end_obj()?;
            }
        }
        let mut resources = String::from("<< ");
        if !gs_refs.is_empty() {
            resources.push_str("/ExtGState <<");
            for (name, id) in &gs_refs {
                resources.push_str(&format!(" /{} {} 0 R", name, id));
            }
            resources.push_str(" >> ");
        }
        if !sh_refs.is_empty() {
            resources.push_str("/Shading <<");
            for (name, id) in &sh_refs {
                resources.push_str(&format!(" /{} {} 0 R", name, id));
            }
            resources.push_str(" >> ");
        }
        if !pat_refs.is_empty() {
            resources.push_str("/Pattern <<");
            for (name, id) in &pat_refs {
                resources.push_str(&format!(" /{} {} 0 R", name, id));
            }
            resources.push_str(" >> ");
        }
        if !img_refs.is_empty() {
            resources.push_str("/XObject <<");
            for (name, id) in &img_refs {
                resources.push_str(&format!(" /{} {} 0 R", name, id));
            }
            resources.push_str(" >> ");
        }
        if !font_refs.is_empty() {
            resources.push_str("/Font <<");
            for (name, id) in &font_refs {
                resources.push_str(&format!(" /{} {} 0 R", name, id));
            }
            resources.push_str(" >> ");
        }
        resources.push_str("/ColorSpace << /Cs1 ");
        resources.push_str(SRGB_CALRGB);
        resources.push_str(" >> ");
        resources.push_str(">>");
        if let Some(res) = group_resources {
            self.begin_obj(res)?;
            self.raw(&resources)?;
            self.raw("\n")?;
            self.end_obj()?;
            resources = format!("{res} 0 R");
        }

        let page_id = self.alloc_id();
        self.page_ids.push(page_id);
        let content_id = self.alloc_id();

        let page_w = fmt_num3(vp.page_w);
        let page_h = fmt_num3(vp.page_h);
        self.begin_obj(page_id)?;
        self.raw(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources {} /Contents {} 0 R >>\n",
            page_w, page_h, resources, content_id
        ))?;
        self.end_obj()?;

        let scaled;
        let content: &[u8] = if (vp.page_w - vp.width as f64).abs() < 1e-9
            && (vp.page_h - vp.height as f64).abs() < 1e-9
        {
            &vp.content
        } else {
            let sx = fmt_num6(vp.page_w / vp.width.max(1) as f64);
            let sy = fmt_num6(vp.page_h / vp.height.max(1) as f64);
            let mut out = Vec::with_capacity(vp.content.len() + 64);
            out.extend_from_slice(format!("q\n{} 0 0 {} 0 0 cm\n", sx, sy).as_bytes());
            out.extend_from_slice(&vp.content);
            out.extend_from_slice(b"\nQ\n");
            scaled = out;
            &scaled
        };
        let content_data = crate::util::deflate_zlib(content, 6);
        self.begin_obj(content_id)?;
        self.raw(&format!("<< /Filter /FlateDecode /Length {} >>\nstream\n", content_data.len()))?;
        self.bytes(&content_data)?;
        self.raw("\nendstream\n")?;
        self.end_obj()
    }

    fn write_text_font(&mut self, font: &FontRes) -> Result<u32> {
        let to_unicode_id = self.alloc_id();
        let fontfile_id = self.alloc_id();
        let desc_id = self.alloc_id();
        let cidfont_id = self.alloc_id();
        let type0_id = self.alloc_id();
        // Resource names restart on each page. Object numbers are document-wide.
        let mut number = type0_id;
        let mut prefix = [b'A'; 6];
        for letter in prefix.iter_mut().rev() {
            *letter += (number % 26) as u8;
            number /= 26;
        }
        anyhow::ensure!(number == 0, "PDF subset name space exhausted");
        let base = format!("{}+SeaMaestro{}", std::str::from_utf8(&prefix)?, font.name);

        let u1000 = 1000.0 / font.upem as f32;
        let b = font.bbox;
        let bbox = format!(
            "[{} {} {} {}]",
            fmt_num(b[0] as f32 * u1000),
            fmt_num(b[1] as f32 * u1000),
            fmt_num(b[2] as f32 * u1000),
            fmt_num(b[3] as f32 * u1000)
        );
        let ascent = font.ascent as f32 * u1000;
        let descent = font.descent as f32 * u1000;
        let cap_height = ascent * 0.7;

        let cmap = to_unicode_cmap(&font.to_unicode);

        self.begin_obj(to_unicode_id)?;
        self.raw(&format!("<< /Length {} >>\nstream\n", cmap.len()))?;
        self.bytes(&cmap)?;
        self.raw("\nendstream\n")?;
        self.end_obj()?;

        self.begin_obj(fontfile_id)?;
        if font.is_cff {
            self.raw(&format!(
                "<< /Length {} /Subtype /CIDFontType0C >>\nstream\n",
                font.subset.len()
            ))?;
        } else {
            self.raw(&format!(
                "<< /Length {} /Length1 {} >>\nstream\n",
                font.subset.len(),
                font.subset.len()
            ))?;
        }
        self.bytes(&font.subset)?;
        self.raw("\nendstream\n")?;
        self.end_obj()?;

        self.begin_obj(desc_id)?;
        if font.is_cff {
            self.raw(&format!(
                "<< /Type /FontDescriptor /FontName /{} /Flags 32 /FontBBox {} /ItalicAngle 0 /Ascent {} /Descent {} /CapHeight {} /StemV 80 /FontFile3 {} 0 R >>\n",
                base, bbox, fmt_num(ascent), fmt_num(descent), fmt_num(cap_height), fontfile_id
            ))?;
        } else {
            self.raw(&format!(
                "<< /Type /FontDescriptor /FontName /{} /Flags 32 /FontBBox {} /ItalicAngle 0 /Ascent {} /Descent {} /CapHeight {} /StemV 80 /FontFile2 {} 0 R >>\n",
                base, bbox, fmt_num(ascent), fmt_num(descent), fmt_num(cap_height), fontfile_id
            ))?;
        }
        self.end_obj()?;

        let widths = cid_widths(&font.widths);
        self.begin_obj(cidfont_id)?;
        if font.is_cff {
            self.raw(&format!(
                "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /{} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {} 0 R /DW 1000 /W {widths} >>\n",
                base, desc_id
            ))?;
        } else {
            self.raw(&format!(
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {} 0 R /DW 1000 /W {widths} /CIDToGIDMap /Identity >>\n",
                base, desc_id
            ))?;
        }
        self.end_obj()?;

        self.begin_obj(type0_id)?;
        self.raw(&format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{} /Encoding /Identity-H /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >>\n",
            base, cidfont_id, to_unicode_id
        ))?;
        self.end_obj()?;

        Ok(type0_id)
    }

    fn function2_dict(c0: [f32; 3], c1: [f32; 3]) -> String {
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [{} {} {}] /C1 [{} {} {}] /N 1 >>\n", fmt_num(c0[0]), fmt_num(c0[1]), fmt_num(c0[2]), fmt_num(c1[0]), fmt_num(c1[1]), fmt_num(c1[2]))
    }

    fn write_shading(&mut self, sh: &ShadingRes) -> Result<u32> {
        let n = sh.stops.len();

        let func_ref = if n == 2 {
            let func_id = self.alloc_id();
            let (_, c0) = sh.stops[0];
            let (_, c1) = sh.stops[1];
            self.begin_obj(func_id)?;
            self.raw(&Self::function2_dict(c0, c1))?;
            self.end_obj()?;
            format!("{} 0 R", func_id)
        } else {
            let mut sub_refs: Vec<String> = Vec::with_capacity(n - 1);
            let mut bounds = Vec::new();
            for pair in sh.stops.windows(2) {
                let (left, c0) = pair[0];
                let (right, c1) = pair[1];
                anyhow::ensure!(left <= right, "Unordered gradient stops");
                // Drop empty intervals at PDF precision, retaining the different
                // colours on either side of a hard stop.
                let start = fmt_num(left);
                if start == fmt_num(right) {
                    continue;
                }
                if !sub_refs.is_empty() {
                    bounds.push(start);
                }
                let sub_id = self.alloc_id();
                self.begin_obj(sub_id)?;
                self.raw(&Self::function2_dict(c0, c1))?;
                self.end_obj()?;
                sub_refs.push(format!("{} 0 R", sub_id));
            }

            anyhow::ensure!(!sub_refs.is_empty(), "Empty gradient domain");
            let encode = vec!["0 1"; sub_refs.len()];

            let stitch_id = self.alloc_id();
            self.begin_obj(stitch_id)?;
            self.raw(&format!(
                "<< /FunctionType 3 /Domain [0 1] /Functions [{}] /Bounds [{}] /Encode [{}] >>\n",
                sub_refs.join(" "),
                bounds.join(" "),
                encode.join(" ")
            ))?;
            self.end_obj()?;
            format!("{} 0 R", stitch_id)
        };

        let c = sh.coords;
        let coords_str = if sh.kind == 2 {
            format!("{} {} {} {}", fmt_num(c[0]), fmt_num(c[1]), fmt_num(c[2]), fmt_num(c[3]))
        } else {
            format!("{} {} {} {} {} {}", fmt_num(c[0]), fmt_num(c[1]), fmt_num(c[2]), fmt_num(c[3]), fmt_num(c[4]), fmt_num(c[5]))
        };

        let sh_id = self.alloc_id();
        self.begin_obj(sh_id)?;
        self.raw(&format!(
            "<< /ShadingType {} /ColorSpace {} /Coords [{}] /Function {} /Extend [true true] >>\n",
            sh.kind, SRGB_CALRGB, coords_str, func_ref
        ))?;
        self.end_obj()?;

        Ok(sh_id)
    }

    pub(crate) fn finish(&mut self, _page_count: usize) -> Result<u64> {
        self.begin_obj(1)?;
        let version = if self.needs_v17 { " /Version /1.7" } else { "" };
        self.raw(&format!("<< /Type /Catalog /Pages 2 0 R{version} >>\n"))?;
        self.end_obj()?;
        let kids: Vec<String> = self.page_ids.iter().map(|id| format!("{} 0 R", id)).collect();
        self.begin_obj(2)?;
        self.raw(&format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>\n",
            kids.join(" "),
            self.page_ids.len()
        ))?;
        self.end_obj()?;

        let max_id = self.next_id - 1;
        let xref_start = self.pos;
        self.raw(&format!("xref\n0 {}\n", max_id + 1))?;
        self.raw("0000000000 65535 f\r\n")?;
        for id in 1..=max_id {
            let off = self.offsets.get(&id).copied().unwrap_or(0);
            self.raw(&format!("{:010} 00000 n\r\n", off))?;
        }
        let id = document_id();
        self.raw(&format!(
            "trailer\n<< /Size {} /Root 1 0 R /ID [<{}> <{}>] >>\nstartxref\n{}\n%%EOF\n",
            max_id + 1,
            id,
            id,
            xref_start
        ))?;
        self.w.flush()?;
        Ok(self.pos)
    }

    pub(crate) fn into_inner(self) -> W {
        self.w
    }
}

impl PdfSink<BufWriter<File>> {
    #[allow(dead_code)]
    pub(crate) fn create(path: &Path) -> Result<Self> {
        let f = File::create(path)?;
        Self::new(BufWriter::new(f))
    }

    pub(crate) fn create_exclusive(path: &Path) -> Result<Self> {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        Self::new(BufWriter::new(f))
    }

    pub(crate) fn from_file(file: File) -> Result<Self> {
        Self::new(BufWriter::new(file))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn embedded_widths_use_subset_cids_and_preserve_gaps() {
        let widths = std::collections::BTreeMap::from([(1, 278), (2, 0), (5, 556)]);
        assert_eq!(super::cid_widths(&widths), "[1 [278 0] 5 [556]]");
        assert_eq!(super::cid_widths(&Default::default()), "[]");
    }

    use super::{page_pdf, page_points, scale_pattern_matrix, single_page_pdf, PdfPage};
    use crate::config_default;

    #[test]
    fn audit4_stitching_omits_empty_intervals_but_keeps_both_colours() {
        let red = [1., 0., 0.];
        let blue = [0., 0., 1.];
        let mut bytes = Vec::new();
        let mut pdf = super::PdfSink::new(&mut bytes).unwrap();
        pdf.write_shading(&super::ShadingRes {
            name: "Sh0".into(), kind: 2, coords: [0.; 6], matrix: [0.; 6],
            stops: vec![(0., blue), (1e-10, red), (0.5, red), (0.5, blue), (1., blue), (1., red)],
        }).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Bounds [0.5]"));
        assert_eq!(text.matches("/FunctionType 2").count(), 2);
        assert!(text.contains("/C0 [1 0 0] /C1 [1 0 0]"));
        assert!(text.contains("/C0 [0 0 1] /C1 [0 0 1]"));
    }

    fn cfg(w: Option<f64>, h: Option<f64>) -> crate::Config {
        let mut c = config_default();
        c.print_w_cm = w;
        c.print_h_cm = h;
        c
    }

    fn tiny_image() -> image::DynamicImage {
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 4, image::Rgb([10, 20, 30])))
    }

    fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    fn inflated_streams(pdf: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        let mut pos = 0;
        while let Some(start) = find(&pdf[pos..], b"stream\n") {
            let s = pos + start + b"stream\n".len();
            let Some(end) = find(&pdf[s..], b"\nendstream") else {
                break;
            };
            if let Ok(data) = crate::util::inflate_zlib(&pdf[s..s + end]) {
                out.push(String::from_utf8_lossy(&data).into_owned());
            }
            pos = s + end + b"\nendstream".len();
        }
        out
    }

    #[test]
    fn pattern_matrix_follows_the_page_scale() {
        let m = [1.0, 0.0, 0.0, 1.0, 100.0, 50.0];
        assert_eq!(
            scale_pattern_matrix(m, 0.25, 0.5),
            [0.25, 0.0, 0.0, 0.5, 25.0, 25.0]
        );
    }

    #[test]
    fn vector_pdf_scales_patterns_and_content() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#ff0000"/><stop offset="1" stop-color="#0000ff"/></linearGradient></defs><rect width="100" height="50" fill="url(#g)"/></svg>"##;
        let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default(), &resvg::usvg::Resolvers::default())
            .expect("svg");
        let vp = crate::svg_pdf::build_vector_page(&tree, 2362, 1181, false).expect("vector");
        let c = cfg(Some(20.0), Some(10.0));
        let mut page = PdfPage::Vector(vp);
        page.apply_print_page(&c);
        let pdf = page_pdf(page).expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/MediaBox [0 0 566.929 283.465]"), "{text}");
        assert!(text.contains("/Pattern"), "{text}");
        assert!(text.contains("/Matrix [566.929"), "{text}");
        let streams = inflated_streams(&pdf);
        assert!(
            streams.iter().any(|s| s.starts_with("q\n") && s.contains(" cm")),
            "{streams:?}"
        );
    }

    #[test]
    fn page_points_uses_the_exact_size_the_user_asked_for() {
        let c = cfg(Some(20.0), Some(10.0));
        let (w, h) = page_points(&c, 2362, 1181);
        assert!((w - 566.929).abs() < 0.001, "{w}");
        assert!((h - 283.465).abs() < 0.001, "{h}");
    }

    #[test]
    fn page_points_follows_the_image_ratio_for_a_single_side() {
        let c = cfg(Some(20.0), None);
        let (w, h) = page_points(&c, 1000, 500);
        assert!((w - 566.929).abs() < 0.001, "{w}");
        assert!((h - 283.465).abs() < 0.001, "{h}");
    }

    #[test]
    fn page_points_keeps_pixels_as_points_without_a_print_size() {
        let c = cfg(None, None);
        assert_eq!(page_points(&c, 800, 600), (800.0, 600.0));
    }

    #[test]
    fn raster_pdf_page_and_image_matrix_use_points() {
        let c = cfg(Some(20.0), Some(10.0));
        let pdf = single_page_pdf(&tiny_image(), &c, None).expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/MediaBox [0 0 566.929 283.465]"), "{text}");
        let streams = inflated_streams(&pdf);
        assert!(
            streams.iter().any(|s| s.contains("566.929 0 0 283.465 0 0 cm")),
            "{streams:?}"
        );
        assert!(text.contains("/Width 4 /Height 4"), "the image itself must stay 4x4");
    }

    #[test]
    fn plain_pdf_keeps_the_old_pixel_page() {
        let c = cfg(None, None);
        let pdf = single_page_pdf(&tiny_image(), &c, None).expect("pdf");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/MediaBox [0 0 4 4]"), "{text}");
        let streams = inflated_streams(&pdf);
        assert!(
            streams.iter().any(|s| s.contains("4 0 0 4 0 0 cm")),
            "{streams:?}"
        );
    }

    #[test]
    fn raster_profile_survives_page_reuse_and_rejects_bad_tags() {
        let mut icc = [0u8; 164];
        icc[0..4].copy_from_slice(&164u32.to_be_bytes());
        icc[8] = 4;
        icc[12..24].copy_from_slice(b"mntrRGB XYZ ");
        icc[36..40].copy_from_slice(b"acsp");
        icc[128..132].copy_from_slice(&1u32.to_be_bytes());
        icc[132..136].copy_from_slice(b"wtpt");
        icc[136..140].copy_from_slice(&144u32.to_be_bytes());
        icc[140..144].copy_from_slice(&20u32.to_be_bytes());
        icc[144..148].copy_from_slice(b"XYZ ");
        assert!(super::raster_profile(&icc, true).is_none());
        let mut cmyk_icc = icc;
        cmyk_icc[16..20].copy_from_slice(b"CMYK");
        assert!(super::raster_profile(&cmyk_icc, false).is_none());
        assert!(super::raster_profile(&cmyk_icc, true).is_none());
        let mut c = cfg(None, None);
        for lossless in [true, false] {
            c.lossless = lossless;
            let page = super::make_page(&tiny_image(), &c, Some(&icc)).unwrap();
            let mut sink = super::PdfSink::new(Vec::new()).unwrap();
            let a = sink.write_page(&page, 0).unwrap();
            let b = sink.write_page(&page, 1).unwrap();
            sink.finish(2).unwrap();
            let data = sink.into_inner();
            assert_eq!(a.icc_stream, b.icc_stream);
            let (pos, len) = a.icc_stream.unwrap();
            assert_eq!(&data[pos as usize..pos as usize + len], &icc);
            assert!(find(&data, b"/Version /1.7").is_some());
            assert_eq!(data.windows(9).filter(|v| *v == b"/ICCBased").count(), 2);
            assert_ne!(a.raster_stream, b.raster_stream);
        }
        for (start, value) in [(0, 0u32), (128, u32::MAX), (136, 12), (140, 21)] {
            let mut broken = icc;
            broken[start..start+4].copy_from_slice(&value.to_be_bytes());
            assert!(super::raster_profile(&broken, false).is_none());
        }
    }

    #[test]
    fn write_page_reports_exact_raster_stream_offset_and_vector_bytes() {
        let payload = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x11, 0x22, 0x33, 0xFF, 0xD9];
        let raster = PdfPage::Raster {
            width: 8,
            height: 6,
            page_w: 8.0,
            page_h: 6.0,
            gray: false,
            dct: true,
            icc: None,
            data: payload.clone(),
        };
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#00aa00"/></svg>"##;
        let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default(), &resvg::usvg::Resolvers::default())
            .expect("svg");
        let vector = PdfPage::Vector(
            crate::svg_pdf::build_vector_page(&tree, 40, 20, false).expect("vector"),
        );

        let mut sink = super::PdfSink::new(Vec::new()).unwrap();
        let wp_r = sink.write_page(&raster, 0).unwrap();
        let wp_v = sink.write_page(&vector, 1).unwrap();
        let total = sink.finish(2).unwrap();
        let pdf = sink.into_inner();
        assert_eq!(pdf.len() as u64, total);

        let (off, len) = wp_r.raster_stream.expect("raster must report stream offset");
        assert_eq!(len, payload.len());
        assert_eq!(&pdf[off as usize..off as usize + len], payload.as_slice());
        assert!(wp_r.bytes_written > payload.len() as u64);

        assert!(wp_v.raster_stream.is_none(), "vector must return None for raster_stream");
        assert!(wp_v.bytes_written > 0);
        assert!(payload.len() as u64 + wp_v.bytes_written < total);
    }
}
