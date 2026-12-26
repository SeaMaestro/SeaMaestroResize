//! Some MF splitters omit Colour/MatrixCoefficients even on tagged WebM.
//! Only consult the beginning of Tracks when the media type is silent.
//! No frame decoding, unbounded lengths, recursion, or scanning inside values.
//! https://www.matroska.org/technical/elements.html
use std::io::Read;
use std::path::Path;

pub(super) fn matrix(path: &Path) -> u8 {
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("webm") || s.eq_ignore_ascii_case("mkv"))
    {
        return 0;
    }
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(256 * 1024).read_to_end(&mut buf))
        .ok()
        .and_then(|_| parse(&buf))
        .unwrap_or(0)
}

fn vint(src: &mut &[u8], id: bool) -> Option<u64> {
    let width = 1 + src.first()?.leading_zeros() as usize;
    if width > (if id { 4 } else { 8 }) {
        return None;
    }
    let (head, tail) = src.split_at_checked(width)?;
    *src = tail;
    let bits = head.iter().fold(0, |n, &b| (n << 8) | u64::from(b));
    if id {
        return Some(bits);
    }
    // EBML reserves all value bits set at *every* width for unknown size.
    // Only the Segment may consume the entire buffered prefix below.
    let mask = (1u64 << (width * 7)) - 1;
    let size = bits & mask;
    Some(if size == mask { u64::MAX } else { size })
}

fn child<'a>(src: &mut &'a [u8], tag: u64) -> Option<&'a [u8]> {
    loop {
        let id = vint(src, true)?;
        let size = usize::try_from(vint(src, false)?).ok()?;
        // An unknown-length or very large Segment still has a bounded prefix.
        let size = if id == 0x18538067 && id == tag {
            size.min(src.len())
        } else {
            size
        };
        let (elem, rest) = src.split_at_checked(size)?;
        *src = rest;
        if id == tag {
            return Some(elem);
        }
    }
}

fn parse(mut bytes: &[u8]) -> Option<u8> {
    let mut segment = child(&mut bytes, 0x18538067)?;
    let mut tracks = child(&mut segment, 0x1654AE6B)?;
    let mut result = None;
    while !tracks.is_empty() {
        let Some(mut entry) = child(&mut tracks, 0xAE) else {
            break;
        };
        let mut fields = entry;
        if child(&mut fields, 0x83)? != [1] {
            continue;
        }
        if result.is_some() {
            return None;
        } // can't identify the selected track
        let mut video = child(&mut entry, 0xE0)?;
        let mut colour = child(&mut video, 0x55B0)?;
        let &[matrix] = child(&mut colour, 0x55B1)? else {
            return None;
        };
        result = Some(matrix);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn video_ebml_short_unknown_segment_allows_a_long_header() {
        let mut bytes = vec![0x18, 0x53, 0x80, 0x67, 0xff, 0xec, 0x40, 0x80];
        bytes.extend([0; 128]); // Void before Tracks
        bytes.extend([
            0x16, 0x54, 0xae, 0x6b, 0x8e, 0xae, 0x8c, 0x83, 0x81, 1, 0xe0, 0x87, 0x55, 0xb0, 0x84,
            0x55, 0xb1, 0x81, 1,
        ]);
        assert_eq!(parse(&bytes), Some(1));
        bytes[4] = 0xfe; // a real segment of 126 bytes ends before Tracks
        assert_eq!(parse(&bytes), None);
        bytes.splice(4..5, [0x7f, 0xff]);
        assert_eq!(parse(&bytes), Some(1));
        bytes[7] = 0xff; // no unbounded skip past an unknown-size Void
        assert_eq!(parse(&bytes), None);
    }
    #[test]
    fn video_ebml_respects_lengths_and_track_boundaries() {
        // Segment of unknown size, one audio and one tagged video track.
        let mut s = vec![
            0x18, 0x53, 0x80, 0x67, 0xff, 0x16, 0x54, 0xae, 0x6b, 0x93, 0xae, 0x83, 0x83, 0x81, 2,
            0xae, 0x8c, 0x83, 0x81, 1, 0xe0, 0x87, 0x55, 0xb0, 0x84, 0x55, 0xb1, 0x81, 1,
        ];
        assert_eq!(parse(&s), Some(1));
        for i in 0..s.len() {
            assert_eq!(parse(&s[..i]), None);
        }
        s[9] = 0xa1;
        s.extend_from_within(15..);
        assert_eq!(parse(&s), None);
        for i in 0..s.len() {
            let mut bad = s.clone();
            bad[i] = 0;
            let _ = parse(&bad);
        }
    }
}
