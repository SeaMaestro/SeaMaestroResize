use anyhow::{Context, Result};
use libavif_sys::*;
use libjxl_sys::*;

use crate::msg;
use crate::Config;
use crate::ImageFormat;
use crate::metadata::{encode_tiff, minimal_dpi_exif, normalize_exif, webp_embed_metadata};
use crate::pdf::single_page_pdf;

/// JPEG marker length is u16 (max 65535) including the 2-byte length field -> max 65533 payload bytes
/// With the 6-byte `Exif\0\0` header, a single APP1 holds up to 65527 TIFF bytes.
const MAX_JPEG_APP1_PAYLOAD: usize = 65533;
const JPEG_EXIF_HEADER: &[u8; 6] = b"Exif\0\0";
const MAX_JPEG_EXIF_BLOB: usize = MAX_JPEG_APP1_PAYLOAD - JPEG_EXIF_HEADER.len();

/// ICC.1 Annex B.4: JPEG APP2 `ICC_PROFILE\0` marker carries a 14-byte header
/// (`b"ICC_PROFILE\0"` + 1-based `seq_no: u8` + `total_chunks: u8`).
/// Max APP2 payload is 65,533 bytes, leaving 65,519 profile bytes per chunk and at most 255 chunks.
const JPEG_ICC_HEADER: &[u8; 12] = b"ICC_PROFILE\0";
const MAX_JPEG_ICC_CHUNK: usize = MAX_JPEG_APP1_PAYLOAD - JPEG_ICC_HEADER.len() - 2;
const MAX_JPEG_ICC_CHUNKS: usize = u8::MAX as usize;
const MAX_JPEG_ICC_PROFILE: usize = MAX_JPEG_ICC_CHUNK * MAX_JPEG_ICC_CHUNKS;

fn png_embed_exif(png: Vec<u8>, exif: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(png.len() + exif.len() + 12);
    out.extend_from_slice(png.get(..33).unwrap_or(&png));
    out.extend_from_slice(&(exif.len() as u32).to_be_bytes());
    out.extend_from_slice(b"eXIf");
    out.extend_from_slice(exif);
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(b"eXIf");
    hasher.update(exif);
    out.extend_from_slice(&hasher.finalize().to_be_bytes());
    out.extend_from_slice(png.get(33..).unwrap_or(&[]));
    out
}



use std::sync::atomic::{AtomicUsize, Ordering};

static AVIF_THREADS: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn codec_threads_for(total_files: usize, workers: usize) -> usize {
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    if total_files <= 1 || workers <= 1 {
        cpus.min(8)
    } else {
        1
    }
}

pub(crate) fn set_avif_threads(total_files: usize, workers: usize) {
    AVIF_THREADS.store(codec_threads_for(total_files, workers), Ordering::Relaxed);
}

#[cfg(test)]
mod codec_threads {
    use super::codec_threads_for;

    #[test]
    fn a_serial_run_lets_the_codec_use_the_cores() {
        assert_eq!(
            codec_threads_for(10, 1),
            codec_threads_for(1, 1),
            "one file in flight must get the same thread budget as a single-file run"
        );
    }

    #[test]
    fn parallel_files_keep_the_codec_single_threaded() {
        assert_eq!(codec_threads_for(10, 4), 1);
        assert_eq!(codec_threads_for(2, 2), 1);
    }

    #[test]
    fn a_single_file_is_never_serialised() {
        assert_eq!(codec_threads_for(1, 8), codec_threads_for(1, 1));
        assert!(codec_threads_for(1, 8) >= 1);
    }
}

pub(crate) fn avif_threads() -> usize {
    let t = AVIF_THREADS.load(Ordering::Relaxed);
    if t == 0 {
        std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(8)
    } else {
        t
    }
}

pub(crate) fn encode_to_vec(img: &image::DynamicImage, config: &Config, icc: Option<&[u8]>, exif: Option<&[u8]>) -> Result<Vec<u8>> {
    let print_dpi = if config.print_w_cm.is_some() || config.print_h_cm.is_some() {
        Some(config.dpi.max(1))
    } else {
        None
    };
    let had_exif = exif.is_some_and(|blob| !blob.is_empty());
    let exif = exif
        .and_then(|blob| normalize_exif(blob.to_vec(), img.width(), img.height(), print_dpi))
        .filter(|blob| config.format != ImageFormat::Jpeg || blob.len() <= MAX_JPEG_EXIF_BLOB);
    let carries_exif = matches!(
        config.format,
        ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Avif | ImageFormat::Png | ImageFormat::Jxl
    );
    if had_exif && !carries_exif {
        eprintln!("{}", crate::msg().note_exif_not_kept);
    } else if had_exif && exif.is_none() {
        eprintln!("{}", crate::msg().note_exif_rewrite_failed);
    }
    let needs_exif_dpi = matches!(
        config.format,
        ImageFormat::WebP | ImageFormat::Avif | ImageFormat::Jxl
    );
    let exif = match (exif, print_dpi) {
        (Some(blob), _) => Some(blob),
        (None, Some(dpi)) if needs_exif_dpi => Some(minimal_dpi_exif(dpi)),
        _ => None,
    };
    let exif = exif.as_deref();
    let bytes = match config.format {
        ImageFormat::Jpeg => encode_jpeg_to_vec(img, config.quality, config.baseline, icc, exif),
        ImageFormat::WebP => encode_webp_to_vec(img, config.quality, config.lossless, icc, exif),
        ImageFormat::Avif => encode_avif_to_vec(img, config.quality, icc, exif),
        ImageFormat::Png => encode_png_to_vec(img, icc, exif),
        ImageFormat::Ico => encode_ico_to_vec(img),
        ImageFormat::Tiff => encode_tiff_to_vec(img, icc, print_dpi),
        ImageFormat::Qoi => encode_qoi_to_vec(img),
        ImageFormat::Bmp => encode_bmp_to_vec(img),
        ImageFormat::Gif => encode_gif_to_vec(img),
        ImageFormat::Jxl => encode_jxl_to_vec(img, config.quality, config.lossless, icc, exif),
        ImageFormat::Pdf => single_page_pdf(img, config, icc),
    }?;
    match print_dpi {
        Some(dpi) => Ok(embed_print_dpi(bytes, config.format, dpi)),
        None => Ok(bytes),
    }
}

fn embed_print_dpi(bytes: Vec<u8>, format: ImageFormat, dpi: u32) -> Vec<u8> {
    match format {
        ImageFormat::Jpeg => jpeg_with_density(bytes, dpi),
        ImageFormat::Png => png_with_phys(bytes, dpi),
        ImageFormat::Bmp => bmp_with_ppm(bytes, dpi),
        _ => bytes,
    }
}

fn jpeg_with_density(mut bytes: Vec<u8>, dpi: u32) -> Vec<u8> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return bytes;
    }
    let mut pos = 2usize;
    while pos + 4 <= bytes.len() && bytes[pos] == 0xFF {
        let marker = bytes[pos + 1];
        if marker == 0xFF {
            pos += 1;
            continue;
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            pos += 2;
            continue;
        }
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]) as usize;
        if len < 2 || pos + 2 + len > bytes.len() {
            break;
        }
        if marker == 0xE0 && len >= 16 && bytes[pos + 4..pos + 9] == *b"JFIF\0" {
            let d = dpi.min(u16::MAX as u32) as u16;
            let body = pos + 4;
            bytes[body + 7] = 1;
            bytes[body + 8..body + 10].copy_from_slice(&d.to_be_bytes());
            bytes[body + 10..body + 12].copy_from_slice(&d.to_be_bytes());
            return bytes;
        }
        pos += 2 + len;
    }
    let d = dpi.min(u16::MAX as u32) as u16;
    let mut app0 = Vec::with_capacity(18);
    app0.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
    app0.extend_from_slice(b"JFIF\0");
    app0.extend_from_slice(&[1, 1, 1]);
    app0.extend_from_slice(&d.to_be_bytes());
    app0.extend_from_slice(&d.to_be_bytes());
    app0.extend_from_slice(&[0, 0]);
    let mut out = Vec::with_capacity(bytes.len() + app0.len());
    out.extend_from_slice(&bytes[..2]);
    out.extend_from_slice(&app0);
    out.extend_from_slice(&bytes[2..]);
    out
}

fn dpi_to_ppm(dpi: u32) -> u32 {
    ((dpi as f64 / 0.0254).round() as u32).max(1)
}

fn png_with_phys(png: Vec<u8>, dpi: u32) -> Vec<u8> {
    const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if png.len() < 33 || &png[..8] != SIGNATURE {
        return png;
    }
    let ppm = dpi_to_ppm(dpi);
    let mut data = [0u8; 9];
    data[..4].copy_from_slice(&ppm.to_be_bytes());
    data[4..8].copy_from_slice(&ppm.to_be_bytes());
    data[8] = 1;
    let mut out = Vec::with_capacity(png.len() + 21);
    out.extend_from_slice(&png[..33]);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(b"pHYs");
    out.extend_from_slice(&data);
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(b"pHYs");
    hasher.update(&data);
    out.extend_from_slice(&hasher.finalize().to_be_bytes());
    let mut pos = 33usize;
    while pos + 8 <= png.len() {
        let len = u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]]) as usize;
        let Some(end) = pos.checked_add(12).and_then(|e| e.checked_add(len)) else {
            out.extend_from_slice(&png[pos..]);
            break;
        };
        if end > png.len() {
            out.extend_from_slice(&png[pos..]);
            break;
        }
        if &png[pos + 4..pos + 8] != b"pHYs" {
            out.extend_from_slice(&png[pos..end]);
        }
        pos = end;
    }
    out
}

fn bmp_with_ppm(mut bytes: Vec<u8>, dpi: u32) -> Vec<u8> {
    if bytes.len() < 54 || &bytes[0..2] != b"BM" {
        return bytes;
    }
    let bi_size = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]) as usize;
    if bi_size < 40 {
        return bytes;
    }
    let Some(end) = 14usize.checked_add(bi_size) else {
        return bytes;
    };
    if end > bytes.len() {
        return bytes;
    }
    let ppm = dpi_to_ppm(dpi) as i32;
    bytes[38..42].copy_from_slice(&ppm.to_le_bytes());
    bytes[42..46].copy_from_slice(&ppm.to_le_bytes());
    bytes
}

type AppendJpeg = unsafe extern "C" fn(*mut std::ffi::c_void, *const u8, usize) -> i32;

extern "C" {
    fn sm_jpegli(
        data: *const u8, width: u32, height: u32, channels: u32, quality: u32,
        baseline: u32, icc: *const u8, icc_len: usize, exif: *const u8, exif_len: usize,
        output: *mut std::ffi::c_void, append: AppendJpeg,
    ) -> i32;
}

// Return on allocation failure. No panic or unwinding across the C ABI.
unsafe extern "C" fn append_jpeg(out: *mut std::ffi::c_void, data: *const u8, len: usize) -> i32 {
    // SAFETY: sm_jpegli calls this synchronously with a live exclusive Vec
    // and at most one initialized block of its own disjoint destination buffer.
    let bytes = unsafe { &mut *out.cast::<Vec<u8>>() };
    if bytes.try_reserve(len).is_err() {
        return 0;
    }
    bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(data, len) });
    1
}

