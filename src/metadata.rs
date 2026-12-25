use anyhow::Result;

use crate::util::{read16, read32};

fn frame_has_alpha(webp: &[u8], start: usize, end: usize) -> bool {
    let mut i = start;
    while i + 8 <= end {
        let name = &webp[i..i + 4];
        let size = u32::from_le_bytes([webp[i + 4], webp[i + 5], webp[i + 6], webp[i + 7]]) as usize;
        let s = i + 8;
        let e = match s.checked_add(size) {
            Some(v) => v,
            None => return false,
        };
        if e > end {
            return false;
        }
        if name == b"ALPH" {
            return true;
        }
        if name == b"VP8L" && size >= 5 && webp[s] == 0x2f {
            let v = u32::from_le_bytes([webp[s + 1], webp[s + 2], webp[s + 3], webp[s + 4]]);
            return (v >> 28) & 1 == 1;
        }
        i = e + (size & 1);
    }
    false
}

pub(crate) fn webp_embed_metadata(webp: Vec<u8>, icc: Option<&[u8]>, exif: Option<&[u8]>, w: u32, h: u32) -> Result<Vec<u8>> {
    let has_icc = icc.is_some_and(|p| !p.is_empty());
    let has_exif = exif.is_some_and(|e| !e.is_empty());
    if webp.len() < 12 || (!has_icc && !has_exif) {
        return Ok(webp);
    }
    let riff_size = u32::from_le_bytes([webp[4], webp[5], webp[6], webp[7]]) as usize;
    let end = 8usize.saturating_add(riff_size);
    if riff_size < 10 || end > webp.len() {
        return Ok(webp);
    }
    let has_vp8x = end >= 30
        && &webp[12..16] == b"VP8X"
        && u32::from_le_bytes([webp[16], webp[17], webp[18], webp[19]]) == 10;
    let has_alpha = frame_has_alpha(&webp, if has_vp8x { 30 } else { 12 }, end);
    let mut flags = if has_vp8x { webp[20] & !0x10 } else { 0u8 };
    if has_icc { flags |= 0x20; }
    if has_exif { flags |= 0x08; }
    if has_alpha { flags |= 0x10; }
    let mut iccp_chunk: Vec<u8> = Vec::new();
    if has_icc {
        let profile = icc.unwrap();
        iccp_chunk.extend_from_slice(b"ICCP");
        iccp_chunk.extend_from_slice(&(profile.len() as u32).to_le_bytes());
        iccp_chunk.extend_from_slice(profile);
        if profile.len() & 1 == 1 { iccp_chunk.push(0); }
    }
    let mut exif_chunk: Vec<u8> = Vec::new();
    if has_exif {
        let blob = exif.unwrap();
        exif_chunk.extend_from_slice(b"EXIF");
        exif_chunk.extend_from_slice(&(blob.len() as u32).to_le_bytes());
        exif_chunk.extend_from_slice(blob);
        if blob.len() & 1 == 1 { exif_chunk.push(0); }
    }
    let mut vp8x = Vec::with_capacity(18);
    vp8x.extend_from_slice(b"VP8X");
    vp8x.extend_from_slice(&10u32.to_le_bytes());
    vp8x.push(flags);
    vp8x.extend_from_slice(&[0, 0, 0]);
    let w1 = w.wrapping_sub(1) & 0xFFFFFF;
    vp8x.extend_from_slice(&[w1 as u8, (w1 >> 8) as u8, (w1 >> 16) as u8]);
    let h1 = h.wrapping_sub(1) & 0xFFFFFF;
    vp8x.extend_from_slice(&[h1 as u8, (h1 >> 8) as u8, (h1 >> 16) as u8]);
    let mut out = Vec::with_capacity(
        webp.len() + vp8x.len() + iccp_chunk.len() + exif_chunk.len(),
    );
    out.extend_from_slice(&webp[..12]);
    out.extend_from_slice(&vp8x);
    out.extend_from_slice(&iccp_chunk);
    if has_vp8x {
        out.extend_from_slice(&webp[30..end]);
    } else {
        out.extend_from_slice(&webp[12..end]);
    }
    if has_exif && (out.len() & 1 == 1) {
        out.push(0);
    }
    out.extend_from_slice(&exif_chunk);
    let new_size = (out.len() - 8) as u32;
    out[4..8].copy_from_slice(&new_size.to_le_bytes());
    Ok(out)
}

pub(crate) fn encode_tiff<C: tiff::encoder::colortype::ColorType>(
    width: u32,
    height: u32,
    pixels: &[C::Inner],
    icc: Option<&[u8]>,
    dpi: Option<u32>,
) -> Result<Vec<u8>>
where
    [C::Inner]: tiff::encoder::TiffValue,
{
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut encoder = tiff::encoder::TiffEncoder::new(&mut buf)?.with_compression(
            tiff::encoder::Compression::Deflate(tiff::encoder::DeflateLevel::Balanced),
        );
        let mut image = encoder.new_image::<C>(width, height)?;
        if let Some(profile) = icc.filter(|p| !p.is_empty()) {
            image.encoder().write_tag(tiff::tags::Tag::IccProfile, profile)?;
        }
        if C::BITS_PER_SAMPLE.len() == 4 {
            let alpha = [tiff::tags::ExtraSamples::UnassociatedAlpha];
            image.encoder().write_tag(tiff::tags::Tag::ExtraSamples, &alpha[..])?;
        }
        write_tiff_dpi(image.encoder(), dpi)?;
        image.write_data(pixels)?;
    }
    Ok(buf.into_inner())
}

fn write_tiff_dpi<W: std::io::Write + std::io::Seek, K: tiff::encoder::TiffKind>(
    encoder: &mut tiff::encoder::DirectoryEncoder<'_, W, K>,
    dpi: Option<u32>,
) -> Result<()> {
    if let Some(dpi) = dpi {
        let n = dpi.max(1);
        encoder.write_tag(tiff::tags::Tag::XResolution, tiff::encoder::Rational { n, d: 1 })?;
        encoder.write_tag(tiff::tags::Tag::YResolution, tiff::encoder::Rational { n, d: 1 })?;
        encoder.write_tag(tiff::tags::Tag::ResolutionUnit, tiff::tags::ResolutionUnit::Inch)?;
    }
    Ok(())
}

fn write16(b: &mut [u8], off: usize, v: u16, little: bool) {
    let a = if little { v.to_le_bytes() } else { v.to_be_bytes() };
    if let Some(dst) = b.get_mut(off..off + 2) {
        dst.copy_from_slice(&a);
    }
}

