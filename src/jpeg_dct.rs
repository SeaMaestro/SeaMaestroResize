use std::os::raw::{c_int, c_ulong};

const JPEG_HEADER_OK: c_int = 1;

struct JpegDecompressGuard {
    dinfo: *mut mozjpeg_sys::jpeg_decompress_struct,
}

impl Drop for JpegDecompressGuard {
    fn drop(&mut self) {
        if !self.dinfo.is_null() {
            unsafe { mozjpeg_sys::jpeg_destroy_decompress(&mut *self.dinfo) };
        }
    }
}

unsafe extern "C-unwind" fn jpeg_error_exit(_cinfo: &mut mozjpeg_sys::jpeg_common_struct) {
    std::panic::panic_any("jpeg_fatal_error");
}

// Keep libjpeg diagnostics inside the decoder. An unknown JFIF major
// version concerns the APP0 metadata, not the entropy stream. Treat every
// other warning (including skipped bytes, bad codes or early EOF) as damage.
unsafe extern "C-unwind" fn quiet_output(_: &mut mozjpeg_sys::jpeg_common_struct) {}

unsafe extern "C-unwind" fn jpeg_message(info: &mut mozjpeg_sys::jpeg_common_struct, level: c_int) {
    if level < 0 {
        let err = unsafe { &mut *info.err };
        if err.msg_code != mozjpeg_sys::JWRN_JFIF_MAJOR as c_int {
            err.num_warnings = err.num_warnings.saturating_add(1);
        }
    }
}

fn install_errors(err: &mut mozjpeg_sys::jpeg_error_mgr) {
    unsafe { mozjpeg_sys::jpeg_std_error(err); }
    err.error_exit = Some(jpeg_error_exit);
    err.output_message = Some(quiet_output);
    err.emit_message = Some(jpeg_message);
}

// Entropy decoders can recover a truncated scan by filling the rest with
// invented coefficients. Reject such recoveries before embedding in SVG.
// The caller reserves coefficient storage and checks the SOF and scan layout.
pub(crate) fn complete_coefficients(raw: &[u8]) -> bool {
    use mozjpeg_sys::*;
    if raw.len() > c_ulong::MAX as usize { return false; }
    std::panic::catch_unwind(|| unsafe {
        let mut err: jpeg_error_mgr = std::mem::zeroed();
        install_errors(&mut err);
        let mut dec: jpeg_decompress_struct = std::mem::zeroed();
        dec.common.err = &mut err;
        jpeg_create_decompress(&mut dec);
        let _guard = JpegDecompressGuard { dinfo: &mut dec };
        jpeg_mem_src(&mut dec, raw.as_ptr(), raw.len() as c_ulong);
        jpeg_read_header(&mut dec, 1) == JPEG_HEADER_OK
            && !jpeg_read_coefficients(&mut dec).is_null()
            && jpeg_finish_decompress(&mut dec) != 0
            && err.num_warnings == 0
    }).unwrap_or(false)
}

pub(crate) fn scaled_dims((w, h): (u32, u32), n: u32) -> (u32, u32) {
    ((w * n).div_ceil(8), (h * n).div_ceil(8))
}

fn scaled_output_fits(raw: &[u8], n: u32, limit: u64) -> bool {
    let Some((marker, body)) = crate::jpeg_frame_body(raw) else { return false; };
    if !matches!(marker, 0xC0..=0xC2 | 0xC9 | 0xCA) || body.first() != Some(&8) {
        return false;
    }
    let Some(sof) = crate::metadata::parse_jpeg_sof_body(marker, body, None) else { return false; };
    if !(1..=8).contains(&n) || !matches!(sof.components, 1 | 3) { return false; }
    let (w, h) = scaled_dims((sof.width, sof.height), n);
    output_layout(w as usize, h as usize, sof.components, limit).is_some()
}

fn output_layout(w: usize, h: usize, channels: usize, limit: u64) -> Option<(usize, usize)> {
    if !(1..=32768).contains(&w) || !(1..=32768).contains(&h) || !matches!(channels, 1 | 3) {
        return None;
    }
    let stride = w.checked_mul(channels)?;
    let len = stride.checked_mul(h)?;
    (len as u64 <= limit).then_some((stride, len))
}

pub(crate) fn decode_scaled_jpeg(
    raw: &[u8],
    scale_num: u32,
    scale_denom: u32,
) -> Option<(image::DynamicImage, Option<Vec<u8>>)> {
    if raw.len() > c_ulong::MAX as usize || scale_denom != 8
        || !scaled_output_fits(raw, scale_num, crate::decode::max_alloc())
    {
        return None;
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        run_scaled_decode(raw, scale_num, scale_denom)
    }))
    .ok()
    .flatten()
}