fn encode_jpeg_to_vec(
    img: &image::DynamicImage, quality: u8, baseline: bool,
    icc: Option<&[u8]>, exif: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let owned;
    let (data, channels, profile) = if let Some(gray) = img.as_luma8() {
        (gray.as_raw(), 1, gray_compatible_icc(icc))
    } else {
        let rgb = if let Some(rgb) = img.as_rgb8() {
            rgb
        } else {
            owned = img.to_rgb8();
            &owned
        };
        (rgb.as_raw(), 3, rgb_compatible_icc(icc))
    };
    let (w, h) = (img.width(), img.height());
    anyhow::ensure!((1..=65535).contains(&w) && (1..=65535).contains(&h), "invalid JPEG dimensions");
    let profile = profile.filter(|p| p.len() <= MAX_JPEG_ICC_PROFILE).unwrap_or_default();
    let mut app1 = Vec::new();
    if let Some(blob) = exif.filter(|b| !b.is_empty() && b.len() <= MAX_JPEG_EXIF_BLOB) {
        app1.extend_from_slice(JPEG_EXIF_HEADER);
        app1.extend_from_slice(blob);
    }
    let mut bytes = Vec::<u8>::new();
    // SAFETY: packed L8/RGB8 covers w*h*channels bytes. All inputs live for
    // the synchronous call. The native side never retains pointers on return.
    let ok = unsafe {
        sm_jpegli(
            data.as_ptr(), w, h, channels, quality.clamp(1, 100).into(), u32::from(baseline),
            profile.as_ptr(), profile.len(), app1.as_ptr(), app1.len(),
            std::ptr::addr_of_mut!(bytes).cast(), append_jpeg,
        )
    };
    anyhow::ensure!(ok == 1 && !bytes.is_empty(), "JPEG encoding failed");
    Ok(bytes)
}

fn webp_encode(enc: webp::Encoder<'_>, quality: f32, lossless: bool) -> Result<webp::WebPMemory> {
    if lossless {
        Ok(enc.encode_lossless())
    } else {
        enc.encode_simple(false, quality)
            .map_err(|e| anyhow::anyhow!("{}", msg().err_webp.replacen("{:?}", &format!("{:?}", e), 1)))
    }
}

fn encode_webp_to_vec(img: &image::DynamicImage, quality: u8, lossless: bool, icc: Option<&[u8]>, exif: Option<&[u8]>) -> Result<Vec<u8>> {
    let (w, h) = (img.width(), img.height());
    let q = quality.clamp(1, 100) as f32;
    let data = if let Some(rgb) = img.as_rgb8() {
        webp_encode(webp::Encoder::from_rgb(rgb.as_raw(), w, h), q, lossless)?
    } else if img.color().has_alpha() {
        let owned;
        let rgba_img: &image::RgbaImage = if let Some(rgba) = img.as_rgba8() {
            rgba
        } else {
            owned = img.to_rgba8();
            &owned
        };
        webp_encode(webp::Encoder::from_rgba(rgba_img, w, h), q, lossless)?
    } else {
        let rgb = img.to_rgb8();
        webp_encode(webp::Encoder::from_rgb(&rgb, w, h), q, lossless)?
    };
    let bytes = data.to_vec();
    let icc = rgb_compatible_icc(icc);
    let has_icc = icc.is_some();
    let has_exif = exif.is_some_and(|e| !e.is_empty());
    if has_icc || has_exif {
        webp_embed_metadata(bytes, icc, exif, w, h)
    } else {
        Ok(bytes)
    }
}

struct AvifEncoderGuard(*mut avifEncoder);

impl Drop for AvifEncoderGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { avifEncoderDestroy(self.0) };
        }
    }
}

struct AvifImageGuard(*mut avifImage);

impl Drop for AvifImageGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { avifImageDestroy(self.0) };
        }
    }
}

fn encode_avif_to_vec(img: &image::DynamicImage, quality: u8, icc: Option<&[u8]>, exif: Option<&[u8]>) -> Result<Vec<u8>> {
    let q = quality.clamp(1, 100) as i32;
    if img.color().has_alpha() {
        let owned;
        let rgba: &image::RgbaImage = if let Some(rgba) = img.as_rgba8() {
            rgba
        } else {
            owned = img.to_rgba8();
            &owned
        };
        let (w, h) = (rgba.width(), rgba.height());
        encode_avif_raw(rgba.as_raw(), w, h, avifRGBFormat_AVIF_RGB_FORMAT_RGBA, 4, q, icc, exif)
    } else {
        let owned;
        let rgb: &image::RgbImage = if let Some(rgb) = img.as_rgb8() {
            rgb
        } else {
            owned = img.to_rgb8();
            &owned
        };
        let (w, h) = (rgb.width(), rgb.height());
        encode_avif_raw(rgb.as_raw(), w, h, avifRGBFormat_AVIF_RGB_FORMAT_RGB, 3, q, icc, exif)
    }
}

extern "C" {
    fn svt_av1_set_log_callback(
        cb: Option<unsafe extern "C" fn(*mut libc::c_void, libc::c_int, *const libc::c_char, *const libc::c_char, *mut libc::c_char)>,
        ctx: *mut libc::c_void,
    );
}

unsafe extern "C" fn noop_svt_log(
    _ctx: *mut libc::c_void,
    _level: libc::c_int,
    _tag: *const libc::c_char,
    _fmt: *const libc::c_char,
    _args: *mut libc::c_char,
) {
}

static SVT_LOG_INIT: std::sync::OnceLock<()> = std::sync::OnceLock::new();

pub(crate) fn avx2_available() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        std::arch::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        true
    }
}

fn valid_avif_output(output: &avifRWData) -> bool {
    !output.data.is_null() && (1..=isize::MAX as usize).contains(&output.size)
}

#[allow(clippy::too_many_arguments)]
fn encode_avif_raw(
    pixels: &[u8],
    w: u32,
    h: u32,
    format: avifRGBFormat,
    channels: u32,
    quality: i32,
    icc: Option<&[u8]>,
    exif: Option<&[u8]>,
) -> Result<Vec<u8>> {
    if !avx2_available() {
        anyhow::bail!("{}", msg().warn_avif_no_avx2);
    }
    unsafe {
        SVT_LOG_INIT.get_or_init(|| {
            svt_av1_set_log_callback(Some(noop_svt_log), std::ptr::null_mut());
        });
        let encoder = avifEncoderCreate();
        if encoder.is_null() {
            anyhow::bail!("{}", msg().err_avif.replacen("{}", "avifEncoderCreate returned NULL", 1));
        }
        let encoder = AvifEncoderGuard(encoder);
        (*encoder.0).codecChoice = avifCodecChoice_AVIF_CODEC_CHOICE_SVT;
        (*encoder.0).speed = 8;
        (*encoder.0).quality = quality;
        (*encoder.0).qualityAlpha = quality.max(90);
        (*encoder.0).maxThreads = avif_threads() as i32;

        let image = avifImageCreate(w, h, 8, avifPixelFormat_AVIF_PIXEL_FORMAT_YUV420);
        if image.is_null() {
            anyhow::bail!("{}", msg().err_avif.replacen("{}", "avifImageCreate returned NULL", 1));
        }
        let image = AvifImageGuard(image);
        (*image.0).yuvRange = avifRange_AVIF_RANGE_FULL;
        (*image.0).colorPrimaries = AVIF_COLOR_PRIMARIES_BT709 as u16;
        (*image.0).transferCharacteristics = AVIF_TRANSFER_CHARACTERISTICS_SRGB as u16;
        (*image.0).matrixCoefficients = AVIF_MATRIX_COEFFICIENTS_BT601 as u16;

        if let Some(profile) = rgb_compatible_icc(icc) {
            let res = avifImageSetProfileICC(image.0, profile.as_ptr(), profile.len());
            if res != avifResult_AVIF_RESULT_OK {
                anyhow::bail!("{}", msg().err_avif.replacen("{}", &format!("avifImageSetProfileICC: {}", res), 1));
            }
        }
        if let Some(blob) = exif.filter(|e| !e.is_empty()) {
            let res = avifImageSetMetadataExif(image.0, blob.as_ptr(), blob.len());
            if res != avifResult_AVIF_RESULT_OK {
                anyhow::bail!("{}", msg().err_avif.replacen("{}", &format!("avifImageSetMetadataExif: {}", res), 1));
            }
        }

        let mut rgb = std::mem::zeroed::<avifRGBImage>();
        avifRGBImageSetDefaults(&mut rgb, image.0);
        rgb.format = format;
        rgb.depth = 8;
        rgb.pixels = pixels.as_ptr().cast_mut();
        rgb.rowBytes = w * channels;

        let res = avifImageRGBToYUV(image.0, &rgb);
        if res != avifResult_AVIF_RESULT_OK {
            anyhow::bail!("{}", msg().err_avif.replacen("{}", &format!("avifImageRGBToYUV: {}", res), 1));
        }

        let res = avifEncoderAddImage(encoder.0, image.0, 1, avifAddImageFlag_AVIF_ADD_IMAGE_FLAG_SINGLE as u32);
        if res != avifResult_AVIF_RESULT_OK {
            anyhow::bail!("{}", msg().err_avif.replacen("{}", &format!("avifEncoderAddImage: {}", res), 1));
        }

        let mut output = std::mem::zeroed::<avifRWData>();
        let res = avifEncoderFinish(encoder.0, &mut output);
        let result = if res != avifResult_AVIF_RESULT_OK {
            Err(anyhow::anyhow!("{}", msg().err_avif.replacen("{}", &format!("avifEncoderFinish: {}", res), 1)))
        } else if !valid_avif_output(&output) {
            Err(anyhow::anyhow!("{}", msg().err_avif.replacen("{}", "avifEncoderFinish: invalid output", 1)))
        } else {
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(output.size).map(|()| {
                bytes.extend_from_slice(std::slice::from_raw_parts(output.data, output.size));
                bytes
            }).map_err(anyhow::Error::from)
        };
        avifRWDataFree(&mut output);
        result
    }
}

const PNG_FAST_PRESET_MIN_PX: u64 = 8_000_000;

fn png_preset_for(width: u32, height: u32) -> u8 {
    if width as u64 * height as u64 > PNG_FAST_PRESET_MIN_PX {
        0
    } else {
        1
    }
}

fn encode_png_to_vec(img: &image::DynamicImage, icc: Option<&[u8]>, exif: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut buf);
    let icc = if matches!(
        img.color(),
        image::ColorType::L8 | image::ColorType::L16 | image::ColorType::La8 | image::ColorType::La16
    ) {
        gray_compatible_icc(icc)
    } else {
        rgb_compatible_icc(icc)
    };
    if let Some(profile) = icc {
        if !profile.is_empty() {
            image::ImageEncoder::set_icc_profile(&mut encoder, profile.to_vec())?;
        }
    }
    img.write_with_encoder(encoder).context(msg().err_png)?;
    let preset = png_preset_for(img.width(), img.height());
    let optimized = oxipng::optimize_from_memory(&buf, &oxipng::Options::from_preset(preset))
        .map_err(|e| anyhow::anyhow!("{}", msg().err_oxipng.replacen("{}", &e.to_string(), 1)))?;
    if let Some(blob) = exif.filter(|e| !e.is_empty()) {
        return Ok(png_embed_exif(optimized, blob));
    }
    Ok(optimized)
}

// Native Windows display scales, plus tiny icons and intermediate high-DPI sizes.
const ICO_SIZES: &[u32] = &[8, 16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 128, 192, 256];