fn write32(b: &mut [u8], off: usize, v: u32, little: bool) {
    let a = if little { v.to_le_bytes() } else { v.to_be_bytes() };
    if let Some(dst) = b.get_mut(off..off + 4) {
        dst.copy_from_slice(&a);
    }
}

pub(crate) fn minimal_dpi_exif(dpi: u32) -> Vec<u8> {
    let dpi = dpi.max(1);
    let mut b = Vec::with_capacity(66);
    b.extend_from_slice(b"II\x2a\x00");
    b.extend_from_slice(&8u32.to_le_bytes());
    b.extend_from_slice(&3u16.to_le_bytes());
    b.extend_from_slice(&0x011Au16.to_le_bytes());
    b.extend_from_slice(&5u16.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&50u32.to_le_bytes());
    b.extend_from_slice(&0x011Bu16.to_le_bytes());
    b.extend_from_slice(&5u16.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&58u32.to_le_bytes());
    b.extend_from_slice(&0x0128u16.to_le_bytes());
    b.extend_from_slice(&3u16.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&[2, 0, 0, 0]);
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&dpi.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&dpi.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    b
}

fn append_missing_dpi(
    blob: Vec<u8>,
    ifd0: usize,
    n: usize,
    little: bool,
    dpi: u32,
) -> Option<Vec<u8>> {
    let next_off = ifd0.checked_add(2)?.checked_add(n.checked_mul(12)?)?;
    let next_ifd = read32(&blob, next_off, little)?;
    let dpi = dpi.max(1);
    let u16b = |v: u16| if little { v.to_le_bytes() } else { v.to_be_bytes() };
    let u32b = |v: u32| if little { v.to_le_bytes() } else { v.to_be_bytes() };
    let mut entries: Vec<(u16, [u8; 12])> = Vec::with_capacity(n + 3);
    let mut present = [false; 3];
    for i in 0..n {
        let e = ifd0 + 2 + i * 12;
        let tag = read16(&blob, e, little)?;
        let typ = read16(&blob, e + 2, little)?;
        let count = read32(&blob, e + 4, little)?;
        if tag == 0x011A || tag == 0x011B {
            let idx = if tag == 0x011A { 0 } else { 1 };
            if typ == 5 && count == 1 && !present[idx] {
                let off = read32(&blob, e + 8, little)? as usize;
                if off.checked_add(8).is_some_and(|end| end <= blob.len()) {
                    let mut entry = [0u8; 12];
                    entry.copy_from_slice(blob.get(e..e + 12)?);
                    entries.push((tag, entry));
                    present[idx] = true;
                }
            }
            continue;
        }
        if tag == 0x0128 {
            if (typ == 3 || typ == 4) && count == 1 && !present[2] {
                let mut entry = [0u8; 12];
                entry.copy_from_slice(blob.get(e..e + 12)?);
                entries.push((tag, entry));
                present[2] = true;
            }
            continue;
        }
        let mut entry = [0u8; 12];
        entry.copy_from_slice(blob.get(e..e + 12)?);
        entries.push((tag, entry));
    }
    if present.iter().all(|p| *p) {
        return Some(blob);
    }
    let mut out = blob;
    for tag in [0x011Au16, 0x011Bu16] {
        let idx = if tag == 0x011A { 0 } else { 1 };
        if present[idx] {
            continue;
        }
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
        let off = u32::try_from(out.len()).ok()?;
        out.extend_from_slice(&u32b(dpi));
        out.extend_from_slice(&u32b(1));
        let mut entry = [0u8; 12];
        entry[0..2].copy_from_slice(&u16b(tag));
        entry[2..4].copy_from_slice(&u16b(5));
        entry[4..8].copy_from_slice(&u32b(1));
        entry[8..12].copy_from_slice(&u32b(off));
        entries.push((tag, entry));
    }
    if !present[2] {
        let mut entry = [0u8; 12];
        entry[0..2].copy_from_slice(&u16b(0x0128));
        entry[2..4].copy_from_slice(&u16b(3));
        entry[4..8].copy_from_slice(&u32b(1));
        entry[8..10].copy_from_slice(&u16b(2));
        entries.push((0x0128, entry));
    }
    entries.sort_by_key(|(tag, _)| *tag);
    if !out.len().is_multiple_of(2) {
        out.push(0);
    }
    let new_ifd = u32::try_from(out.len()).ok()?;
    let entry_count = u16::try_from(entries.len()).ok()?;
    out.extend_from_slice(&u16b(entry_count));
    for (_, entry) in &entries {
        out.extend_from_slice(entry);
    }
    out.extend_from_slice(&u32b(next_ifd));
    write32(&mut out, 4, new_ifd, little);
    Some(out)
}

// A processed image cannot use the camera's preview. Keep offsets stable
// (notably MakerNote and GPS), retaining only data reachable from IFD0.
// Reject ambiguous overlapping metadata instead of exporting preview bytes.
fn strip_preview(blob: &mut Vec<u8>, root: usize, next: usize, le: bool) -> Option<()> {
    let preview = read32(blob, next, le)? as usize;
    if preview == 0 {
        return Some(());
    }
    let table_end = |off: usize| {
        let count = read16(blob, off, le)? as usize;
        let end = off.checked_add(2 + 12 * count)?;
        read32(blob, end, le)?;
        Some(end)
    };
    let end = table_end(preview)?;
    let mut jpeg = None;
    let mut length = None;
    for e in (preview + 2..end).step_by(12) {
        let dst = match read16(blob, e, le)? {
            0x0201 => &mut jpeg,
            0x0202 => &mut length,
            _ => continue,
        };
        if dst.is_some() || read16(blob, e + 2, le)? != 4 || read32(blob, e + 4, le)? != 1 {
            return None;
        }
        *dst = Some(read32(blob, e + 8, le)? as usize);
    }
    let pixels = match (jpeg, length) {
        (Some(start), Some(len)) => {
            let stop = start.checked_add(len)?;
            blob.get(start..stop)?;
            start..stop
        }
        (None, None) => 0..0, // Uncompressed strips are also unreachable below.
        _ => return None,
    };
    let mut keep = vec![0..8];
    let mut dirs = vec![(root, 0)];
    let mut seen = std::collections::BTreeSet::new();
    let mut links = std::collections::BTreeSet::new();
    while let Some((off, parent)) = dirs.pop() {
        if !seen.insert(off) {
            return None;
        }
        let last = table_end(off)?;
        keep.push(off..last + 4);
        for e in (off + 2..last).step_by(12) {
            let tag = read16(blob, e, le)?;
            let typ = read16(blob, e + 2, le)?;
            let count = read32(blob, e + 4, le)? as usize;
            let value = read32(blob, e + 8, le)? as usize;
            if matches!((parent, tag), (0, 0x8769 | 0x8825) | (0x8769, 0xA005)) {
                if typ != 4 || count != 1 || !links.insert(tag) {
                    return None;
                }
                if value != 0 {
                    dirs.push((value, tag));
                }
            }
            let unit = match typ {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 | 13 => 4,
                5 | 10 | 12 => 8,
                _ => return None,
            };
            let bytes = count.checked_mul(unit)?;
            if bytes > 4 {
                let stop = value.checked_add(bytes)?;
                blob.get(value..stop)?;
                keep.push(value..stop);
            }
        }
    }
    keep.sort_unstable_by_key(|r| r.start);
    let mut cursor = 0;
    for r in keep {
        if (r.start < end + 4 && preview < r.end) || (r.start < pixels.end && pixels.start < r.end) {
            return None;
        }
        if cursor < r.start {
            blob[cursor..r.start].fill(0);
        }
        cursor = cursor.max(r.end);
    }
    blob.truncate(cursor);
    write32(blob, next, 0, le);
    Some(())
}