unsafe fn run_scaled_decode(
    raw: &[u8],
    scale_num: u32,
    scale_denom: u32,
) -> Option<(image::DynamicImage, Option<Vec<u8>>)> {
    use mozjpeg_sys::*;

    let mut err: jpeg_error_mgr = std::mem::zeroed();
    install_errors(&mut err);

    let mut dinfo: jpeg_decompress_struct = std::mem::zeroed();
    dinfo.common.err = &mut err;
    jpeg_create_decompress(&mut dinfo);
    let _guard = JpegDecompressGuard { dinfo: &mut dinfo as *mut _ };

    jpeg_mem_src(&mut dinfo, raw.as_ptr(), raw.len() as c_ulong);
    jpeg_save_markers(&mut dinfo, 0xE2, 0xFFFF);

    if jpeg_read_header(&mut dinfo, 1) != JPEG_HEADER_OK {
        return None;
    }

    let mut icc: Option<Vec<u8>> = None;
    {
        let mut icc_ptr: *mut u8 = std::ptr::null_mut();
        let mut icc_len: c_uint = 0;
        if jpeg_read_icc_profile(&mut dinfo, &mut icc_ptr, &mut icc_len) != 0
            && !icc_ptr.is_null() && icc_len > 0 {
                icc = Some(std::slice::from_raw_parts(icc_ptr, icc_len as usize).to_vec());
            }
        if !icc_ptr.is_null() {
            libc::free(icc_ptr as *mut libc::c_void);
        }
    }

    dinfo.scale_num = scale_num;
    dinfo.scale_denom = scale_denom;
    jpeg_calc_output_dimensions(&mut dinfo);

    let w = dinfo.output_width as usize;
    let h = dinfo.output_height as usize;
    let comps = dinfo.output_components as usize;
    let (row_stride, len) = output_layout(w, h, comps, crate::decode::max_alloc())?;
    let mut buf = Vec::<u8>::new();
    let mut rows = Vec::<*mut u8>::new();
    buf.try_reserve_exact(len).ok()?;
    rows.try_reserve_exact(h).ok()?;
    if jpeg_start_decompress(&mut dinfo) == 0
        || dinfo.output_width as usize != w || dinfo.output_height as usize != h
        || dinfo.output_components as usize != comps
    {
        return None;
    }

    buf.resize(len, 0);
    rows.extend(buf.chunks_exact_mut(row_stride).map(|row| row.as_mut_ptr()));
    while dinfo.output_scanline < dinfo.output_height {
        let offset = dinfo.output_scanline as usize;
        let left = dinfo.output_height - dinfo.output_scanline;
        if jpeg_read_scanlines(&mut dinfo, rows.as_mut_ptr().add(offset), left) == 0 {
            break;
        }
    }
    let complete = dinfo.output_scanline >= dinfo.output_height;
    if jpeg_finish_decompress(&mut dinfo) == 0 || err.num_warnings != 0 { return None; }

    if !complete {
        return None;
    }

    let img = match comps {
        1 => image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(w as u32, h as u32, buf)?),
        _ => image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(w as u32, h as u32, buf)?),
    };

    Some((img, icc))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_jpeg() -> Vec<u8> {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            8,
            8,
            image::Rgb([200, 30, 30]),
        ));
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg)
            .expect("encode 8x8 jpeg");
        out
    }

    #[test]
    fn audit3_metadata_version_is_distinct_from_stream_damage() {
        let mut jpeg = tiny_jpeg();
        let jfif = jpeg.windows(5).position(|s| s == b"JFIF\0").unwrap();
        jpeg[jfif + 5] = 9;
        assert!(complete_coefficients(&jpeg));
        assert!(decode_scaled_jpeg(&jpeg, 4, 8).is_some());
        jpeg.extend_from_slice(b"trailer");
        assert!(complete_coefficients(&jpeg));

        let sos = jpeg.windows(2).position(|p| p == [0xff, 0xda]).unwrap();
        let entropy = sos + 2 + u16::from_be_bytes([jpeg[sos+2], jpeg[sos+3]]) as usize;
        let mut damaged = jpeg[..entropy+1].to_vec();
        damaged.extend_from_slice(&[0xff, 0xd9]);
        assert!(!complete_coefficients(&damaged));
        assert!(decode_scaled_jpeg(&damaged, 4, 8).is_none());
        let mut extra = tiny_jpeg();
        extra.splice(2..2, [0, 0]);
        assert!(!complete_coefficients(&extra));
        assert!(decode_scaled_jpeg(&extra, 4, 8).is_none());
    }

    #[test]
    fn intact_jpeg_still_decodes() {
        let jpeg = tiny_jpeg();
        let decoded = decode_scaled_jpeg(&jpeg, 4, 8).expect("valid jpeg must decode");
        assert_eq!((decoded.0.width(), decoded.0.height()), (4, 4));
    }

    #[test]
    fn scaled_output_uses_rounded_up_dimensions_and_respects_the_limit() {
        let jpeg = tiny_jpeg();
        assert_eq!(scaled_dims((101, 57), 3), (38, 22));
        assert!(scaled_output_fits(&jpeg, 4, 48));
        assert!(!scaled_output_fits(&jpeg, 4, 47));
        assert!(!scaled_output_fits(&jpeg, 0, 1000));
        assert!(!scaled_output_fits(&jpeg, 9, 1000));
    }

    #[test]
    fn output_layout_bounds_the_actual_decoder_buffer() {
        assert_eq!(output_layout(38, 22, 3, 2508), Some((114, 2508)));
        assert_eq!(output_layout(38, 22, 3, 2507), None);
        assert_eq!(output_layout(38, 22, 1, 836), Some((38, 836)));
        for (w, h, c) in [(0, 1, 1), (2, 0, 3), (2, 2, 4), (32769, 1, 1), (1, usize::MAX, 3)] {
            assert_eq!(output_layout(w, h, c, u64::MAX), None);
        }
    }

    #[test]
    fn truncated_jpegs_return_none_without_crashing() {
        let jpeg = tiny_jpeg();
        assert!(jpeg.len() > 40, "fixture too small: {} bytes", jpeg.len());
        for divisor in [2usize, 3, 4] {
            let cut = jpeg.len() / divisor;
            let broken = &jpeg[..cut];
            for _ in 0..25 {
                assert!(decode_scaled_jpeg(broken, 4, 8).is_none(), "cut at {cut} bytes");
            }
        }
    }
}