fn ico_dib(pixels: &[u8], side: u32) -> Result<Vec<u8>> {
    anyhow::ensure!((1..256).contains(&side), "{}", msg().err_ico_entry);
    let width = side as usize;
    let row_bytes = width * 4;
    let mask_stride = width.div_ceil(32) * 4;
    anyhow::ensure!(pixels.len() == row_bytes * width, "{}", msg().err_ico_entry);

    const HEADER: usize = 40;
    let len = HEADER + pixels.len() + mask_stride * width;
    let mut dib = Vec::new();
    dib.try_reserve_exact(len).context(msg().err_ico_entry)?;
    dib.resize(len, 0);
    dib[..4].copy_from_slice(&(HEADER as u32).to_le_bytes());
    dib[4..8].copy_from_slice(&side.to_le_bytes());
    dib[8..12].copy_from_slice(&(2 * side).to_le_bytes());
    dib[12..14].copy_from_slice(&1u16.to_le_bytes());
    dib[14..16].copy_from_slice(&32u16.to_le_bytes());
    dib[20..24].copy_from_slice(&(pixels.len() as u32).to_le_bytes());

    let (bgra, mask) = dib[HEADER..].split_at_mut(pixels.len());
    for (y, row) in pixels.rchunks_exact(row_bytes).enumerate() {
        for (x, &[r, g, b, a]) in row.as_chunks::<4>().0.iter().enumerate() {
            let i = y * row_bytes + x * 4;
            bgra[i..i + 4].copy_from_slice(&[b, g, r, a]);
            if a == 0 {
                mask[y * mask_stride + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    Ok(dib)
}

fn encode_ico_to_vec(img: &image::DynamicImage) -> Result<Vec<u8>> {
    use image::codecs::ico::{IcoEncoder, IcoFrame};
    let side = img.width().max(img.height()).clamp(1, 256);
    // Downsample a large source once. Preserve the aspect ratio on a transparent square.
    let (w, h) = crate::contain_fit_dims(img.width(), img.height(), side, side);
    let fitted = if (w, h) == (img.width(), img.height()) {
        img.to_rgba8()
    } else {
        // The pipeline grew the source permit via output_encode_need.
        let color = img.color();
        crate::check_resize_target(img.width(), img.height(), w, h,
            color.bytes_per_pixel().into(), color.has_alpha(), &mut None)?;
        crate::resize_for_canvas(img, w, h)?.into_rgba8()
    };
    let mut square = image::RgbaImage::new(side, side);
    let x = i64::from((side - fitted.width()) / 2);
    let y = i64::from((side - fitted.height()) / 2);
    image::imageops::replace(&mut square, &fitted, x, y);
    drop(fitted);
    let square = image::DynamicImage::ImageRgba8(square);
    let mut frames = Vec::new();
    for size in ICO_SIZES.iter().copied().take_while(|&s| s < side).chain([side]) {
        let smaller;
        let pixels = if size == side {
            square.as_bytes()
        } else {
            smaller = crate::resize_for_canvas(&square, size, size)?;
            smaller.as_bytes()
        };
        let rgba = image::ExtendedColorType::Rgba8;
        let frame = if size == 256 {
            IcoFrame::as_png(pixels, size, size, rgba)
        } else {
            IcoFrame::with_encoded(ico_dib(pixels, size)?, size, size, rgba)
        };
        frames.push(frame.context(msg().err_ico_entry)?);
    }
    let mut buf = Vec::new();
    IcoEncoder::new(&mut buf).encode_images(&frames).context(msg().err_ico_write)?;
    let directory = buf.get_mut(6..6 + 16 * frames.len()).context(msg().err_ico_write)?;
    for entry in directory.as_chunks_mut::<16>().0 {
        entry[4..6].copy_from_slice(&1u16.to_le_bytes());
    }
    Ok(buf)
}

fn rgb_compatible_icc(icc: Option<&[u8]>) -> Option<&[u8]> {
    icc.filter(|p| p.len() >= 128 && &p[16..20] == b"RGB ")
}

fn gray_compatible_icc(icc: Option<&[u8]>) -> Option<&[u8]> {
    icc.filter(|p| p.len() >= 128 && &p[16..20] == b"GRAY")
}

fn encode_tiff_to_vec(img: &image::DynamicImage, icc: Option<&[u8]>, dpi: Option<u32>) -> Result<Vec<u8>> {
    use image::DynamicImage::*;
    use tiff::encoder::colortype::{Gray8, Gray16, RGB8, RGB16, RGBA8, RGBA16};

    let (w, h) = (img.width(), img.height());
    let rgb = rgb_compatible_icc(icc);
    match img {
        ImageLuma8(g) => encode_tiff::<Gray8>(w, h, g, gray_compatible_icc(icc), dpi),
        ImageLuma16(g) => encode_tiff::<Gray16>(w, h, g, gray_compatible_icc(icc), dpi),
        ImageRgb8(p) => encode_tiff::<RGB8>(w, h, p, rgb, dpi),
        ImageRgb16(p) => encode_tiff::<RGB16>(w, h, p, rgb, dpi),
        ImageRgba8(p) => encode_tiff::<RGBA8>(w, h, p, rgb, dpi),
        ImageRgba16(p) => encode_tiff::<RGBA16>(w, h, p, rgb, dpi),
        ImageLumaA8(_) => encode_tiff::<RGBA8>(w, h, &img.to_rgba8(), rgb, dpi),
        _ => encode_tiff::<RGBA16>(w, h, &img.to_rgba16(), rgb, dpi),
    }
}

fn encode_qoi_to_vec(img: &image::DynamicImage) -> Result<Vec<u8>> {
    let rgba = img.to_rgba8();
    let w = rgba.width();
    let h = rgba.height();
    qoi::encode_to_vec(rgba.into_raw(), w, h).context(msg().err_qoi)
}

fn encode_bmp_to_vec(img: &image::DynamicImage) -> Result<Vec<u8>> {
    let mut buf = std::io::Cursor::new(Vec::new());
    // BMP has no gray+alpha mode. Replicate gray and keep the alpha byte.
    if img.as_luma_alpha8().is_some() {
        img.to_rgba8().write_to(&mut buf, image::ImageFormat::Bmp)?;
    } else {
        img.write_to(&mut buf, image::ImageFormat::Bmp)?;
    }
    Ok(buf.into_inner())
}

fn encode_gif_to_vec(img: &image::DynamicImage) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    // GIF needs RGB/RGBA even when --bw or a grayscale input produces L8/LA8.
    let mut encoder = image::codecs::gif::GifEncoder::new(&mut buf);
    if let Some(rgb) = img.as_rgb8() {
        encoder.encode(rgb, img.width(), img.height(), image::ExtendedColorType::Rgb8)?;
    } else {
        encoder.encode_frame(image::Frame::new(img.to_rgba8()))?;
    }
    drop(encoder);
    Ok(buf)
}

struct JxlEncoderGuard(*mut JxlEncoder);

impl Drop for JxlEncoderGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { JxlEncoderDestroy(self.0) };
        }
    }
}

struct JxlRunnerGuard(*mut libc::c_void);

impl Drop for JxlRunnerGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { JxlThreadParallelRunnerDestroy(self.0) };
        }
    }
}

fn jxl_output_complete(status: JxlEncoderStatus, written: usize) -> Result<bool> {
    if status == JxlEncoderStatus_JXL_ENC_SUCCESS {
        return Ok(true);
    }
    if status == JxlEncoderStatus_JXL_ENC_NEED_MORE_OUTPUT && written != 0 {
        return Ok(false);
    }
    anyhow::bail!("JXL encode failed: JxlEncoderProcessOutput: {status}, bytes: {written}")
}

#[allow(clippy::too_many_arguments)]
fn encode_jxl_raw(raw: &[u8], w: u32, h: u32, channels: u32, quality: u8, lossless: bool, icc: Option<&[u8]>, exif: Option<&[u8]>) -> Result<Vec<u8>> {
    // libjxl maps quality 100 to distance zero. It requires the lossless
    // frame flag and original profile to be selected together for that case.
    let lossless = lossless || quality == 100;
    unsafe {
        let enc_ptr = JxlEncoderCreate(std::ptr::null());
        if enc_ptr.is_null() {
            anyhow::bail!("JXL encode failed: JxlEncoderCreate returned NULL");
        }
        let runner_ptr = JxlThreadParallelRunnerCreate(std::ptr::null(), avif_threads());
        if runner_ptr.is_null() {
            JxlEncoderDestroy(enc_ptr);
            anyhow::bail!("JXL encode failed: JxlThreadParallelRunnerCreate returned NULL");
        }
        let runner = JxlRunnerGuard(runner_ptr);
        let enc = JxlEncoderGuard(enc_ptr);

        let res = JxlEncoderSetParallelRunner(enc.0, Some(JxlThreadParallelRunner), runner.0);
        if res != JxlEncoderStatus_JXL_ENC_SUCCESS {
            anyhow::bail!("JXL encode failed: JxlEncoderSetParallelRunner: {}", res);
        }

        let mut info = std::mem::zeroed::<JxlBasicInfo>();
        JxlEncoderInitBasicInfo(&mut info);
        info.xsize = w;
        info.ysize = h;
        if lossless {
            info.uses_original_profile = JXL_TRUE as libc::c_int;
        }
        if channels == 1 {
            info.num_color_channels = 1;
        } else if channels == 4 {
            info.num_extra_channels = 1;
            info.alpha_bits = 8;
        }
        let res = JxlEncoderSetBasicInfo(enc.0, &info);
        if res != JxlEncoderStatus_JXL_ENC_SUCCESS {
            anyhow::bail!("JXL encode failed: JxlEncoderSetBasicInfo: {}", res);
        }

        if let Some(profile) = icc.filter(|p| !p.is_empty()) {
            let res = JxlEncoderSetICCProfile(enc.0, profile.as_ptr(), profile.len());
            if res != JxlEncoderStatus_JXL_ENC_SUCCESS {
                anyhow::bail!("JXL encode failed: JxlEncoderSetICCProfile: {}", res);
            }
        }

        let frame_settings = JxlEncoderFrameSettingsCreate(enc.0, std::ptr::null());
        if frame_settings.is_null() {
            anyhow::bail!("JXL encode failed: JxlEncoderFrameSettingsCreate returned NULL");
        }
        if lossless {
            let res = JxlEncoderSetFrameLossless(frame_settings, JXL_TRUE as libc::c_int);
            if res != JxlEncoderStatus_JXL_ENC_SUCCESS {
                anyhow::bail!("JXL encode failed: JxlEncoderSetFrameLossless: {}", res);
            }
        } else {
            // Effort controls the search cost independently of the requested
            // perceptual distance. Leave lossless on its original compression preset.
            let res = JxlEncoderFrameSettingsSetOption(
                frame_settings,
                JxlEncoderFrameSettingId_JXL_ENC_FRAME_SETTING_EFFORT,
                5,
            );
            if res != JxlEncoderStatus_JXL_ENC_SUCCESS {
                anyhow::bail!("JXL encode failed: setting effort: {}", res);
            }
            let distance = JxlEncoderDistanceFromQuality(quality.clamp(1, 100) as f32);
            let res = JxlEncoderSetFrameDistance(frame_settings, distance);
            if res != JxlEncoderStatus_JXL_ENC_SUCCESS {
                anyhow::bail!("JXL encode failed: JxlEncoderSetFrameDistance: {}", res);
            }
        }

        if let Some(blob) = exif.filter(|e| !e.is_empty()) {
            let res = JxlEncoderUseBoxes(enc.0);
            if res != JxlEncoderStatus_JXL_ENC_SUCCESS {
                anyhow::bail!("JXL encode failed: JxlEncoderUseBoxes: {}", res);
            }
            let box_type: [libc::c_char; 4] = [b'E' as libc::c_char, b'x' as libc::c_char, b'i' as libc::c_char, b'f' as libc::c_char];
            let mut payload = Vec::with_capacity(4 + blob.len());
            payload.extend_from_slice(&0u32.to_be_bytes());
            payload.extend_from_slice(blob);
            let res = JxlEncoderAddBox(enc.0, &box_type, payload.as_ptr(), payload.len(), 0);
            if res != JxlEncoderStatus_JXL_ENC_SUCCESS {
                anyhow::bail!("JXL encode failed: JxlEncoderAddBox: {}", res);
            }
            JxlEncoderCloseBoxes(enc.0);
        }

        let pixel_format = JxlPixelFormat {
            num_channels: channels,
            data_type: JxlDataType_JXL_TYPE_UINT8,
            endianness: JxlEndianness_JXL_NATIVE_ENDIAN,
            align: 0,
        };
        let res = JxlEncoderAddImageFrame(frame_settings, &pixel_format, raw.as_ptr() as *const libc::c_void, raw.len());
        if res != JxlEncoderStatus_JXL_ENC_SUCCESS {
            anyhow::bail!("JXL encode failed: JxlEncoderAddImageFrame: {}", res);
        }

        JxlEncoderCloseInput(enc.0);

        let mut output: Vec<u8> = Vec::new();
        let mut chunk = 64 * 1024usize;
        loop {
            let offset = output.len();
            output.try_reserve(chunk)?;
            output.resize(offset + chunk, 0);
            let mut next_out = output.as_mut_ptr().add(offset);
            let mut avail_out = chunk;
            let res = JxlEncoderProcessOutput(enc.0, &mut next_out, &mut avail_out);
            let written = chunk.checked_sub(avail_out)
                .ok_or_else(|| anyhow::anyhow!("JxlEncoderProcessOutput: invalid buffer size"))?;
            output.truncate(offset + written);
            if jxl_output_complete(res, written)? {
                break;
            }
            chunk = chunk.saturating_mul(2).min(16 * 1024 * 1024);
        }
        Ok(output)
    }
}