pub(crate) fn normalize_exif(mut blob: Vec<u8>, w: u32, h: u32, dpi: Option<u32>) -> Option<Vec<u8>> {
    let little = match blob.get(..2) {
        Some(b) if b == b"II" => true,
        Some(b) if b == b"MM" => false,
        _ => return None,
    };
    let ifd0 = read32(&blob, 4, little)? as usize;
    if ifd0 == 0 {
        return None;
    }
    let n = read16(&blob, ifd0, little)? as usize;
    let entries_end = ifd0.checked_add(2)?.checked_add(n.checked_mul(12)?)?;
    if entries_end + 4 > blob.len() {
        return None;
    }
    strip_preview(&mut blob, ifd0, entries_end, little)?;
    let mut exif_ifd: Option<usize> = None;
    let mut found = [false; 3];
    for i in 0..n {
        let e = ifd0 + 2 + i * 12;
        let tag = read16(&blob, e, little)?;
        match tag {
            0x0112 => {
                if read16(&blob, e + 2, little)? != 3 || read32(&blob, e + 4, little)? != 1 {
                    return None;
                }
                write16(&mut blob, e + 8, 1, little);
            }
            0x011A | 0x011B => {
                if let Some(dpi) = dpi {
                    if read16(&blob, e + 2, little)? == 5 && read32(&blob, e + 4, little)? == 1 {
                        let off = read32(&blob, e + 8, little)? as usize;
                        if off.checked_add(8).is_some_and(|end| end <= blob.len()) {
                            write32(&mut blob, off, dpi, little);
                            write32(&mut blob, off + 4, 1, little);
                            found[if tag == 0x011A { 0 } else { 1 }] = true;
                        }
                    }
                }
            }
            0x0128 => {
                if dpi.is_some() {
                    let typ = read16(&blob, e + 2, little)?;
                    let count = read32(&blob, e + 4, little)?;
                    if count == 1 {
                        match typ {
                            3 => {
                                write16(&mut blob, e + 8, 2, little);
                                found[2] = true;
                            }
                            4 => {
                                write32(&mut blob, e + 8, 2, little);
                                found[2] = true;
                            }
                            _ => {}
                        }
                    }
                }
            }
            0x8769 => {
                if read16(&blob, e + 2, little)? == 4 && read32(&blob, e + 4, little)? == 1 {
                    let off = read32(&blob, e + 8, little)? as usize;
                    if off != 0 {
                        exif_ifd = Some(off);
                    }
                }
            }
            0xA002 | 0xA003 => {
                let v = if tag == 0xA002 { w } else { h };
                let typ = read16(&blob, e + 2, little)?;
                let count = read32(&blob, e + 4, little)?;
                match typ {
                    3 if count == 1 => write16(&mut blob, e + 8, v as u16, little),
                    4 if count == 1 => write32(&mut blob, e + 8, v, little),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if let Some(exif_dir) = exif_ifd {
        let n1 = read16(&blob, exif_dir, little)? as usize;
        let end1 = exif_dir.checked_add(2)?.checked_add(n1.checked_mul(12)?)?;
        if end1 + 4 > blob.len() {
            return None;
        }
        for i in 0..n1 {
            let e = exif_dir + 2 + i * 12;
            let tag = read16(&blob, e, little)?;
            if tag == 0xA002 || tag == 0xA003 {
                let v = if tag == 0xA002 { w } else { h };
                let typ = read16(&blob, e + 2, little)?;
                let count = read32(&blob, e + 4, little)?;
                match typ {
                    3 if count == 1 => write16(&mut blob, e + 8, v as u16, little),
                    4 if count == 1 => write32(&mut blob, e + 8, v, little),
                    _ => {}
                }
            }
        }
    }
    if let Some(dpi) = dpi {
        if !found.iter().all(|&f| f) {
            blob = append_missing_dpi(blob, ifd0, n, little, dpi)?;
        }
    }
    Some(blob)
}

const JPEG_MAX_SAMP_FACTOR: u8 = 4;
const JPEG_MAX_INTERLEAVED_MCU_BLOCKS: u16 = 10;

fn is_any_jpeg_sof_marker(marker: u8) -> bool {
    matches!(
        marker,
        0xC0 | 0xC1
            | 0xC2
            | 0xC3
            | 0xC5
            | 0xC6
            | 0xC7
            | 0xC9
            | 0xCA
            | 0xCB
            | 0xCD
            | 0xCE
            | 0xCF
    )
}

fn bitset_insert(bits: &mut [u64; 4], id: u8) -> bool {
    let slot = &mut bits[(id >> 6) as usize];
    let mask = 1u64 << (id & 63);
    let newly_inserted = (*slot & mask) == 0;
    *slot |= mask;
    newly_inserted
}

/// Returns `Some(h * v)` (in `1..=16`) when a JPEG SOF sampling-factor byte encodes
/// valid horizontal and vertical sampling factors (`1..=4` per ITU-T T.81 Table B.2).
fn jpeg_sampling_blocks(hv: u8) -> Option<u8> {
    let h = hv >> 4;
    let v = hv & 0x0F;
    if (1..=JPEG_MAX_SAMP_FACTOR).contains(&h) && (1..=JPEG_MAX_SAMP_FACTOR).contains(&v) {
        Some(h * v)
    } else {
        None
    }
}

pub(crate) struct JpegSofHeader {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) components: usize,
}

/// Parses and validates a JPEG SOF segment body (`&raw[j + 3..j + 1 + len]`, excluding
/// marker and 2-byte length) per ITU-T T.81 Table B.2, enforcing non-zero dimensions,
/// exact component-dependent length, sampling factors `1..=4`, valid quantization table
/// selector (`0..=3`), and unique component IDs. When `comp_blocks` is provided, records
/// `h * v` (`1..=16`) per component ID for interleaved SOS MCU-block checks.
pub(crate) fn parse_jpeg_sof_body(
    marker: u8,
    body: &[u8],
    mut comp_blocks: Option<&mut [u8; 256]>,
) -> Option<JpegSofHeader> {
    if body.len() < 9 {
        return None;
    }
    let precision = body[0];
    let height = u16::from_be_bytes([body[1], body[2]]) as u32;
    let width = u16::from_be_bytes([body[3], body[4]]) as u32;
    let nf = body[5] as usize;
    if precision == 0
        || (marker == 0xC0 && precision != 8)
        || height == 0
        || width == 0
        || nf == 0
        || body.len() != 6 + 3 * nf
    {
        return None;
    }
    let mut seen = [0u64; 4];
    for c in 0..nf {
        let off = 6 + 3 * c;
        let cid = body[off];
        let hv = body[off + 1];
        let tq = body[off + 2];
        let blocks = jpeg_sampling_blocks(hv)?;
        if tq > 3 || !bitset_insert(&mut seen, cid) {
            return None;
        }
        if let Some(table) = comp_blocks.as_deref_mut() {
            table[cid as usize] = blocks;
        }
    }
    Some(JpegSofHeader {
        width,
        height,
        components: nf,
    })
}

fn walk_jpeg_stream(
    raw: &[u8],
    require_sof0: bool,
    lossless_samples: bool,
    mut out: Option<&mut Vec<u8>>,
    mut on_fill: impl FnMut(std::ops::Range<usize>),
) -> bool {
    if raw.len() < 4 || raw[0] != 0xFF || raw[1] != 0xD8 {
        return false;
    }
    if let Some(buf) = out.as_deref_mut() {
        buf.push(0xFF);
        buf.push(0xD8);
    }

    let mut i = 2usize;
    let mut sof_marker: Option<u8> = None;
    let mut sof_components: usize = 0;
    let mut sof_comp_blocks = [0u8; 256];
    let mut seen_dqt = false;
    let mut seen_sos = false;
    let mut component_order = [0u8; 3];

    while i < raw.len() {
        if raw[i] != 0xFF {
            return false;
        }
        let mut j = i + 1;
        while j < raw.len() && raw[j] == 0xFF {
            j += 1;
        }
        if j >= raw.len() {
            return false;
        }
        let marker = raw[j];
        if j > i + 1 { on_fill(i..j-1); }
        match marker {
            0x00 | 0xD8 | 0xD0..=0xD7 => return false,
            0xD9 => {
                if sof_marker.is_none() || !seen_sos {
                    return false;
                }
                if let Some(buf) = out.as_deref_mut() {
                    buf.push(0xFF);
                    buf.push(0xD9);
                    if buf.capacity() > buf.len() + 64 * 1024 {
                        buf.shrink_to_fit();
                    }
                }
                return true;
            }
            0x01 => {
                if let Some(buf) = out.as_deref_mut() {
                    buf.push(0xFF);
                    buf.push(marker);
                }
                i = j + 1;
            }
            0xDA => {
                let Some(sof) = sof_marker else {
                    return false;
                };
                if matches!(sof, 0xC0..=0xC2) && !seen_dqt {
                    return false;
                }
                if j + 4 > raw.len() {
                    return false;
                }
                let len = u16::from_be_bytes([raw[j + 1], raw[j + 2]]) as usize;
                let ns = raw[j + 3] as usize;
                if ns == 0
                    || ns > 4
                    || ns > sof_components
                    || len != 6 + 2 * ns
                    || j + 1 + len > raw.len()
                {
                    return false;
                }
                let mut scan_comp_ids = [0u64; 4];
                let mut mcu_blocks: u16 = 0;
                for c in 0..ns {
                    let cs = raw[j + 4 + 2 * c];
                    let comp_blocks = sof_comp_blocks[cs as usize];
                    if comp_blocks == 0 || !bitset_insert(&mut scan_comp_ids, cs) {
                        return false;
                    }
                    mcu_blocks += comp_blocks as u16;
                }
                if ns > 1 && mcu_blocks > JPEG_MAX_INTERLEAVED_MCU_BLOCKS {
                    return false;
                }
                let scan_start = j + 1 + len;
                let ss = raw[scan_start - 3];
                let se = raw[scan_start - 2];
                let ahal = raw[scan_start - 1];
                if lossless_samples {
                    // The component decoder expects a single untransformed
                    // scan in frame order. APP data can contain fake markers.
                    if sof != 0xC3 || seen_sos || ns != sof_components || ns > component_order.len()
                        || (0..ns).any(|c| raw[j + 4 + 2 * c] != component_order[c])
                        || !(1..=7).contains(&ss) || se != 0 || ahal != 0 {
                        return false;
                    }
                }
                if sof == 0xC0 {
                    if ss != 0 || se != 63 || ahal != 0 {
                        return false;
                    }
                } else if sof == 0xC2 && (ss > 63 || se > 63 || ss > se) {
                    return false;
                }
                if let Some(buf) = out.as_deref_mut() {
                    buf.push(0xFF);
                    buf.push(0xDA);
                    buf.extend_from_slice(&raw[j + 1..scan_start]);
                }

                let mut pos = scan_start;
                let mut has_scan_data = false;
                let mut next_marker_pos = None;
                while pos < raw.len() {
                    if raw[pos] != 0xFF {
                        has_scan_data = true;
                        pos += 1;
                        continue;
                    }
                    let mut k = pos + 1;
                    while k < raw.len() && raw[k] == 0xFF {
                        k += 1;
                    }
                    if k >= raw.len() {
                        return false;
                    }
                    let m = raw[k];
                    if m == 0x00 {
                        has_scan_data = true;
                        pos = k + 1;
                        continue;
                    }
                    if (0xD0..=0xD7).contains(&m) {
                        if lossless_samples { return false; }
                        if k > pos + 1 { on_fill(pos..k-1); }
                        pos = k + 1;
                        continue;
                    }
                    next_marker_pos = Some(pos);
                    break;
                }
                let Some(end_pos) = next_marker_pos else {
                    return false;
                };
                if !has_scan_data {
                    return false;
                }
                if let Some(buf) = out.as_deref_mut() {
                    buf.extend_from_slice(&raw[scan_start..end_pos]);
                }
                seen_sos = true;
                i = end_pos;
            }
            _ => {
                if j + 3 > raw.len() {
                    return false;
                }
                let len = u16::from_be_bytes([raw[j + 1], raw[j + 2]]) as usize;
                if len < 2 || j + 1 + len > raw.len() {
                    return false;
                }
                let seg_end = j + 1 + len;
                if is_any_jpeg_sof_marker(marker) {
                    if (require_sof0 && marker != 0xC0) || sof_marker.is_some() || seen_sos {
                        return false;
                    }
                    let Some(sof) = parse_jpeg_sof_body(
                        marker,
                        &raw[j + 3..seg_end],
                        Some(&mut sof_comp_blocks),
                    ) else {
                        return false;
                    };
                    sof_marker = Some(marker);
                    sof_components = sof.components;
                    if lossless_samples {
                        for (dst, comp) in component_order.iter_mut().zip(raw[j + 9..seg_end].as_chunks::<3>().0) {
                            *dst = comp[0];
                        }
                    }
                } else if marker == 0xDB {
                    if len < 67 {
                        return false;
                    }
                    seen_dqt = true;
                } else if marker == 0xDD && len != 4 {
                    return false;
                }
                if let Some(buf) = out
                    .as_deref_mut()
                    .filter(|_| !matches!(marker, 0xE1 | 0xED | 0xFE))
                {
                    buf.push(0xFF);
                    buf.push(marker);
                    buf.extend_from_slice(&raw[j + 1..seg_end]);
                }
                i = seg_end;
            }
        }
    }
    false
}

/// Validates that `raw` contains a structurally complete JPEG bitstream from SOI through
/// SOF (SOF0-only when `require_sof0` is true) and SOS to EOI without allocating.
pub(crate) fn is_complete_jpeg_stream(raw: &[u8], require_sof0: bool) -> bool {
    walk_jpeg_stream(raw, require_sof0, false, None, |_| {})
}

pub(crate) fn is_single_lossless_scan(raw: &[u8]) -> bool {
    walk_jpeg_stream(raw, false, true, None, |_| {})
}

/// T.81 B.1.1.2 permits fill FF bytes immediately before a marker. Some
/// dimension readers expect exactly one FF. Walk complete segments so that
/// APP payloads, stuffed FF00 and compressed scan bytes are never edited.
/// Ordinary inputs share their original buffer, including all metadata.
pub(crate) fn jpeg_for_svg(raw: &std::sync::Arc<Vec<u8>>) -> Option<std::sync::Arc<Vec<u8>>> {
    let mut normalized = Vec::new();
    let mut start = 0;
    let mut failed = false;
    let valid = walk_jpeg_stream(raw, false, false, None, |fill| {
        if failed { return; }
        if start == 0 && normalized.try_reserve_exact(raw.len()).is_err() {
            failed = true;
            return;
        }
        normalized.extend_from_slice(&raw[start..fill.start]);
        start = fill.end;
    });
    if !valid || failed { return None; }
    if start == 0 { return Some(raw.clone()); }
    normalized.extend_from_slice(&raw[start..]);
    Some(std::sync::Arc::new(normalized))
}

/// Strips EXIF/XMP (APP1 `0xE1`), IPTC/Photoshop (APP13 `0xED`), and comments (COM `0xFE`)
/// from a JPEG bitstream without re-encoding pixels. Preserves SOI, APP0, APP2/ICC, APP14/Adobe,
/// DQT, DHT, DRI, SOF, and all SOS scan payloads through EOI (`0xD9`).
/// Returns `None` if the segment structure is malformed or truncated so callers can safely
/// fall back to the standard decode/encode or raster pipeline.
pub(crate) fn strip_jpeg_metadata(raw: &[u8], require_sof0: bool) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(raw.len());
    if walk_jpeg_stream(raw, require_sof0, false, Some(&mut out), |_| {}) {
        Some(out)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{minimal_dpi_exif, normalize_exif};

    #[test]
    fn audit4_remove_preview_keeps_later_primary_exif_and_gps_data() {
        use super::{read32, write16, write32};
        for le in [true, false] {
            let mut b = vec![0; 180];
            b[..2].copy_from_slice(if le { b"II" } else { b"MM" });
            write16(&mut b, 2, 42, le);
            write32(&mut b, 4, 8, le);
            for (off, n) in [(8, 3), (50, 2), (96, 1), (114, 1)] {
                write16(&mut b, off, n, le);
            }
            write32(&mut b, 46, 50, le);
            for (e, tag, typ, count, val) in [
                (10, 0x010F, 2, 8, 132), (22, 0x8769, 4, 1, 96), (34, 0x8825, 4, 1, 114),
                (52, 0x0201, 4, 1, 80), (64, 0x0202, 4, 1, 16),
                (98, 0x9286, 7, 8, 140), (116, 2, 5, 3, 148),
            ] {
                write16(&mut b, e, tag, le);
                write16(&mut b, e+2, typ, le);
                write32(&mut b, e+4, count, le);
                write32(&mut b, e+8, val, le);
            }
            b[80..96].fill(0xCA);
            b[132..172].fill(0x31);
            let out = normalize_exif(b.clone(), 100, 80, None).unwrap();
            assert_eq!(read32(&out, 46, le), Some(0));
            assert!(out[50..96].iter().all(|&v| v == 0));
            assert_eq!(&out[96..172], &b[96..172]);
            for invalid in [140, u32::MAX] {
                write32(&mut b, 60, invalid, le);
                assert!(normalize_exif(b.clone(), 100, 80, None).is_none());
            }
        }
    }

    fn field_uint(exif: &exif::Exif, tag: exif::Tag) -> Option<u32> {
        exif.get_field(tag, exif::In::PRIMARY)?
            .value
            .get_uint(0)
    }

    fn field_rational(exif: &exif::Exif, tag: exif::Tag) -> Option<(u32, u32)> {
        match &exif.get_field(tag, exif::In::PRIMARY)?.value {
            exif::Value::Rational(v) => v.first().map(|r| (r.num, r.denom)),
            _ => None,
        }
    }

    fn parse(blob: Vec<u8>) -> exif::Exif {
        exif::Reader::new().read_raw(blob).expect("readable EXIF")
    }

    fn exif_with_orientation_and_make() -> Vec<u8> {
        let make = b"TestCam\0";
        let mut b = Vec::new();
        b.extend_from_slice(b"II\x2a\x00");
        b.extend_from_slice(&8u32.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&0x0112u16.to_le_bytes());
        b.extend_from_slice(&3u16.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&[6, 0, 0, 0]);
        b.extend_from_slice(&0x010Fu16.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&(make.len() as u32).to_le_bytes());
        b.extend_from_slice(&38u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(make);
        b
    }

    #[test]
    fn minimal_dpi_exif_is_readable() {
        let blob = minimal_dpi_exif(300);
        assert_eq!(blob.len(), 66);
        let exif = parse(blob);
        assert_eq!(field_rational(&exif, exif::Tag::XResolution), Some((300, 1)));
        assert_eq!(field_rational(&exif, exif::Tag::YResolution), Some((300, 1)));
        assert_eq!(field_uint(&exif, exif::Tag::ResolutionUnit), Some(2));
    }

    #[test]
    fn missing_resolution_tags_are_appended() {
        let source = exif_with_orientation_and_make();
        let out = normalize_exif(source, 4, 4, Some(300)).expect("exif");
        let exif = parse(out.clone());
        assert_eq!(field_uint(&exif, exif::Tag::Orientation), Some(1));
        assert_eq!(field_rational(&exif, exif::Tag::XResolution), Some((300, 1)));
        assert_eq!(field_rational(&exif, exif::Tag::YResolution), Some((300, 1)));
        assert_eq!(field_uint(&exif, exif::Tag::ResolutionUnit), Some(2));
        let make = exif
            .get_field(exif::Tag::Make, exif::In::PRIMARY)
            .expect("Make must survive");
        assert!(make.display_value().to_string().contains("TestCam"));

        let again = normalize_exif(out.clone(), 4, 4, Some(300)).expect("exif");
        assert_eq!(again, out, "the rewrite must be idempotent");
    }

    fn exif_orientation_big_endian() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"MM\x00\x2a");
        b.extend_from_slice(&8u32.to_be_bytes());
        b.extend_from_slice(&1u16.to_be_bytes());
        b.extend_from_slice(&0x0112u16.to_be_bytes());
        b.extend_from_slice(&3u16.to_be_bytes());
        b.extend_from_slice(&1u32.to_be_bytes());
        b.extend_from_slice(&[0, 6, 0, 0]);
        b.extend_from_slice(&0u32.to_be_bytes());
        b
    }

    #[test]
    fn missing_resolution_tags_follow_the_exif_endianness() {
        let out = normalize_exif(exif_orientation_big_endian(), 4, 4, Some(300)).expect("exif");
        let exif = parse(out);
        assert_eq!(field_uint(&exif, exif::Tag::Orientation), Some(1));
        assert_eq!(field_rational(&exif, exif::Tag::XResolution), Some((300, 1)));
        assert_eq!(field_rational(&exif, exif::Tag::YResolution), Some((300, 1)));
        assert_eq!(field_uint(&exif, exif::Tag::ResolutionUnit), Some(2));
    }

    fn exif_with_resolution(num: u32) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"II\x2a\x00");
        b.extend_from_slice(&8u32.to_le_bytes());
        b.extend_from_slice(&3u16.to_le_bytes());
        b.extend_from_slice(&0x011Au16.to_le_bytes());
        b.extend_from_slice(&5u16.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&50u32.to_le_bytes());
        b.extend_from_slice(&0x011Bu16.to_le_bytes());
        b.extend_from_slice(&5u16.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&58u32.to_le_bytes());
        b.extend_from_slice(&0x0128u16.to_le_bytes());
        b.extend_from_slice(&3u16.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&[3, 0, 0, 0]);
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&num.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&num.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b
    }

    #[test]
    fn print_dpi_rewrites_the_exif_resolution() {
        let out = normalize_exif(exif_with_resolution(72), 4, 4, Some(300)).expect("exif");
        assert_eq!(crate::util::read32(&out, 50, true), Some(300));
        assert_eq!(crate::util::read32(&out, 54, true), Some(1));
        assert_eq!(crate::util::read32(&out, 58, true), Some(300));
        assert_eq!(crate::util::read32(&out, 62, true), Some(1));
        assert_eq!(crate::util::read16(&out, 42, true), Some(2));
    }

    #[test]
    fn exif_resolution_is_untouched_without_a_print_dpi() {
        let out = normalize_exif(exif_with_resolution(72), 4, 4, None).expect("exif");
        assert_eq!(crate::util::read32(&out, 50, true), Some(72));
        assert_eq!(crate::util::read32(&out, 58, true), Some(72));
        assert_eq!(crate::util::read16(&out, 42, true), Some(3));
    }

    #[test]
    fn jpeg_stream_validation_rejects_malformed_sof_sos_ordering_and_empty_scans() {
        use super::{is_complete_jpeg_stream, strip_jpeg_metadata};

        // Exact synthetic stream with fill byte + bogus SOS length 00 02 + empty scan.
        let bad_sos_len: &[u8] = &[
            0xFF, 0xD8, 0xFF, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x01, 0x00, 0x01, 0x01, 0x01,
            0x11, 0x00, 0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xD9,
        ];
        assert!(!is_complete_jpeg_stream(bad_sos_len, true));
        assert!(!is_complete_jpeg_stream(bad_sos_len, false));
        assert!(strip_jpeg_metadata(bad_sos_len, true).is_none());
        assert!(strip_jpeg_metadata(bad_sos_len, false).is_none());

        // Minimal valid DQT segment (67 bytes: 2 len + 1 Pq/Tq + 64 table entries).
        let mut dqt = vec![0xFF, 0xDB, 0x00, 0x43, 0x00];
        dqt.extend_from_slice(&[16u8; 64]);
        let valid_sof0_1c: &[u8] = &[
            0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x01, 0x00, 0x01, 0x01, 0x01, 0x11, 0x00,
        ];
        let valid_sos_1c: &[u8] = &[
            0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00,
        ];

        // 1. Valid DQT + SOF0 + SOS header, but EMPTY scan payload before EOI -> rejected.
        let mut empty_scan = vec![0xFF, 0xD8];
        empty_scan.extend_from_slice(&dqt);
        empty_scan.extend_from_slice(valid_sof0_1c);
        empty_scan.extend_from_slice(valid_sos_1c);
        empty_scan.extend_from_slice(&[0xFF, 0xD9]);
        assert!(!is_complete_jpeg_stream(&empty_scan, true));
        assert!(strip_jpeg_metadata(&empty_scan, false).is_none());

        // 2. Valid DQT + SOF0 + SOS header, only RST0 marker and zero entropy data -> rejected.
        let mut rst_only = vec![0xFF, 0xD8];
        rst_only.extend_from_slice(&dqt);
        rst_only.extend_from_slice(valid_sof0_1c);
        rst_only.extend_from_slice(valid_sos_1c);
        rst_only.extend_from_slice(&[0xFF, 0xD0, 0xFF, 0xD9]);
        assert!(!is_complete_jpeg_stream(&rst_only, true));

        // 3. SOS appearing BEFORE SOF0 -> rejected.
        let mut sos_before_sof = vec![0xFF, 0xD8];
        sos_before_sof.extend_from_slice(&dqt);
        sos_before_sof.extend_from_slice(valid_sos_1c);
        sos_before_sof.push(0x3F);
        sos_before_sof.extend_from_slice(valid_sof0_1c);
        sos_before_sof.extend_from_slice(&[0xFF, 0xD9]);
        assert!(!is_complete_jpeg_stream(&sos_before_sof, true));
        assert!(!is_complete_jpeg_stream(&sos_before_sof, false));

        // 4. SOF0 with wrong component-dependent length (len=12 for Nf=1 != 11) -> rejected.
        let mut bad_sof_len = vec![0xFF, 0xD8];
        bad_sof_len.extend_from_slice(&dqt);
        bad_sof_len.extend_from_slice(&[
            0xFF, 0xC0, 0x00, 0x0C, 0x08, 0x00, 0x01, 0x00, 0x01, 0x01, 0x01, 0x11, 0x00, 0x00,
        ]);
        bad_sof_len.extend_from_slice(valid_sos_1c);
        bad_sof_len.extend_from_slice(&[0x3F, 0xFF, 0xD9]);
        assert!(!is_complete_jpeg_stream(&bad_sof_len, true));
        assert!(!is_complete_jpeg_stream(&bad_sof_len, false));

        // 5. SOS referencing component ID not defined in SOF0 -> rejected.
        let mut bad_sos_cid = vec![0xFF, 0xD8];
        bad_sos_cid.extend_from_slice(&dqt);
        bad_sos_cid.extend_from_slice(valid_sof0_1c);
        bad_sos_cid.extend_from_slice(&[
            0xFF, 0xDA, 0x00, 0x08, 0x01, 0x02, 0x00, 0x00, 0x3F, 0x00, 0x3F, 0xFF, 0xD9,
        ]);
        assert!(!is_complete_jpeg_stream(&bad_sos_cid, true));

        // 6. Missing DQT before SOF0 SOS -> rejected.
        let mut no_dqt = vec![0xFF, 0xD8];
        no_dqt.extend_from_slice(valid_sof0_1c);
        no_dqt.extend_from_slice(valid_sos_1c);
        no_dqt.extend_from_slice(&[0x3F, 0xFF, 0xD9]);
        assert!(!is_complete_jpeg_stream(&no_dqt, true));

        // 7. Valid real baseline JPEG (with an inserted 0xFF fill byte before SOF0) -> accepted.
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(12, 10, |x, y| {
            image::Rgb([(x * 19) as u8, (y * 21) as u8, 80])
        }));
        let mut base = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut base), image::ImageFormat::Jpeg)
            .unwrap();
        let sof_pos = base.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        let mut with_fill = Vec::with_capacity(base.len() + 1);
        with_fill.extend_from_slice(&base[..sof_pos]);
        with_fill.push(0xFF);
        with_fill.extend_from_slice(&base[sof_pos..]);
        assert!(is_complete_jpeg_stream(&with_fill, true));
        assert!(strip_jpeg_metadata(&with_fill, true).is_some());

        // 8. Valid real multi-scan progressive JPEG (SOF2) -> rejected for require_sof0=true,
        // accepted for require_sof0=false.
        let mut pcfg = crate::config_default();
        pcfg.format = crate::ImageFormat::Jpeg;
        pcfg.progressive = true;
        let prog = crate::encode::encode_to_vec(&img, &pcfg, None, None).unwrap();
        assert!(!is_complete_jpeg_stream(&prog, true));
        assert!(is_complete_jpeg_stream(&prog, false));
        assert!(strip_jpeg_metadata(&prog, false).is_some());
    }

    #[test]
    fn jpeg_stream_validation_enforces_sampling_factors_and_interleaved_mcu_limit() {
        use super::{is_complete_jpeg_stream, strip_jpeg_metadata};

        // 16x16 baseline JPEG (SOF0 sampling bytes 0x11, 0x11, 0x11; interleaved 3-comp SOS).
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(16, 16, |x, y| {
            image::Rgb([(x * 15) as u8, (y * 15) as u8, 120])
        }));
        let mut base = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut base), image::ImageFormat::Jpeg)
            .unwrap();
        let sof_pos = base
            .windows(2)
            .position(|w| w == [0xFF, 0xC0])
            .expect("baseline SOF0");
        // Insert legal 0xFF fill byte immediately before SOF0.
        let mut fill_base = Vec::with_capacity(base.len() + 1);
        fill_base.extend_from_slice(&base[..sof_pos]);
        fill_base.push(0xFF);
        fill_base.extend_from_slice(&base[sof_pos..]);
        // In fill_base, SOF0 marker byte 0xC0 is at sof_pos + 2; first component sampling byte is +10.
        let samp_idx = sof_pos + 2 + 10;
        assert_eq!(fill_base[samp_idx], 0x11, "expected first component sampling byte 0x11");
        assert!(is_complete_jpeg_stream(&fill_base, true));
        assert!(strip_jpeg_metadata(&fill_base, true).is_some());

        // Sampling factor > 4 (0x51, 0x15) or 0 (0x02, 0x20) must be rejected everywhere.
        for bad_hv in [0x51u8, 0x15, 0x02, 0x20] {
            let mut mutated = fill_base.clone();
            mutated[samp_idx] = bad_hv;
            assert!(
                !is_complete_jpeg_stream(&mutated, true),
                "SOF0 sampling byte 0x{bad_hv:02X} must be rejected (require_sof0=true)"
            );
            assert!(
                !is_complete_jpeg_stream(&mutated, false),
                "SOF0 sampling byte 0x{bad_hv:02X} must be rejected (require_sof0=false)"
            );
            assert!(strip_jpeg_metadata(&mutated, true).is_none());
            assert!(strip_jpeg_metadata(&mutated, false).is_none());
        }

        // 0x33 + 0x11 + 0x11 = 11 blocks in an interleaved 3-component scan (> 10 max) -> rejected.
        let mut bad_mcu = fill_base.clone();
        bad_mcu[samp_idx] = 0x33;
        assert!(!is_complete_jpeg_stream(&bad_mcu, true));
        assert!(!is_complete_jpeg_stream(&bad_mcu, false));
        assert!(strip_jpeg_metadata(&bad_mcu, true).is_none());
        assert!(strip_jpeg_metadata(&bad_mcu, false).is_none());

        // 0x42 + 0x11 + 0x11 = 10 blocks in an interleaved 3-component scan (exact ITU-T T.81 max) -> accepted.
        let mut max_mcu = fill_base.clone();
        max_mcu[samp_idx] = 0x42;
        assert!(is_complete_jpeg_stream(&max_mcu, true));
        assert!(strip_jpeg_metadata(&max_mcu, true).is_some());

        // Valid noninterleaved 3-scan baseline stream with 3x3 + 1x1 + 1x1 (each SOS has Ns=1 -> 1 block/MCU).
        let mut dqt = vec![0xFF, 0xDB, 0x00, 0x43, 0x00];
        dqt.extend_from_slice(&[16u8; 64]);
        let mut noninterleaved = vec![0xFF, 0xD8];
        noninterleaved.extend_from_slice(&dqt);
        noninterleaved.extend_from_slice(&[
            0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x10, 0x00, 0x10, 0x03,
            0x01, 0x33, 0x00,
            0x02, 0x11, 0x00,
            0x03, 0x11, 0x00,
        ]);
        for cid in [1u8, 2, 3] {
            noninterleaved.extend_from_slice(&[
                0xFF, 0xDA, 0x00, 0x08, 0x01, cid, 0x00, 0x00, 0x3F, 0x00, 0x7F,
            ]);
        }
        noninterleaved.extend_from_slice(&[0xFF, 0xD9]);
        assert!(is_complete_jpeg_stream(&noninterleaved, true));
        assert!(is_complete_jpeg_stream(&noninterleaved, false));
        assert!(strip_jpeg_metadata(&noninterleaved, true).is_some());

        // Valid noninterleaved 1-component scan with 4x4 (0x44, 16 blocks if interleaved, legal for Ns=1).
        let mut noninterleaved_4x4 = vec![0xFF, 0xD8];
        noninterleaved_4x4.extend_from_slice(&dqt);
        noninterleaved_4x4.extend_from_slice(&[
            0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x10, 0x00, 0x10, 0x01, 0x01, 0x44, 0x00,
            0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0x7F,
            0xFF, 0xD9,
        ]);
        assert!(is_complete_jpeg_stream(&noninterleaved_4x4, true));
        assert!(strip_jpeg_metadata(&noninterleaved_4x4, false).is_some());

        // A 16x16 progressive 4:2:0 gradient from the original MozJPEG writer.
        // Freeze an actual three-component DC scan: Jpegli can emit separate
        // single-component scans, where the interleaved limit does not apply.
        let prog = vec![
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00, 0x00, 0x01,
            0x00, 0x01, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x84, 0x00, 0x05, 0x05, 0x05, 0x05, 0x05, 0x05, 0x05,
            0x06, 0x06, 0x05, 0x08, 0x08, 0x07, 0x08, 0x08, 0x0B, 0x0A, 0x09, 0x09, 0x0A, 0x0B, 0x11, 0x0C,
            0x0D, 0x0C, 0x0D, 0x0C, 0x11, 0x1A, 0x10, 0x13, 0x10, 0x10, 0x13, 0x10, 0x1A, 0x17, 0x1B, 0x16,
            0x15, 0x16, 0x1B, 0x17, 0x29, 0x20, 0x1C, 0x1C, 0x20, 0x29, 0x2F, 0x27, 0x25, 0x27, 0x2F, 0x39,
            0x33, 0x33, 0x39, 0x47, 0x44, 0x47, 0x5D, 0x5D, 0x7D, 0x01, 0x05, 0x05, 0x05, 0x05, 0x05, 0x05,
            0x05, 0x06, 0x06, 0x05, 0x08, 0x08, 0x07, 0x08, 0x08, 0x0B, 0x0A, 0x09, 0x09, 0x0A, 0x0B, 0x11,
            0x0C, 0x0D, 0x0C, 0x0D, 0x0C, 0x11, 0x1A, 0x10, 0x13, 0x10, 0x10, 0x13, 0x10, 0x1A, 0x17, 0x1B,
            0x16, 0x15, 0x16, 0x1B, 0x17, 0x29, 0x20, 0x1C, 0x1C, 0x20, 0x29, 0x2F, 0x27, 0x25, 0x27, 0x2F,
            0x39, 0x33, 0x33, 0x39, 0x47, 0x44, 0x47, 0x5D, 0x5D, 0x7D, 0xFF, 0xC2, 0x00, 0x11, 0x08, 0x00,
            0x10, 0x00, 0x10, 0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01, 0xFF, 0xC4, 0x00,
            0x28, 0x00, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x06, 0x07, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x03, 0xFF, 0xDA, 0x00, 0x0C, 0x03, 0x01, 0x00, 0x02, 0x10,
            0x03, 0x10, 0x00, 0x00, 0x00, 0x89, 0xB9, 0x6E, 0xEA, 0xC7, 0xFF, 0xC4, 0x00, 0x18, 0x10, 0x00,
            0x02, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x05, 0x06, 0x22, 0x32, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x01, 0x3F, 0x00, 0x5F, 0x1F,
            0xCD, 0x05, 0xF1, 0xFC, 0xD0, 0x5F, 0x1F, 0xCD, 0x05, 0xF1, 0xFC, 0xD0, 0xFF, 0xC4, 0x00, 0x18,
            0x11, 0x00, 0x02, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x05, 0x06, 0x23, 0x32, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x02, 0x01, 0x01, 0x3F, 0x00,
            0x65, 0x24, 0xD5, 0x87, 0xFF, 0xC4, 0x00, 0x17, 0x11, 0x01, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x00, 0x23, 0x33, 0xFF, 0xDA, 0x00,
            0x08, 0x01, 0x03, 0x01, 0x01, 0x3F, 0x00, 0x10, 0xBB, 0x1B, 0x67, 0xFF, 0xD9,
        ];
        let dc = prog.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
        assert_eq!(prog[dc + 4], 3);
        let sof2_pos = prog
            .windows(2)
            .position(|w| w == [0xFF, 0xC2])
            .expect("progressive SOF2");
        assert!(is_complete_jpeg_stream(&prog, false));
        let mut prog_bad_mcu = prog.clone();
        assert_eq!(prog_bad_mcu[sof2_pos + 11], 0x22);
        prog_bad_mcu[sof2_pos + 11] = 0x33;
        assert!(!is_complete_jpeg_stream(&prog_bad_mcu, false));
        assert!(strip_jpeg_metadata(&prog_bad_mcu, false).is_none());
    }
}