fn encode_jxl_to_vec(img: &image::DynamicImage, quality: u8, lossless: bool, icc: Option<&[u8]>, exif: Option<&[u8]>) -> Result<Vec<u8>> {
    if let Some(gray) = img.as_luma8() {
        return encode_jxl_raw(gray.as_raw(), gray.width(), gray.height(), 1, quality, lossless, gray_compatible_icc(icc), exif);
    }
    if let Some(rgb) = img.as_rgb8() {
        return encode_jxl_raw(rgb.as_raw(), rgb.width(), rgb.height(), 3, quality, lossless, rgb_compatible_icc(icc), exif);
    }
    let owned;
    let rgba_img: &image::RgbaImage = if let Some(rgba) = img.as_rgba8() {
        rgba
    } else {
        owned = img.to_rgba8();
        &owned
    };
    encode_jxl_raw(rgba_img.as_raw(), rgba_img.width(), rgba_img.height(), 4, quality, lossless, rgb_compatible_icc(icc), exif)
}

pub(crate) fn encode_pdf_jpeg(img: &image::DynamicImage, quality: u8, baseline: bool) -> Result<Vec<u8>> {
    encode_jpeg_to_vec(img, quality, baseline, None, None)
}

#[cfg(test)]
mod tests {
    use super::{avifCodecVersions, avx2_available, encode_avif_to_vec};
    use crate::decode::{decode_avif, is_avif};
    use image::{DynamicImage, Rgba, RgbaImage};

    #[test]
    fn native_encoder_outputs_reject_empty_buffers_and_unknown_status() {
        let mut data = [1u8];
        let mut output = super::avifRWData { data: data.as_mut_ptr(), size: 1 };
        assert!(super::valid_avif_output(&output));
        for n in [0, usize::MAX] {
            output.size = n;
            assert!(!super::valid_avif_output(&output));
        }
        output.size = 1;
        output.data = std::ptr::null_mut();
        assert!(!super::valid_avif_output(&output));
        use super::{jxl_output_complete, JxlEncoderStatus_JXL_ENC_NEED_MORE_OUTPUT as more};
        assert!(jxl_output_complete(super::JxlEncoderStatus_JXL_ENC_SUCCESS, 0).unwrap());
        assert!(!jxl_output_complete(more, 128).unwrap());
        assert!(jxl_output_complete(more, 0).is_err());
        assert!(jxl_output_complete(super::JxlEncoderStatus_JXL_ENC_ERROR, 0).is_err());
        assert!(jxl_output_complete(12345, 99).is_err());
    }

    #[test]
    fn gif_accepts_grayscale_with_and_without_transparency() {
        let gray = DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![25, 200]).unwrap());
        let alpha = DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(2, 1, vec![25, 0, 200, 255]).unwrap());
        for src in [gray, alpha] {
            let bytes = super::encode_gif_to_vec(&src).unwrap();
            let got = image::load_from_memory(&bytes).unwrap().to_rgba8();
            assert_eq!(got.get_pixel(1, 0).0, [200, 200, 200, 255]);
            assert_eq!(got.get_pixel(0, 0)[3], src.to_rgba8().get_pixel(0, 0)[3]);
        }
    }

    #[test]
    fn icon_layers_are_individually_readable_without_stretching() {
        for (w, h) in [(300, 300), (256, 128), (255, 91), (19, 13), (3, 3), (1, 1)] {
            let src = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([22, 33, 99, 255])));
            let bytes = super::encode_ico_to_vec(&src).unwrap();
            let dir = ico::IconDir::read(std::io::Cursor::new(&bytes)).unwrap();
            let sizes: Vec<_> = dir.entries().iter().map(|e| e.width()).collect();
            if w >= 256 {
                assert_eq!(sizes, [8, 16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 128, 192, 256]);
            }
            assert_eq!(sizes.last(), Some(&w.min(256)));
            for (i, entry) in dir.entries().iter().enumerate() {
                assert_eq!(&bytes[10 + 16 * i..12 + 16 * i], &[1, 0]);
                assert_eq!(entry.bits_per_pixel(), 32);
                assert_eq!(entry.is_png(), entry.width() == 256);
                assert_eq!(entry.decode().unwrap().height(), entry.width());
            }
            let got = crate::decode::decode_with_limits(&bytes).unwrap().0.to_rgba8();
            assert_eq!(got.dimensions(), (w.min(256), w.min(256)));
            assert_eq!(got.get_pixel(0, 0)[3], if w == h { 255 } else { 0 });
        }
    }

    #[test]
    fn icon_dib_preserves_alpha_orientation_and_padded_mask() {
        let mut img = RgbaImage::from_pixel(33, 33, Rgba([23, 45, 67, 255]));
        for (x, a) in [(0, 0), (1, 1), (7, 0), (8, 127), (31, 254), (32, 0)] {
            img.put_pixel(x, 32, Rgba([12, 34, 56, a]));
        }
        img.put_pixel(9, 0, Rgba([98, 76, 54, 0]));
        let dib = super::ico_dib(img.as_raw(), 33).unwrap();
        assert_eq!(&dib[40..48], &[56, 34, 12, 0, 56, 34, 12, 1]);
        let mask = &dib[40 + img.as_raw().len()..];
        assert_eq!(mask.len(), 33 * 8);
        assert_eq!(&mask[..8], &[0x81, 0, 0, 0, 0x80, 0, 0, 0]);
        assert_eq!(&mask[32 * 8..], &[0, 0x40, 0, 0, 0, 0, 0, 0]);
        let bytes = super::encode_ico_to_vec(&DynamicImage::ImageRgba8(img.clone())).unwrap();
        assert_eq!(crate::decode::decode_with_limits(&bytes).unwrap().0.to_rgba8(), img);
        assert!(super::ico_dib(&[], 0).is_err());
        assert!(super::ico_dib(&[0; 3], 1).is_err());
        assert!(super::ico_dib(&[], u32::MAX).is_err());
    }

    #[test]
    fn tiff_keeps_16bit_samples_alpha_profile_and_print_resolution() {
        use tiff::decoder::{Decoder, DecodingResult};
        use tiff::tags::Tag;
        let mut icc = [0; 128];
        icc[16..20].copy_from_slice(b"RGB ");
        let pixels = vec![1u16, 304, 500, 3000, 65534, 65535, 32767, 12345];
        let src = DynamicImage::ImageRgba16(image::ImageBuffer::from_raw(2, 1, pixels.clone()).unwrap());
        let bytes = super::encode_tiff_to_vec(&src, Some(&icc), Some(300)).unwrap();
        let mut t = Decoder::new(std::io::Cursor::new(bytes)).unwrap();
        assert_eq!(t.get_tag_u8_vec(Tag::IccProfile).unwrap(), icc);
        assert_eq!(t.get_tag_u16_vec(Tag::BitsPerSample).unwrap(), [16; 4]);
        assert_eq!(t.get_tag_u16_vec(Tag::ExtraSamples).unwrap(), [2]);
        assert_eq!(t.get_tag_u32_vec(Tag::XResolution).unwrap(), [300, 1]);
        assert!(matches!(t.read_image().unwrap(), DecodingResult::U16(p) if p == pixels));
    }

    fn sample_rgba(w: u32, h: u32) -> RgbaImage {
        let mut img = RgbaImage::new(w, h);
        for (x, _y, px) in img.enumerate_pixels_mut() {
            let alpha = if x < w / 2 { 0u8 } else { 255u8 };
            *px = Rgba([200, 30, 30, alpha]);
        }
        img
    }

    #[test]
    fn jxl_quality_100_uses_the_lossless_stream() {
        let rgba = sample_rgba(13, 9);
        let original = image::DynamicImage::ImageRgba8(rgba);
        for img in [
            DynamicImage::ImageLuma8(original.to_luma8()),
            DynamicImage::ImageRgb8(original.to_rgb8()),
            original,
        ] {
            let explicit = super::encode_jxl_to_vec(&img, 85, true, None, None).unwrap();
            let q100 = super::encode_jxl_to_vec(&img, 100, false, None, None).unwrap();
            assert_eq!(q100, explicit);
        }
    }

    #[test]
    fn avif_round_trip_preserves_alpha() {
        let mut versions = [0 as libc::c_char; 256];
        unsafe { avifCodecVersions(&mut versions) };
        let text: Vec<u8> = versions
            .iter()
            .take_while(|c| **c != 0)
            .map(|c| *c as u8)
            .collect();
        eprintln!("libavif codecs: {}", String::from_utf8_lossy(&text));
        if !avx2_available() {
            eprintln!("skipped: this CPU has no AVX2");
            return;
        }
        let img = DynamicImage::ImageRgba8(sample_rgba(64, 64));
        let bytes = encode_avif_to_vec(&img, 80, None, None).expect("AVIF encoding must succeed");
        assert!(is_avif(&bytes), "the encoder output must be an AVIF file");
        let (decoded, _icc, _exif) =
            decode_avif(&bytes, false).expect("our AVIF decoder must read our own encoder output");
        assert!(decoded.color().has_alpha(), "AVIF lost the alpha channel");
        let rgba = decoded.to_rgba8();
        let left = rgba.get_pixel(0, 0).0[3];
        let right = rgba.get_pixel(63, 0).0[3];
        assert!(left < 40, "transparent side must stay transparent, got alpha={left}");
        assert!(right > 215, "opaque side must stay opaque, got alpha={right}");
    }

    #[test]
    #[ignore = "diagnostic: run with SM_CMP_PNG and SM_CMP_AVIF set to the same cut frame"]
    fn avif_matches_png_alpha_map() {
        let png_path = match std::env::var("SM_CMP_PNG") {
            Ok(value) => value,
            Err(_) => return,
        };
        let avif_path = match std::env::var("SM_CMP_AVIF") {
            Ok(value) => value,
            Err(_) => return,
        };
        let png_img = image::open(&png_path)
            .expect("the PNG reference must be readable")
            .to_rgba8();
        let raw = std::fs::read(&avif_path).expect("the AVIF file must be readable");
        let (decoded, _icc, _exif) = decode_avif(&raw, false).expect("the AVIF file must decode");
        let avif_img = decoded.to_rgba8();
        assert_eq!(png_img.dimensions(), avif_img.dimensions(), "size mismatch");

        let (w, h) = png_img.dimensions();
        let total = (w as u64) * (h as u64);
        let mut worst = 0i32;
        let mut sum = 0i64;
        let (mut both_zero, mut png_zero_avif_not, mut png_not_avif_zero) = (0u64, 0u64, 0u64);
        let (mut rgb_under_zero_png, mut rgb_under_zero_avif) = (0u64, 0u64);
        for (p, a) in png_img.pixels().zip(avif_img.pixels()) {
            let diff = (p.0[3] as i32 - a.0[3] as i32).abs();
            if diff > worst {
                worst = diff;
            }
            sum += diff as i64;
            match (p.0[3], a.0[3]) {
                (0, 0) => both_zero += 1,
                (0, _) => png_zero_avif_not += 1,
                (_, 0) => png_not_avif_zero += 1,
                _ => {}
            }
            if p.0[3] == 0 && (p.0[0] != 0 || p.0[1] != 0 || p.0[2] != 0) {
                rgb_under_zero_png += 1;
            }
            if a.0[3] == 0 && (a.0[0] != 0 || a.0[1] != 0 || a.0[2] != 0) {
                rgb_under_zero_avif += 1;
            }
        }
        let lines = vec![
            format!("png={png_path}"),
            format!("avif={avif_path}"),
            format!("size={w}x{h}"),
            format!("alpha |png-avif|: max={worst} mean={:.4}", sum as f64 / total as f64),
            format!("alpha==0 in both: {both_zero}"),
            format!("png alpha==0, avif alpha>0: {png_zero_avif_not}"),
            format!("png alpha>0, avif alpha==0: {png_not_avif_zero}"),
            format!("rgb non-zero under alpha==0 (png): {rgb_under_zero_png}"),
            format!("rgb non-zero under alpha==0 (avif): {rgb_under_zero_avif}"),
        ];
        let path = std::env::temp_dir().join("sm_avif_vs_png.txt");
        let _ = std::fs::write(path, lines.join("\n"));

        assert!(
            png_zero_avif_not * 10 <= total,
            "AVIF reports transparency where the PNG does not in {png_zero_avif_not} of {total} pixels"
        );
        assert!(
            png_not_avif_zero * 10 <= total,
            "AVIF lost transparency in {png_not_avif_zero} of {total} pixels"
        );
    }
}

#[cfg(test)]
mod oxipng_probe {
    use std::time::Instant;

    #[test]
    fn png_preset_threshold() {
        use super::png_preset_for;
        assert_eq!(png_preset_for(1920, 1080), 1);
        assert_eq!(png_preset_for(2000, 2000), 1);
        assert_eq!(png_preset_for(2828, 2828), 1);
        assert_eq!(png_preset_for(2829, 2829), 0);
        assert_eq!(png_preset_for(4096, 3072), 0);
        assert_eq!(png_preset_for(5888, 4416), 0);
    }

    #[test]
    #[ignore = "diagnostic: run with SM_OXIPNG_PROBE set to a semicolon separated PNG list"]
    fn report_oxipng_cost() {
        let list = match std::env::var("SM_OXIPNG_PROBE") {
            Ok(value) if !value.trim().is_empty() => value,
            _ => return,
        };
        let mut lines: Vec<String> = Vec::new();
        for path in list.split(';').map(str::trim).filter(|p| !p.is_empty()) {
            let raw = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(err) => {
                    lines.push(format!("file={path} read_error={err}"));
                    continue;
                }
            };
            let img = match image::load_from_memory(&raw) {
                Ok(img) => img,
                Err(err) => {
                    lines.push(format!("file={path} decode_error={err}"));
                    continue;
                }
            };
            let reference = img.to_rgba8();
            lines.push(format!(
                "file={} px={}x{} source_bytes={}",
                path,
                reference.width(),
                reference.height(),
                raw.len()
            ));

            let (bytes, ms) = encode_png_preset(&img, None);
            lines.push(format!(
                "  image_encoder_only   {ms:>9.0} ms {:>10} B pixels_equal={}",
                bytes.len(),
                pixels_equal(&reference, &bytes)
            ));
            dump(&lines);

            let pixels = reference.width() as usize * reference.height() as usize;
            for preset in [0u8, 1] {
                let (bytes, ms) = encode_png_preset(&img, Some(preset));
                lines.push(format!(
                    "  oxipng_preset_{preset}       {ms:>9.0} ms {:>10} B pixels_equal={}",
                    bytes.len(),
                    pixels_equal(&reference, &bytes)
                ));
                dump(&lines);
            }
            if pixels <= 8_000_000 {
                let (bytes, ms) = encode_png_preset(&img, Some(2));
                lines.push(format!(
                    "  oxipng_preset_2       {ms:>9.0} ms {:>10} B pixels_equal={}",
                    bytes.len(),
                    pixels_equal(&reference, &bytes)
                ));
                dump(&lines);
            } else {
                lines.push(
                    "  oxipng_preset_2       skipped (>8 MP: exceeds 10 min in this probe)"
                        .to_string(),
                );
                dump(&lines);
            }
        }
        dump(&lines);
    }

    fn dump(lines: &[String]) {
        let text = lines.join("\n");
        println!("{text}");
        let _ = std::fs::write(std::env::temp_dir().join("sm_oxipng_probe.txt"), &text);
    }

    fn encode_png_preset(img: &image::DynamicImage, preset: Option<u8>) -> (Vec<u8>, f64) {
        let rgba = img.to_rgba8();
        let mut buf = Vec::new();
        let started = Instant::now();
        let encoder = image::codecs::png::PngEncoder::new(&mut buf);
        image::ImageEncoder::write_image(
            encoder,
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            image::ExtendedColorType::Rgba8,
        )
        .expect("png encode");
        if let Some(preset) = preset {
            buf = oxipng::optimize_from_memory(&buf, &oxipng::Options::from_preset(preset))
                .expect("oxipng optimize");
        }
        (buf, started.elapsed().as_secs_f64() * 1000.0)
    }

    #[test]
    fn jxl_exif_round_trips_through_the_encoder() {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            4,
            4,
            image::Rgb([10, 20, 30]),
        ));
        let blob: &[u8] = b"MM\x00*\x00\x00\x00\x08\x00\x01\x01\x12\x00\x03";
        let jxl = super::encode_jxl_to_vec(&img, 90, false, None, Some(blob)).expect("jxl encode");
        let pos = jxl
            .windows(4)
            .position(|w| w == b"Exif")
            .expect("encoded JXL must carry an Exif box");
        assert_eq!(
            &jxl[pos + 4..pos + 8],
            &0u32.to_be_bytes(),
            "the TIFF offset field is zero; the TIFF header follows it"
        );
        assert_eq!(&jxl[pos + 8..pos + 8 + blob.len()], blob, "the Exif payload must follow the offset");
    }

    #[test]
    fn revision_jxl_large_exif_reads_one_complete_box() {
        let img = image::DynamicImage::new_rgb8(8, 8);
        let mut blob = vec![42; 2 * 1024 * 1024 + 37];
        blob[..8].copy_from_slice(b"MM\x00*\x00\x00\x00\x08");
        let jxl = super::encode_jxl_to_vec(&img, 90, false, None, Some(&blob)).unwrap();
        let begin = jxl.windows(4).position(|w| w == b"Exif").unwrap();
        assert!(crate::decode::jxl_exif(&jxl[..begin + 2048]).is_none());
        assert_eq!(crate::decode::jxl_exif(&jxl).as_deref(), Some(blob.as_slice()));
    }

    #[test]
    fn jxl_exif_is_read_back_by_our_own_reader() {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            4,
            4,
            image::Rgb([10, 20, 30]),
        ));
        let blob: &[u8] = b"MM\x00*\x00\x00\x00\x08\x00\x01\x01\x12\x00\x03";
        let jxl = super::encode_jxl_to_vec(&img, 90, false, None, Some(blob)).expect("jxl encode");
        let decoded = crate::decode::jxl_exif(&jxl).expect("exif must survive the round-trip");
        assert_eq!(decoded, blob);
    }

    fn pixels_equal(reference: &image::RgbaImage, png: &[u8]) -> bool {
        match image::load_from_memory(png) {
            Ok(img) => img.to_rgba8() == *reference,
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod dpi_tests {
    use super::{bmp_with_ppm, dpi_to_ppm, jpeg_with_density, png_with_phys};
    use crate::config_default;

    #[test]
    fn jpeg_density_lands_in_the_jfif_header() {
        let jpeg = vec![0xFF, 0xD8, 0xFF, 0xD9];
        let out = jpeg_with_density(jpeg, 300);
        assert_eq!(&out[..2], &[0xFF, 0xD8]);
        assert_eq!(&out[2..4], &[0xFF, 0xE0]);
        assert_eq!(&out[6..11], b"JFIF\0");
        assert_eq!(out[13], 1, "units must be dots per inch");
        assert_eq!(u16::from_be_bytes([out[14], out[15]]), 300);
        assert_eq!(u16::from_be_bytes([out[16], out[17]]), 300);
        assert_eq!(&out[20..], &[0xFF, 0xD9]);
    }

    #[test]
    fn tiff_writes_resolution_for_gray_alpha() {
        let img = image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_pixel(
            2,
            2,
            image::LumaA([128, 255]),
        ));
        let bytes = super::encode_tiff_to_vec(&img, None, Some(300)).expect("tiff");
        let mut dec = tiff::decoder::Decoder::new(std::io::Cursor::new(bytes)).expect("decoder");
        match dec.get_tag(tiff::tags::Tag::XResolution).expect("xres") {
            tiff::decoder::ifd::Value::Rational(n, d) => {
                assert_eq!(n, 300);
                assert_eq!(d, 1);
            }
            _ => panic!("XResolution must be a RATIONAL"),
        }
        let unit = dec
            .get_tag_u32(tiff::tags::Tag::ResolutionUnit)
            .expect("unit");
        assert_eq!(unit, 2);
    }

    #[test]
    fn color_encoders_discard_incompatible_gray_profiles() {
        use crate::ImageFormat::*;
        use image::DynamicImage;
        let mut c = config_default();
        c.format = Jxl;
        let gray = DynamicImage::new_luma8(16, 16);
        let seed = super::encode_to_vec(&gray, &c, None, None).unwrap();
        let (_, profile, _) = crate::decode::JxlPrepared::prepare(&seed).unwrap().decode(false).unwrap();
        let profile = profile.unwrap();
        assert_eq!(&profile[16..20], b"GRAY");
        for img in [sample_rgb(), DynamicImage::new_rgba8(16, 16), DynamicImage::new_luma_a8(16, 16)] {
            for format in [Jxl, Png, Tiff, Jpeg, WebP, Avif] {
                c.format = format;
                let tagged = super::encode_to_vec(&img, &c, Some(&profile), None).unwrap();
                let plain = super::encode_to_vec(&img, &c, None, None).unwrap();
                let keep = format == Png && img.as_luma_alpha8().is_some();
                assert_eq!(tagged != plain, keep, "{format:?} {:?}", img.color());
            }
        }
    }

    #[test]
    fn dpi_to_ppm_matches_the_spec() {
        assert_eq!(dpi_to_ppm(300), 11811);
        assert_eq!(dpi_to_ppm(150), 5906);
        assert_eq!(dpi_to_ppm(72), 2835);
    }

    #[test]
    fn bmp_ppm_is_written_for_a_print_size() {
        let mut c = config_default();
        c.print_w_cm = Some(20.0);
        c.print_h_cm = Some(10.0);
        c.format = crate::ImageFormat::Bmp;
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            4,
            4,
            image::Rgb([10, 20, 30]),
        ));
        let bytes = super::encode_to_vec(&img, &c, None, None).expect("bmp");
        assert_eq!(&bytes[..2], b"BM");
        let bi_size = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]) as usize;
        assert!(bi_size >= 40, "BITMAPINFOHEADER expected, got {bi_size}");
        assert_eq!(
            i32::from_le_bytes([bytes[38], bytes[39], bytes[40], bytes[41]]),
            11811
        );
        assert_eq!(
            i32::from_le_bytes([bytes[42], bytes[43], bytes[44], bytes[45]]),
            11811
        );
        let decoded = image::load_from_memory(&bytes).expect("bmp decodes");
        assert_eq!((decoded.width(), decoded.height()), (4, 4));
        assert_eq!(decoded.to_rgb8().get_pixel(0, 0).0, [10, 20, 30]);
    }

    #[test]
    fn bmp_is_untouched_without_a_print_size() {
        let mut c = config_default();
        c.format = crate::ImageFormat::Bmp;
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            4,
            4,
            image::Rgb([10, 20, 30]),
        ));
        let plain = super::encode_bmp_to_vec(&img).expect("bmp");
        let bytes = super::encode_to_vec(&img, &c, None, None).expect("bmp");
        assert_eq!(bytes, plain);

        let tmp = std::env::temp_dir().join("sm_bmp_plain_test.bmp");
        let _ = std::fs::remove_file(&tmp);
        img.save_with_format(&tmp, image::ImageFormat::Bmp)
            .expect("save bmp");
        let saved = std::fs::read(&tmp).expect("read bmp");
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(bytes, saved, "the old file path must produce the same bytes");
    }

    #[test]
    fn bmp_with_ppm_ignores_short_and_core_headers() {
        let short = vec![b'B', b'M', 0];
        assert_eq!(bmp_with_ppm(short.clone(), 300), short);

        let mut core = vec![0u8; 64];
        core[..2].copy_from_slice(b"BM");
        core[14..18].copy_from_slice(&12u32.to_le_bytes());
        let before = core.clone();
        assert_eq!(bmp_with_ppm(core, 300), before);
    }

    #[test]
    fn formats_without_a_dpi_field_still_encode_with_a_print_size() {
        let img = sample_rgb();
        let cases: [(crate::ImageFormat, &[u8]); 3] = [
            (crate::ImageFormat::Gif, b"GIF8".as_slice()),
            (crate::ImageFormat::Ico, &[0u8, 0, 1, 0][..]),
            (crate::ImageFormat::Qoi, b"qoif".as_slice()),
        ];
        for (format, magic) in cases {
            let mut c = print_config(format);
            c.print_h_cm = None;
            let bytes = super::encode_to_vec(&img, &c, None, None)
                .unwrap_or_else(|e| panic!("{format:?} must encode with a print size: {e}"));
            assert!(bytes.starts_with(magic), "{format:?} output magic");
        }
    }

    #[test]
    fn png_phys_is_inserted_once() {
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&[0u8; 13]);
        png.extend_from_slice(&[0u8; 4]);
        png.extend_from_slice(&[0, 0, 0, 0]);
        png.extend_from_slice(b"IEND");
        png.extend_from_slice(&[0u8; 4]);
        let out = png_with_phys(png, 300);
        assert_eq!(&out[37..41], b"pHYs");
        assert_eq!(u32::from_be_bytes([out[41], out[42], out[43], out[44]]), 11811);
        assert_eq!(out[49], 1, "unit must be metres");
        let again = png_with_phys(out, 300);
        assert_eq!(again.windows(4).filter(|w| w.starts_with(b"pHYs")).count(), 1);
    }

    fn sample_rgb() -> image::DynamicImage {
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            64,
            64,
            image::Rgb([10, 20, 30]),
        ))
    }

    fn print_config(format: crate::ImageFormat) -> crate::Config {
        let mut c = config_default();
        c.format = format;
        c.print_w_cm = Some(20.0);
        c.dpi = 300;
        c
    }

    fn exif_dpi(blob: &[u8]) -> Option<(u32, u32, u32)> {
        let e = exif::Reader::new().read_raw(blob.to_vec()).ok()?;
        let x = e.get_field(exif::Tag::XResolution, exif::In::PRIMARY)?;
        let y = e.get_field(exif::Tag::YResolution, exif::In::PRIMARY)?;
        let unit = e
            .get_field(exif::Tag::ResolutionUnit, exif::In::PRIMARY)?
            .value
            .get_uint(0)?;
        let rats = |f: &exif::Field| match &f.value {
            exif::Value::Rational(v) => v.first().map(|r| r.num),
            _ => None,
        };
        Some((rats(x)?, rats(y)?, unit))
    }

    fn riff_chunks(bytes: &[u8]) -> Vec<(String, usize, usize)> {
        let mut chunks = Vec::new();
        let mut i = 12usize;
        while i + 8 <= bytes.len() {
            let name = String::from_utf8_lossy(&bytes[i..i + 4]).into_owned();
            let size = u32::from_le_bytes([
                bytes[i + 4],
                bytes[i + 5],
                bytes[i + 6],
                bytes[i + 7],
            ]) as usize;
            let start = i + 8;
            let end = start.saturating_add(size);
            if end > bytes.len() {
                break;
            }
            chunks.push((name, start, end));
            i = end + (size & 1);
        }
        chunks
    }

    fn exif_with_make() -> Vec<u8> {
        let make = b"SmokeCam\0";
        let mut b = Vec::new();
        b.extend_from_slice(b"II\x2a\x00");
        b.extend_from_slice(&8u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&0x010Fu16.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&(make.len() as u32).to_le_bytes());
        b.extend_from_slice(&26u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(make);
        b
    }

    #[test]
    fn webp_print_size_writes_exif_after_the_frame() {
        let img = sample_rgb();
        let c = print_config(crate::ImageFormat::WebP);
        let bytes = super::encode_to_vec(&img, &c, None, None).expect("webp");
        let chunks = riff_chunks(&bytes);
        let names: Vec<&str> = chunks.iter().map(|(n, _, _)| n.as_str()).collect();
        assert_eq!(names.first().copied(), Some("VP8X"));
        let frame = chunks
            .iter()
            .position(|(n, _, _)| n == "VP8 " || n == "VP8L")
            .expect("frame chunk");
        let exif = chunks
            .iter()
            .position(|(n, _, _)| n == "EXIF")
            .expect("exif chunk");
        assert!(frame < exif, "EXIF must follow the frame data: {names:?}");
        let (_, start, end) = chunks[exif];
        assert_eq!(exif_dpi(&bytes[start..end]), Some((300, 300, 2)));
    }

    #[test]
    fn webp_merges_the_print_dpi_into_source_exif() {
        let img = sample_rgb();
        let c = print_config(crate::ImageFormat::WebP);
        let source = exif_with_make();
        let bytes = super::encode_to_vec(&img, &c, None, Some(&source)).expect("webp");
        let chunks = riff_chunks(&bytes);
        let (_, start, end) = *chunks
            .iter()
            .find(|(n, _, _)| n == "EXIF")
            .expect("exif chunk");
        let blob = &bytes[start..end];
        assert_eq!(exif_dpi(blob), Some((300, 300, 2)));
        let e = exif::Reader::new().read_raw(blob.to_vec()).expect("readable");
        let make = e
            .get_field(exif::Tag::Make, exif::In::PRIMARY)
            .expect("Make must survive");
        assert!(make.display_value().to_string().contains("SmokeCam"));
    }


    #[test]
    fn webp_odd_canvas_with_exif_decodes() {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            1181,
            1181,
            image::Rgb([10, 20, 30]),
        ));
        let c = print_config(crate::ImageFormat::WebP);
        let bytes = super::encode_to_vec(&img, &c, None, None).expect("webp");
        image::load_from_memory(&bytes).expect("the image crate must read an odd canvas with EXIF");
    }

    #[test]
    fn webp_print_dpi_file_decodes_with_the_image_crate() {
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            64,
            image::Rgba([10, 20, 30, 255]),
        ));
        let c = print_config(crate::ImageFormat::WebP);
        let bytes = super::encode_to_vec(&img, &c, None, None).expect("webp");
        assert_eq!(bytes[20] & 0x10, 0, "an opaque RGBA source must not set the alpha flag");
        image::load_from_memory(&bytes).expect("the image crate must read our WebP with EXIF");
    }

    #[test]
    fn transparent_webp_keeps_alpha_and_print_dpi() {
        for lossless in [false, true] {
            let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                64,
                64,
                image::Rgba([10, 20, 30, 128]),
            ));
            let mut c = print_config(crate::ImageFormat::WebP);
            c.lossless = lossless;
            let bytes = super::encode_to_vec(&img, &c, None, None).expect("webp");
            assert_ne!(
                bytes[20] & 0x10,
                0,
                "the alpha flag must be set (lossless={lossless})"
            );
            let decoded = image::load_from_memory(&bytes).expect("the file must decode");
            let alpha = decoded.to_rgba8().get_pixel(0, 0).0[3];
            assert!(
                alpha < 255,
                "transparency must survive (lossless={lossless}), got alpha={alpha}"
            );
            let chunks = riff_chunks(&bytes);
            let (_, start, end) = *chunks
                .iter()
                .find(|(n, _, _)| n == "EXIF")
                .expect("exif chunk");
            assert_eq!(exif_dpi(&bytes[start..end]), Some((300, 300, 2)));
        }
    }

    #[test]
    fn jxl_print_size_writes_exif() {
        let img = sample_rgb();
        let c = print_config(crate::ImageFormat::Jxl);
        let bytes = super::encode_to_vec(&img, &c, None, None).expect("jxl");
        let blob = crate::decode::jxl_exif(&bytes).expect("jxl exif");
        assert_eq!(exif_dpi(&blob), Some((300, 300, 2)));
    }

    #[test]
    fn avif_print_size_writes_exif() {
        if !super::avx2_available() {
            return;
        }
        let img = sample_rgb();
        let c = print_config(crate::ImageFormat::Avif);
        let bytes = super::encode_to_vec(&img, &c, None, None).expect("avif");
        let (_, _, exif_off) = crate::decode::decode_avif(&bytes, false).expect("avif decode");
        assert!(exif_off.is_none());
        let (_, _, exif) = crate::decode::decode_avif(&bytes, true).expect("avif decode");
        let blob = exif.expect("avif exif");
        assert_eq!(exif_dpi(&blob), Some((300, 300, 2)));
    }

    #[test]
    fn metadata_formats_stay_clean_without_a_print_size() {
        let img = sample_rgb();
        let mut c = config_default();
        c.format = crate::ImageFormat::WebP;
        let webp = super::encode_to_vec(&img, &c, None, None).expect("webp");
        assert!(!webp.windows(4).any(|w| w == b"EXIF"));

        c.format = crate::ImageFormat::Jxl;
        let jxl = super::encode_to_vec(&img, &c, None, None).expect("jxl");
        assert!(crate::decode::jxl_exif(&jxl).is_none());

        if super::avx2_available() {
            c.format = crate::ImageFormat::Avif;
            let avif = super::encode_to_vec(&img, &c, None, None).expect("avif");
            let (_, _, exif) = crate::decode::decode_avif(&avif, true).expect("avif decode");
            assert!(exif.is_none());
        }
    }

    fn tiff_with_tail_value(total_len: usize) -> Vec<u8> {
        let tail = b"TAIL_OK\0";
        let tail_off = (total_len - tail.len()) as u32;
        let mut b = Vec::with_capacity(total_len);
        b.extend_from_slice(b"II\x2a\x00");
        b.extend_from_slice(&8u32.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        // Make (0x010F) pointing at the tail value.
        b.extend_from_slice(&0x010Fu16.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&(tail.len() as u32).to_le_bytes());
        b.extend_from_slice(&tail_off.to_le_bytes());
        // Orientation (0x0112) = 1.
        b.extend_from_slice(&0x0112u16.to_le_bytes());
        b.extend_from_slice(&3u16.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&[1, 0, 0, 0]);
        b.extend_from_slice(&0u32.to_le_bytes());
        b.resize(tail_off as usize, 0);
        b.extend_from_slice(tail);
        assert_eq!(b.len(), total_len);
        b
    }

    fn jpeg_app1_segments(jpeg: &[u8]) -> Vec<(usize, bool)> {
        let mut out = Vec::new();
        let mut i = 2usize;
        while i + 4 <= jpeg.len() && jpeg[i] == 0xFF {
            let m = jpeg[i + 1];
            if m == 0xFF {
                i += 1;
                continue;
            }
            if m == 0xDA || m == 0xD9 {
                break;
            }
            if m == 0x01 || (0xD0..=0xD7).contains(&m) {
                i += 2;
                continue;
            }
            let len = u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize;
            if len < 2 || i + 2 + len > jpeg.len() {
                break;
            }
            if m == 0xE1 {
                let payload = &jpeg[i + 4..i + 2 + len];
                out.push((payload.len(), payload.starts_with(b"Exif\0\0")));
            }
            i += 2 + len;
        }
        out
    }

    #[test]
    fn jpeg_exif_writes_single_app1_up_to_65527_bytes_and_drops_oversized() {
        let img = sample_rgb();
        let mut c = config_default();
        c.format = crate::ImageFormat::Jpeg;
        c.keep_exif = true;

        for size in [65521usize, 65522, 65527] {
            let blob = tiff_with_tail_value(size);
            let jpeg = super::encode_to_vec(&img, &c, None, Some(&blob)).expect("jpeg");
            assert_eq!(
                jpeg_app1_segments(&jpeg),
                vec![(size + 6, true)],
                "TIFF blob of {size} bytes must fit in a single APP1 segment"
            );
            let parsed = exif::Reader::new()
                .read_from_container(&mut std::io::Cursor::new(&jpeg))
                .expect("independent exif reader must parse tail-referenced TIFF");
            let make = parsed
                .get_field(exif::Tag::Make, exif::In::PRIMARY)
                .expect("Make tag must survive");
            assert!(
                make.display_value().to_string().contains("TAIL_OK"),
                "tail Make value must survive intact"
            );
            let extracted = crate::decode::extract_exif(&jpeg).expect("decode::extract_exif");
            assert_eq!(extracted.len(), size);
        }

        // Oversized (> 65527) blob cannot fit a standard JPEG APP1 and must not emit split markers.
        let oversized = tiff_with_tail_value(65528);
        let jpeg_over = super::encode_to_vec(&img, &c, None, Some(&oversized)).expect("jpeg");
        assert!(
            jpeg_app1_segments(&jpeg_over).is_empty(),
            "oversized EXIF must be dropped cleanly instead of emitting malformed split APP1 markers"
        );
        assert!(image::load_from_memory(&jpeg_over).is_ok());

        // Print-expanded EXIF: fits when <= 65527 after DPI append, cleanly dropped when > 65527
        // while JFIF APP0 still carries the requested print DPI.
        let mut pc = print_config(crate::ImageFormat::Jpeg);
        pc.keep_exif = true;
        let fits_after_dpi = tiff_with_tail_value(65400);
        let jpeg_fit = super::encode_to_vec(&img, &pc, None, Some(&fits_after_dpi)).expect("jpeg");
        let segs_fit = jpeg_app1_segments(&jpeg_fit);
        assert_eq!(segs_fit.len(), 1);
        assert!(segs_fit[0].0 <= 65533 && segs_fit[0].1);
        let parsed_fit = exif::Reader::new()
            .read_from_container(&mut std::io::Cursor::new(&jpeg_fit))
            .expect("print-expanded EXIF within 65527 must remain readable");
        assert_eq!(exif_dpi(parsed_fit.buf()), Some((300, 300, 2)));

        let overflows_after_dpi = tiff_with_tail_value(65510);
        let jpeg_drop =
            super::encode_to_vec(&img, &pc, None, Some(&overflows_after_dpi)).expect("jpeg");
        assert!(
            jpeg_app1_segments(&jpeg_drop).is_empty(),
            "print-expanded EXIF exceeding 65527 must not emit split APP1 markers"
        );
        assert!(
            jpeg_drop.windows(12).any(|w| w.starts_with(b"JFIF\0") && w[7] == 1 && u16::from_be_bytes([w[8], w[9]]) == 300),
            "JFIF APP0 print DPI must remain intact even when oversized EXIF is dropped"
        );
    }

    #[test]
    fn grayscale_outputs_drop_incompatible_rgb_icc_and_encode_jxl_cleanly() {
        // Obtain a real, libjxl-valid sRGB ICC profile in memory (no external fixture dependency).
        let rgb = sample_rgb();
        let mut jxl_cfg = config_default();
        jxl_cfg.format = crate::ImageFormat::Jxl;
        let seed_jxl = super::encode_to_vec(&rgb, &jxl_cfg, None, None).expect("seed jxl");
        let (_, rgb_icc, _) = crate::decode::JxlPrepared::prepare(&seed_jxl)
            .expect("prepare seed jxl")
            .decode(false)
            .expect("decode seed jxl");
        let rgb_icc = rgb_icc.expect("libjxl provides sRGB ICC profile");
        assert_eq!(&rgb_icc[16..20], b"RGB ");

        let luma = image::DynamicImage::ImageLuma8(image::GrayImage::from_pixel(
            16,
            16,
            image::Luma([120]),
        ));
        for format in [
            crate::ImageFormat::Jxl,
            crate::ImageFormat::Png,
            crate::ImageFormat::Tiff,
            crate::ImageFormat::Jpeg,
        ] {
            let mut c = config_default();
            c.format = format;
            c.grayscale = true;
            let bytes = super::encode_to_vec(&luma, &c, Some(&rgb_icc), None)
                .unwrap_or_else(|e| panic!("grayscale {format:?} with RGB ICC must succeed: {e}"));
            assert!(!bytes.is_empty());
            if format == crate::ImageFormat::Jxl {
                let (dec, _, _) = crate::decode::JxlPrepared::prepare(&bytes)
                    .expect("prepare gray jxl")
                    .decode(false)
                    .expect("decode gray jxl");
                assert_eq!(dec.color(), image::ColorType::L8);
            } else {
                let dec = image::load_from_memory(&bytes)
                    .unwrap_or_else(|e| panic!("grayscale {format:?} output must decode: {e}"));
                assert_eq!((dec.width(), dec.height()), (16, 16));
            }
        }
    }

    fn jpeg_app2_icc_chunks(jpeg: &[u8]) -> Vec<(u8, u8, Vec<u8>)> {
        let mut out = Vec::new();
        let mut i = 2usize;
        while i + 4 <= jpeg.len() && jpeg[i] == 0xFF {
            let m = jpeg[i + 1];
            if m == 0xFF {
                i += 1;
                continue;
            }
            if m == 0xDA || m == 0xD9 {
                break;
            }
            if m == 0x01 || (0xD0..=0xD7).contains(&m) {
                i += 2;
                continue;
            }
            let len = u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize;
            if len < 2 || i + 2 + len > jpeg.len() {
                break;
            }
            if m == 0xE2 {
                let payload = &jpeg[i + 4..i + 2 + len];
                if payload.len() >= 14 && &payload[..12] == b"ICC_PROFILE\0" {
                    out.push((payload[12], payload[13], payload[14..].to_vec()));
                }
            }
            i += 2 + len;
        }
        out
    }

    fn jpeg_scan_tail(jpeg: &[u8]) -> &[u8] {
        let mut i = 2usize;
        while i + 4 <= jpeg.len() && jpeg[i] == 0xFF {
            let m = jpeg[i + 1];
            if m == 0xFF {
                i += 1;
                continue;
            }
            if m == 0xDA {
                return &jpeg[i..];
            }
            if m == 0x01 || (0xD0..=0xD7).contains(&m) {
                i += 2;
                continue;
            }
            let len = u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize;
            if len < 2 || i + 2 + len > jpeg.len() {
                break;
            }
            i += 2 + len;
        }
        panic!("no SOS marker found in JPEG");
    }

    fn synthetic_icc(space: &[u8; 4], len: usize) -> Vec<u8> {
        let mut v = vec![0u8; len.max(128)];
        let size = (v.len() as u32).to_be_bytes();
        v[0..4].copy_from_slice(&size);
        v[16..20].copy_from_slice(space);
        v[36..40].copy_from_slice(b"acsp");
        for (idx, b) in v.iter_mut().enumerate().skip(128) {
            *b = ((idx * 31 + 17) & 0xFF) as u8;
        }
        v.truncate(len);
        v
    }

    #[test]
    fn review_grayscale_jpeg_png_full_size_retains_gray_profile() {
        use crate::ImageFormat;
        let gray = synthetic_icc(b"GRAY", 600);
        let mut cfg = config_default();
        cfg.format = ImageFormat::Jpeg;
        let image = image::DynamicImage::ImageLuma8(sample_rgb().to_luma8());
        let jpeg = super::encode_to_vec(&image, &cfg, Some(&gray), None).unwrap();
        assert_eq!(crate::svg_pdf::jpeg_icc(&jpeg).as_ref(), Some(&gray));
        let (pixels, icc, _) = crate::decode::decode_image_profiled(&jpeg, None, None, None, false, false).unwrap();
        assert_eq!(pixels.color(), image::ColorType::L8);
        assert_eq!(icc.as_ref(), Some(&gray));
        cfg.format = ImageFormat::Png;
        let png = super::encode_to_vec(&pixels, &cfg, icc.as_deref(), None).unwrap();
        assert_eq!(crate::decode::decode_with_limits(&png).unwrap().1.as_ref(), Some(&gray));
    }

    #[test]
    fn grayscale_png_and_tiff_reach_jpeg_with_their_own_profile() {
        let gray = synthetic_icc(b"GRAY", 600);
        let mut cfg = config_default();
        let image = image::DynamicImage::ImageLuma8(sample_rgb().to_luma8());
        for format in [crate::ImageFormat::Png, crate::ImageFormat::Tiff] {
            cfg.format = format;
            let source = super::encode_to_vec(&image, &cfg, Some(&gray), None).unwrap();
            let (decoded, icc) = crate::decode::decode_with_limits(&source).unwrap();
            assert_eq!(icc.as_deref(), Some(gray.as_slice()), "{format:?}");
            cfg.format = crate::ImageFormat::Jpeg;
            let jpg = super::encode_to_vec(&decoded, &cfg, icc.as_deref(), None).unwrap();
            assert_eq!(jpeg_app2_icc_chunks(&jpg)[0].2, gray);
        }
    }

    #[test]
    fn jpeg_mode_controls_the_frame_header_in_photos_and_raster_pdfs() {
        let img = sample_rgb();
        let mut cfg = config_default();
        let mut default_bytes = Vec::new();
        for (baseline, progressive, marker) in [(false, false, 0xc2), (false, true, 0xc2), (true, false, 0xc0)] {
            cfg.baseline = baseline;
            cfg.progressive = progressive;
            cfg.format = crate::ImageFormat::Jpeg;
            let jpeg = super::encode_to_vec(&img, &cfg, None, None).unwrap();
            assert_eq!(crate::jpeg_frame_header(&jpeg).unwrap().0, marker);
            if progressive {
                assert_eq!(jpeg, default_bytes);
            } else if !baseline {
                default_bytes = jpeg;
            }
            cfg.format = crate::ImageFormat::Pdf;
            let pdf = super::encode_to_vec(&img, &cfg, None, None).unwrap();
            let start = pdf.windows(2).position(|w| w == [0xff, 0xd8]).unwrap();
            assert_eq!(crate::jpeg_frame_header(&pdf[start..]).unwrap().0, marker);
        }
    }

    #[test]
    fn f07_jpeg_icc_one_based_framing_boundaries_decoders_and_pdf() {
        let img = sample_rgb();
        let mut c = config_default();
        c.format = crate::ImageFormat::Jpeg;
        c.quality = 85;

        // Baseline without ICC: no APP2 markers, reference scan payload & decoded pixels.
        let no_icc = super::encode_to_vec(&img, &c, None, None).expect("jpeg no icc");
        assert!(jpeg_app2_icc_chunks(&no_icc).is_empty());
        let empty_icc = super::encode_to_vec(&img, &c, Some(&[]), None).expect("jpeg empty icc");
        assert_eq!(no_icc, empty_icc);
        let ref_scan = jpeg_scan_tail(&no_icc);
        let ref_pixels = image::load_from_memory(&no_icc).expect("decode ref").to_rgb8();

        // Single-chunk, exact 65519 boundary, 2-chunk (65520), and 3-chunk (150_000).
        for &(len, expected_chunks) in &[
            (548usize, 1usize),
            (super::MAX_JPEG_ICC_CHUNK, 1),
            (super::MAX_JPEG_ICC_CHUNK + 1, 2),
            (150_000, 3),
        ] {
            let profile = synthetic_icc(b"RGB ", len);
            for progressive in [false, true] {
                let mut cfg = c.clone();
                cfg.progressive = progressive;
                let jpeg = super::encode_to_vec(&img, &cfg, Some(&profile), None).expect("jpeg icc");
                let chunks = jpeg_app2_icc_chunks(&jpeg);
                assert_eq!(chunks.len(), expected_chunks, "len={len} prog={progressive}");
                let mut rebuilt = Vec::with_capacity(len);
                for (i, (seq, total, data)) in chunks.iter().enumerate() {
                    assert_eq!(*seq, (i + 1) as u8, "1-based sequence number required");
                    assert_eq!(*total, expected_chunks as u8);
                    assert!(data.len() <= super::MAX_JPEG_ICC_CHUNK);
                    rebuilt.extend_from_slice(data);
                }
                assert_eq!(rebuilt, profile, "independent APP2 reader must reconstruct exact ICC");

                // zune-jpeg independent reconstruction
                let mut zd = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(&jpeg));
                zd.decode_headers().expect("zune headers");
                assert_eq!(
                    zd.icc_profile().as_deref(),
                    Some(profile.as_slice()),
                    "zune-jpeg must reconstruct exact ICC for len={len} prog={progressive}"
                );

                // scaled JPEG IDCT decoder (mozjpeg-sys jdicc.c) reconstruction
                let (_scaled, scaled_icc) =
                    crate::jpeg_dct::decode_scaled_jpeg(&jpeg, 8, 8).expect("scaled decode");
                assert_eq!(
                    scaled_icc.as_deref(),
                    Some(profile.as_slice()),
                    "scaled mozjpeg decoder must reconstruct exact ICC for len={len} prog={progressive}"
                );

                if !progressive {
                    assert_eq!(jpeg_scan_tail(&jpeg), ref_scan, "scan payload must be unchanged");
                    let dec = image::load_from_memory(&jpeg).expect("decode").to_rgb8();
                    assert_eq!(dec.as_raw(), ref_pixels.as_raw(), "decoded pixels must be unchanged");
                }
            }
        }

        // Exact 255-chunk maximum (16,707,345 B) and overflow (16,707,346 B).
        let max_profile = synthetic_icc(b"RGB ", super::MAX_JPEG_ICC_PROFILE);
        let jpeg_max = super::encode_to_vec(&img, &c, Some(&max_profile), None).expect("jpeg max icc");
        let max_chunks = jpeg_app2_icc_chunks(&jpeg_max);
        assert_eq!(max_chunks.len(), 255);
        assert_eq!(max_chunks.first().unwrap().0, 1);
        assert_eq!(max_chunks.last().unwrap().0, 255);
        assert_eq!(max_chunks.last().unwrap().1, 255);
        let rebuilt_max: Vec<u8> = max_chunks.into_iter().flat_map(|(_, _, d)| d).collect();
        assert_eq!(rebuilt_max, max_profile);

        let over_profile = synthetic_icc(b"RGB ", super::MAX_JPEG_ICC_PROFILE + 1);
        let jpeg_over =
            super::encode_to_vec(&img, &c, Some(&over_profile), None).expect("jpeg overflow icc");
        assert!(
            jpeg_app2_icc_chunks(&jpeg_over).is_empty(),
            "unrepresentable >255-chunk ICC must be rejected without partial emission"
        );
        assert_eq!(jpeg_scan_tail(&jpeg_over), ref_scan);

        // Grayscale with compatible GRAY ICC + EXIF + print DPI.
        let gray = image::DynamicImage::ImageLuma8(image::GrayImage::from_pixel(
            16,
            16,
            image::Luma([128]),
        ));
        let gray_icc = synthetic_icc(b"GRAY", 600);
        let exif_blob = tiff_with_tail_value(256);
        let mut pc = print_config(crate::ImageFormat::Jpeg);
        pc.keep_exif = true;
        pc.grayscale = true;
        let gray_jpeg =
            super::encode_to_vec(&gray, &pc, Some(&gray_icc), Some(&exif_blob)).expect("gray jpeg");
        let gray_chunks = jpeg_app2_icc_chunks(&gray_jpeg);
        assert_eq!(gray_chunks.len(), 1);
        assert_eq!((gray_chunks[0].0, gray_chunks[0].1), (1, 1));
        assert_eq!(gray_chunks[0].2, gray_icc);
        assert_eq!(jpeg_app1_segments(&gray_jpeg).len(), 1);
        assert!(gray_jpeg
            .windows(12)
            .any(|w| w.starts_with(b"JFIF\0") && w[7] == 1 && u16::from_be_bytes([w[8], w[9]]) == 300));

        // SVG embedded JPEG ICC extraction -> PDF /ICCBased, vs raster PDF (passes no ICC to the JPEG writer).
        let rgb_icc = synthetic_icc(b"RGB ", 548);
        let embedded_jpg = super::encode_to_vec(&img, &c, Some(&rgb_icc), None).expect("embedded jpg");
        use std::fmt::Write as _;
        let mut b64 = String::new();
        const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        for chunk in embedded_jpg.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = *chunk.get(1).unwrap_or(&0) as u32;
            let b2 = *chunk.get(2).unwrap_or(&0) as u32;
            let n = (b0 << 16) | (b1 << 8) | b2;
            let _ = b64.write_char(B64[((n >> 18) & 63) as usize] as char);
            let _ = b64.write_char(B64[((n >> 12) & 63) as usize] as char);
            let _ = b64.write_char(if chunk.len() > 1 { B64[((n >> 6) & 63) as usize] as char } else { '=' });
            let _ = b64.write_char(if chunk.len() > 2 { B64[(n & 63) as usize] as char } else { '=' });
        }
        let svg_doc = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><image width="16" height="16" href="data:image/jpeg;base64,{b64}"/></svg>"#
        );
        let parsed = crate::decode::parse_svg(svg_doc.as_bytes(), None).expect("parse svg");
        let vec_page = crate::svg_pdf::build_vector_page(&parsed.tree, 16, 16, false)
            .expect("build vector page");
        assert_eq!(vec_page.images.len(), 1);
        assert_eq!(vec_page.images[0].icc.as_deref(), Some(rgb_icc.as_slice()));
        let pdf_buf =
            crate::pdf::page_pdf(crate::pdf::PdfPage::Vector(vec_page)).expect("vector page pdf");
        assert!(
            pdf_buf.windows(b"/ICCBased".len()).any(|w| w == b"/ICCBased"),
            "SVG embedded JPEG with 1-based ICC must emit /ICCBased in vector PDF"
        );

        let mut pdf_cfg = config_default();
        pdf_cfg.format = crate::ImageFormat::Pdf;
        let raster_pdf = super::encode_to_vec(&img, &pdf_cfg, Some(&rgb_icc), None).expect("raster pdf");
        assert!(
            !raster_pdf.windows(b"/ICCBased".len()).any(|w| w == b"/ICCBased"),
            "incomplete synthetic profile without version, class or PCS must be rejected"
        );
    }

}

#[cfg(test)]
mod alpha_diff {
    use std::path::PathBuf;

    #[test]
    #[ignore = "diagnostic: run with SM_ALPHA_DIFF=\"a.png;b.png;out_dir\""]
    fn compare_alpha() {
        let spec = match std::env::var("SM_ALPHA_DIFF") {
            Ok(value) if !value.trim().is_empty() => value,
            _ => return,
        };
        let parts: Vec<&str> = spec.split(';').map(str::trim).filter(|p| !p.is_empty()).collect();
        if parts.len() < 3 {
            println!("usage: SM_ALPHA_DIFF=\"a.png;b.png;out_dir\"");
            return;
        }
        let a = image::open(parts[0]).expect("open A").to_rgba8();
        let b = image::open(parts[1]).expect("open B").to_rgba8();
        assert_eq!((a.width(), a.height()), (b.width(), b.height()), "size mismatch");
        let (w, h) = (a.width() as usize, a.height() as usize);
        let out = PathBuf::from(parts[2]);
        std::fs::create_dir_all(&out).expect("out dir");

        let cell = 256usize;
        let cols = w.div_ceil(cell);
        let rows = h.div_ceil(cell);
        let mut cells = vec![0u64; cols * rows];
        let mut col_sum = vec![0u64; w];
        let mut row_sum = vec![0u64; h];
        let mut heat = vec![0u8; w * h];
        let mut overlay = vec![0u8; w * h * 3];
        let pa = a.as_raw();
        let pb = b.as_raw();
        let mut max = 0u8;
        let mut sum = 0u64;
        let mut over = [0u64; 4];
        let mut fade_out = 0u64;
        let mut fade_in = 0u64;
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, h, 0usize, 0usize);
        for y in 0..h {
            for x in 0..w {
                let index = (y * w + x) * 4;
                let alpha_a = pa[index + 3];
                let alpha_b = pb[index + 3];
                let d = alpha_a.abs_diff(alpha_b);
                sum += d as u64;
                max = max.max(d);
                col_sum[x] += d as u64;
                row_sum[y] += d as u64;
                if d > 0 {
                    over[0] += 1;
                }
                if d > 1 {
                    over[1] += 1;
                }
                if d > 4 {
                    over[2] += 1;
                }
                if d > 16 {
                    over[3] += 1;
                }
                if alpha_a > 200 && alpha_b < 64 {
                    fade_out += 1;
                }
                if alpha_a < 64 && alpha_b > 200 {
                    fade_in += 1;
                }
                if d > 0 {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
                heat[y * w + x] = (d as u32 * 8).min(255) as u8;
                let o = (y * w + x) * 3;
                overlay[o] = alpha_b;
                overlay[o + 1] = alpha_a;
                overlay[o + 2] = (d as u32 * 8).min(255) as u8;
                cells[(y / cell) * cols + (x / cell)] += d as u64;
            }
        }
        let total = (w * h) as u64;
        let mut lines = vec![
            format!("A={}", parts[0]),
            format!("B={}", parts[1]),
            format!("size={w}x{h} pixels={total}"),
            format!(
                "alpha|d|: max={max} mean={:.5} over0={} over1={} over4={} over16={}",
                sum as f64 / total as f64,
                over[0],
                over[1],
                over[2],
                over[3]
            ),
        ];
        if over[0] > 0 {
            lines.push(format!("bbox=({min_x},{min_y})..({max_x},{max_y})"));
        }
        lines.push(format!(
            "mask_flips: A_opaque->B_clear={fade_out} A_clear->B_opaque={fade_in}"
        ));
        let mut order: Vec<usize> = (0..cells.len()).collect();
        order.sort_by_key(|i| std::cmp::Reverse(cells[*i]));
        for (rank, index) in order.iter().take(6).enumerate() {
            if cells[*index] == 0 {
                break;
            }
            let gx = index % cols;
            let gy = index / cols;
            lines.push(format!(
                "hot{rank}: cell=({},{}) side={cell} sum={} center=({},{})",
                gx * cell,
                gy * cell,
                cells[*index],
                gx * cell + cell / 2,
                gy * cell + cell / 2
            ));
            let pad = 512usize;
            let x0 = (gx * cell).saturating_sub(pad);
            let y0 = (gy * cell).saturating_sub(pad);
            let x1 = (gx * cell + cell + pad).min(w);
            let y1 = (gy * cell + cell + pad).min(h);
            let (cw, ch) = ((x1 - x0) as u32, (y1 - y0) as u32);
            for (tag, img) in [("a", &a), ("b", &b)] {
                let crop = image::imageops::crop_imm(img, x0 as u32, y0 as u32, cw, ch).to_image();
                crop.save(out.join(format!("hot{rank}_{tag}_x{x0}_y{y0}.png")))
                    .expect("crop save");
            }
        }
        let stats = |v: &[u64]| -> (u64, u64) {
            let mut s = v.to_vec();
            s.sort_unstable();
            (s[s.len() / 2], s[s.len() * 99 / 100])
        };
        let (col_med, col_p99) = stats(&col_sum);
        let (row_med, row_p99) = stats(&row_sum);
        let mut cols_idx: Vec<usize> = (0..w).collect();
        cols_idx.sort_by_key(|i| std::cmp::Reverse(col_sum[*i]));
        let mut rows_idx: Vec<usize> = (0..h).collect();
        rows_idx.sort_by_key(|i| std::cmp::Reverse(row_sum[*i]));
        lines.push(format!("col_profile: median={col_med} p99={col_p99}"));
        lines.push(format!(
            "col_top10: {}",
            cols_idx
                .iter()
                .take(10)
                .map(|i| format!("x{i}={}", col_sum[*i]))
                .collect::<Vec<_>>()
                .join(" ")
        ));
        lines.push(format!("row_profile: median={row_med} p99={row_p99}"));
        lines.push(format!(
            "row_top10: {}",
            rows_idx
                .iter()
                .take(10)
                .map(|i| format!("y{i}={}", row_sum[*i]))
                .collect::<Vec<_>>()
                .join(" ")
        ));
        let heat_path = out.join("alpha_diff_heat.png");
        image::GrayImage::from_raw(w as u32, h as u32, heat)
            .expect("heat buffer")
            .save(&heat_path)
            .expect("heat save");
        let overlay_path = out.join("alpha_overlay_Rb_Ga_Bdiff.png");
        image::RgbImage::from_raw(w as u32, h as u32, overlay)
            .expect("overlay buffer")
            .save(&overlay_path)
            .expect("overlay save");
        lines.push(format!("heatmap={}", heat_path.display()));
        lines.push(format!("overlay={}", overlay_path.display()));
        let text = lines.join("\n");
        println!("{text}");
        let _ = std::fs::write(std::env::temp_dir().join("sm_alpha_diff.txt"), &text);
    }
}

