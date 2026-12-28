mod common;

use image::{AnimationDecoder, ImageReader, Rgba, RgbaImage};
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};

#[test]
fn subrectangles_restore_previous_and_keep_variable_delays() {
    let s = Sandbox::new();
    {
        let file = fs::File::create(s.0.join("patches.gif")).unwrap();
        let mut writer = gif::Encoder::new(file, 8, 6, &[]).unwrap();
        for (x, y, w, h, delay, r, dispose) in [
            (0, 0, 8, 6, 6, 20, gif::DisposalMethod::Keep),
            (1, 1, 3, 2, 12, 120, gif::DisposalMethod::Previous),
            (6, 2, 2, 2, 23, 240, gif::DisposalMethod::Keep),
        ] {
            let mut px = [r, 30, 40, 255].repeat(usize::from(w * h));
            let mut f = gif::Frame::from_rgba(w, h, &mut px);
            f.left = x;
            f.top = y;
            f.delay = delay;
            f.dispose = dispose;
            writer.write_frame(&f).unwrap();
        }
        writer.into_inner().unwrap();
    }
    let mut previous = "patches.gif";
    for (fmt, file) in [
        ("apng", "composed.png"),
        ("webp", "lossless.webp"),
        ("gif", "again.gif"),
    ] {
        let mut args = vec![previous, "--format", fmt, "--output", file];
        if fmt == "webp" {
            args.push("--animate");
            args.push("--lossless")
        }
        s.run(&args, true);
        let frames = read(&s.0.join(file));
        assert_eq!(frames.len(), 3);
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f.delay().numer_denom_ms(), ([60, 120, 230][i], 1));
            assert_eq!(f.buffer().get_pixel(2, 1)[0], [20, 120, 20][i]);
            assert_eq!(f.buffer().get_pixel(7, 3)[0], [20, 20, 240][i]);
        }
        previous = file;
    }
    let gif = gif::DecodeOptions::new()
        .read_info(fs::File::open(s.0.join(previous)).unwrap())
        .unwrap();
    assert_eq!(gif.repeat(), gif::Repeat::Finite(0));
}

struct Sandbox(PathBuf);
impl Sandbox {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("seamaestro-frames-{:016x}", fastrand::u64(..)));
        fs::create_dir(&path).unwrap();
        let photos = path.join("photos");
        fs::create_dir(&photos).unwrap();
        for (n, r) in [(1, 40), (10, 240), (2, 120)] {
            let mut im = RgbaImage::from_pixel(12, 8, Rgba([r, 20, 30, 255]));
            im.put_pixel(1, 1, Rgba([0, 0, 0, 0]));
            im.save(photos.join(format!("pic{n}.png"))).unwrap();
        }
        Self(path)
    }
    fn run(&self, args: &[&str], ok: bool) -> String {
        let res = common::command(env!("CARGO_BIN_EXE_SeaMaestro"))
            .current_dir(&self.0)
            .args(args)
            .args(["--nopause", "--lang", "en"])
            .output()
            .unwrap();
        assert_eq!(
            res.status.success(),
            ok,
            "{:?}\n{}",
            args,
            String::from_utf8_lossy(&res.stderr)
        );
        String::from_utf8(res.stderr).unwrap()
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read(path: &Path) -> Vec<image::Frame> {
    let file = BufReader::new(fs::File::open(path).unwrap());
    let iter = match path.extension().unwrap().to_str().unwrap() {
        "webp" => image::codecs::webp::WebPDecoder::new(file)
            .unwrap()
            .into_frames(),
        "png" => image::codecs::png::PngDecoder::new(file)
            .unwrap()
            .apng()
            .unwrap()
            .into_frames(),
        _ => image::codecs::gif::GifDecoder::new(file)
            .unwrap()
            .into_frames(),
    };
    iter.collect_frames().unwrap()
}

#[test]
fn animated_formats_keep_frames_timing_transparency_and_resize_both_ways() {
    let s = Sandbox::new();
    for (fmt, file) in [
        ("gif", "sequence.gif"),
        ("webp", "sequence.webp"),
        ("apng", "sequence.png"),
    ] {
        let mut args = vec![
            "photos",
            "--animate",
            "--delay",
            "250",
            "--loop",
            "3",
            "--format",
            fmt,
            "--output",
            file,
        ];
        if fmt == "webp" {
            args.push("--lossless")
        }
        s.run(&args, true);
        let f = read(&s.0.join(file));
        assert_eq!(f.len(), 3);
        for (i, p) in f.iter().enumerate() {
            assert_eq!(p.delay().numer_denom_ms(), (250, 1));
            assert_eq!(p.buffer().get_pixel(1, 1)[3], 0);
            assert_eq!(p.buffer().get_pixel(4, 4)[0], [40, 120, 240][i]);
        }
        let scaled = format!("up-{file}");
        s.run(&[file, "--animate", "--size", "24", "--bw", "--output", &scaled], true);
        let up = read(&s.0.join(&scaled));
        assert_eq!(up.len(), 3);
        assert!(up
            .iter()
            .all(|fr| fr.buffer().dimensions() == (24, 16)
                && fr.delay().numer_denom_ms() == (250, 1)));
        let name = format!("frames-{fmt}");
        s.run(
            &[&scaled, "--frames", "--size", "6", "--output", &name],
            true,
        );
        assert_eq!(fs::read_dir(s.0.join(&name)).unwrap().count(), 3);
        let x = ImageReader::open(s.0.join(&name).join("000002.png"))
            .unwrap()
            .decode()
            .unwrap();
        assert_eq!((x.width(), x.height()), (6, 4));
    }
}

#[test]
fn gif_can_clear_an_opaque_frame_before_a_cutout() {
    let s = Sandbox::new();
    let mut full = RgbaImage::new(16, 16);
    for (i, p) in full.pixels_mut().enumerate() {
        *p = Rgba([i as u8, i as u8, i as u8, 255]);
    }
    full.save(s.0.join("opaque.png")).unwrap();
    full.put_pixel(1, 0, Rgba([0, 0, 0, 0]));
    full.save(s.0.join("cutout.png")).unwrap();
    s.run(
        &[
            "opaque.png",
            "cutout.png",
            "--animate",
            "--output",
            "alpha.gif",
        ],
        true,
    );
    let mut gif = gif::DecodeOptions::new()
        .read_info(fs::File::open(s.0.join("alpha.gif")).unwrap())
        .unwrap();
    let first = gif.read_next_frame().unwrap().unwrap();
    assert_eq!(first.dispose, gif::DisposalMethod::Background);
    assert!(!first.buffer.contains(&first.transparent.unwrap()));
    let palette = first.palette.as_ref().unwrap();
    assert!(palette
        .as_chunks::<3>()
        .0
        .iter()
        .enumerate()
        .any(|(i, rgb)| *rgb != [i as u8; 3]));
    let second = gif.read_next_frame().unwrap().unwrap();
    assert_eq!(Some(second.buffer[1]), second.transparent);
    assert_ne!(Some(second.buffer[0]), second.transparent);
}

#[test]
fn frame_templates_respect_format_mode_and_rollback() {
    let s = Sandbox::new();
    s.run(&["photos", "--format", "gif", "--output", "clip.gif"], true);
    for ext in ["jpg", "png", "webp"] {
        for named in [false, true] {
            let prefix = format!("exports/part.1-{named}");
            let path = format!("{prefix}.{ext}");
            let mut args = vec!["clip.gif", "--output", &path];
            if named { args.extend(["--format", ext]); }
            s.run(&args, true);
            assert!(!s.0.join(&path).exists());
            for i in 1..=3 {
                let frame = s.0.join(format!("{prefix}_{i:06}.{ext}"));
                assert_eq!(image::image_dimensions(&frame).unwrap(), (12, 8));
            }
        }
    }
    for ext in ["gif", "webp", "png", "apng"] {
        let path = format!("one.{ext}");
        let mut args = vec!["clip.gif", "--output", &path];
        if matches!(ext, "webp" | "png") { args.push("--animate"); }
        s.run(&args, true);
        let file = s.0.join(&path);
        if ext == "apng" {
            let png = s.0.join("check.png");
            fs::copy(&file, &png).unwrap();
            assert_eq!(read(&png).len(), 3);
        } else {
            assert_eq!(read(&file).len(), 3);
        }
    }
    fs::write(s.0.join("keep_000002.png"), b"protected").unwrap();
    s.run(&["clip.gif", "--output", "keep.png"], false);
    assert_eq!(fs::read(s.0.join("keep_000002.png")).unwrap(), b"protected");
    for i in [1,3] { assert!(!s.0.join(format!("keep_{i:06}.png")).exists()); }
    s.run(&["clip.gif", "--format", "png", "--output", "conflict.webp"], false);
    s.run(&["clip.gif", "--animate", "--output", "conflict.jpg"], false);
    s.run(&["clip.gif", "--frames", "--output", "conflict.apng"], false);
    s.run(&["clip.gif", "one.gif", "--output", "conflict.jpg"], false);
    assert!(!fs::read_dir(&s.0).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("conflict")));
}

#[test]
fn merge_counts_missing_explicit_pages_per_folder_with_and_without_max() {
    let s = Sandbox::new();
    for dir in ["short", "full"] {
        fs::create_dir(s.0.join(dir)).unwrap();
        for n in [1, 3] {
            fs::copy(s.0.join("photos/pic1.png"), s.0.join(format!("{dir}/{n}.png"))).unwrap();
        }
    }
    for max in [false, true] {
        for single in [false, true] {
            let out = format!("pdf-{max}-{single}");
            let mut args = vec!["short/1.png", "short/2.png", "--merge", "--output", &out];
            if !single { args.extend(["short/3.png", "full"]); }
            if max { args.extend(["--max", "1MB"]); }
            let log = s.run(&args, false);
            let mut pdfs = Vec::new();
            for entry in jwalk::WalkDir::new(s.0.join(out)).into_iter().flatten() {
                if entry.path().extension().is_some_and(|ext| ext == "pdf") {
                    pdfs.push(entry.file_name().to_string_lossy().into_owned());
                }
            }
            assert_eq!(pdfs.len(), if single { 1 } else { 2 }, "{log}");
            let suffix = if single { "_INCOMPLETE_1-of-2.pdf" } else { "_INCOMPLETE_2-of-3.pdf" };
            assert_eq!(pdfs.iter().filter(|name| name.contains("INCOMPLETE")).count(), 1);
            assert!(pdfs.iter().any(|name| name.ends_with(suffix)), "{pdfs:?}");
        }
    }
}

#[test]
fn animation_invalid_options_preserve_existing_files() {
    let s = Sandbox::new();
    s.run(&["photos", "--animate", "--output", "original.gif"], true);
    let path = s.0.join("original.gif");
    let bytes = fs::read(&path).unwrap();
    let f = read(&path);
    assert_eq!(f[0].delay().numer_denom_ms(), (1000, 1));
    for args in [
        vec!["original.gif", "--max", "2MB"],
        vec!["original.gif", "--trim"],
        vec!["original.gif", "--crop"],
        vec!["original.gif", "--merge"],
        vec!["photos", "--format", "gif", "--merge"],
        vec!["photos", "--merge", "--format", "apng"],
        vec!["original.gif", "--delay", "123"],
        vec!["original.gif", "--frames", "--animate"],
        vec!["photos", "--animate", "--format", "jpeg"],
        vec!["original.gif", "--scan"],
        vec!["original.gif", "--frames", "--loop", "0"],
        vec!["original.gif", "--exif"],
    ] {
        let mut args = args;
        args.extend(["--output", "existing.gif"]);
        fs::write(s.0.join("existing.gif"), b"keep").unwrap();
        s.run(&args, false);
        assert_eq!(fs::read(s.0.join("existing.gif")).unwrap(), b"keep");
    }
    s.run(&["original.gif", "--output", "original.gif"], false);
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn renamed_executable_presets_do_not_require_cli() {
    let s = Sandbox::new();
    let exe =
        s.0.join("SeaMaestro_animate_delay200_loop2_24_webp_lossless_nopause.exe");
    fs::hard_link(env!("CARGO_BIN_EXE_SeaMaestro"), &exe)
        .or_else(|_| fs::copy(env!("CARGO_BIN_EXE_SeaMaestro"), &exe).map(|_| ()))
        .unwrap();
    let result = common::command(exe)
        .current_dir(&s.0)
        .arg("photos")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let f = read(&s.0.join("SeaMaestroResized/photos.webp"));
    assert_eq!(f.len(), 3);
    assert_eq!(f[1].delay().numer_denom_ms(), (200, 1));
    assert_eq!(f[0].buffer().dimensions(), (24, 16));
}

#[test]
fn formats_alone_join_photos_and_extract_animations() {
    let s = Sandbox::new();
    s.run(
        &["photos", "--format", "gif", "--output", "album.gif"],
        true,
    );
    let album = read(&s.0.join("album.gif"));
    assert_eq!(album.len(), 3);
    assert!(album
        .iter()
        .all(|f| f.delay().numer_denom_ms() == (1000, 1)));
    for (fmt, ext) in [("png", "png"), ("jpeg", "jpg"), ("webp", "webp")] {
        s.run(&["album.gif", "--format", fmt, "--output", fmt], true);
        for i in 1..=3 {
            let file = s.0.join(fmt).join(format!("{i:06}.{ext}"));
            assert_eq!(image::image_dimensions(file).unwrap(), (12, 8));
        }
    }
    s.run(
        &[
            "album.gif",
            "--animate",
            "--format",
            "webp",
            "--output",
            "one.webp",
        ],
        true,
    );
    assert_eq!(read(&s.0.join("one.webp")).len(), 3);
    s.run(
        &[
            "photos/pic1.png",
            "--format",
            "gif",
            "--output",
            "still.gif",
        ],
        true,
    );
    assert_eq!(read(&s.0.join("still.gif")).len(), 1);
}

#[test]
fn drop_on_gif_then_png_needs_no_animation_flags() {
    let s = Sandbox::new();
    for (preset, input) in [("gif", "photos"), ("png", "SeaMaestroResized/photos.gif")] {
        let exe = s.0.join(format!("SeaMaestro_{preset}_nopause.exe"));
        let original = env!("CARGO_BIN_EXE_SeaMaestro");
        fs::hard_link(original, &exe)
            .or_else(|_| fs::copy(original, &exe).map(|_| ()))
            .unwrap();
        let result = common::command(exe)
            .current_dir(&s.0)
            .arg(input)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let output = s.0.join("SeaMaestroResized/SeaMaestroResized");
    for (i, red) in [(1, 40), (2, 120), (3, 240)] {
        let frame = image::open(output.join(format!("{i:06}.png"))).unwrap();
        assert_eq!(frame.to_rgba8().get_pixel(4, 4)[0], red);
    }
}

#[test]
fn animation_uses_the_same_banner_and_defaults_to_numbered_jpegs() {
    let s = Sandbox::new();
    let made = s.run(&["photos", "--format", "gif", "--delay", "500", "--loop", "3",
                       "--output", "album.gif"], true);
    let prefix = made.split('╚').next().unwrap();
    for field in ["╔", "Slideshow", "Frames:", "GIF", "500 ms", "Plays:"] {
        assert!(prefix.contains(field), "{made}");
    }
    let plain = s.run(&["album.gif"], true);
    let header = plain.split('╚').next().unwrap();
    for field in ["╔", "GIF", "Extract frames", "JPEG · Progressive", "85"] {
        assert!(header.contains(field), "{plain}");
    }
    assert!(plain.contains("[3/3]") && plain.contains("Voyage complete"));
    s.run(&["album.gif", "--format", "jpg", "--quality", "85", "--output", "manual"], true);
    let baseline = s.run(&["album.gif", "--baseline", "--output", "legacy"], true);
    assert!(baseline.split('╚').next().unwrap().contains("JPEG · Baseline"));
    for fmt in ["webp", "gif", "png", "apng"] {
        let log = s.run(&["album.gif", "--baseline", "--format", fmt, "--output", "invalid"], false);
        assert!(log.contains("--baseline"), "{log}");
        assert!(!s.0.join("invalid").exists());
    }
    for i in 1..=3 {
        let n = format!("{i:06}.jpg");
        let bytes = fs::read(s.0.join("SeaMaestroResized").join(&n)).unwrap();
        assert_eq!(bytes, fs::read(s.0.join("manual").join(&n)).unwrap());
        let legacy = fs::read(s.0.join("legacy").join(&n)).unwrap();
        assert!(bytes.windows(4).any(|w| w == [0xff, 0xc2, 0, 17]));
        assert!(legacy.windows(4).any(|w| w == [0xff, 0xc0, 0, 17]));
        assert_eq!(image::load_from_memory(&bytes).unwrap(), image::load_from_memory(&legacy).unwrap());
        assert_eq!(image::guess_format(&bytes).unwrap(), image::ImageFormat::Jpeg);
    }
    let resized = s.run(&["album.gif", "--size", "24", "--output", "scaled"], true);
    assert!(resized.contains("Extract frames") && resized.contains("Quality:"));
    s.run(&["album.gif", "--format", "jpg", "--quality", "85", "--size", "24", "--output", "reference"], true);
    for i in 1..=3 {
        let n = format!("{i:06}.jpg");
        let p = s.0.join("scaled").join(&n);
        assert_eq!(image::image_dimensions(&p).unwrap(), (24,16));
        assert_eq!(fs::read(p).unwrap(), fs::read(s.0.join("reference").join(&n)).unwrap());
    }
}

#[test]
fn broken_animation_keeps_stills_and_marks_the_affected_pdf() {
    let s = Sandbox::new();
    s.run(&["photos", "--animate", "--output", "one.gif"], true);
    let gif = fs::read(s.0.join("one.gif")).unwrap();
    fs::write(s.0.join("photos/bad.gif"), &gif[..16]).unwrap();
    for (out, opts) in [("plain", vec!["--merge"]), ("capped", vec!["--merge", "--max", "1MB"]), ("frames", vec!["--max", "1MB"])] {
        let mut args = vec!["photos", "--output", out];
        args.extend(opts);
        let log = s.run(&args, false);
        assert!(log.contains("bad.gif") && !log.contains("--merge / --max"), "{log}");
        let files: Vec<_> = jwalk::WalkDir::new(s.0.join(out)).into_iter().flatten()
            .filter(|f| f.file_type().is_file()).map(|f| f.path()).collect();
        if out == "frames" {
            assert_eq!(files.len(), 3, "{log}");
            assert!(log.contains("1 file(s) encountered"), "{log}");
        } else {
            assert_eq!(files.len(), 1, "{log}");
            assert!(files[0].to_string_lossy().contains("_INCOMPLETE_3-of-4.pdf"), "{log}");
        }
    }
    s.run(&["photos", "--merge", "--output", "report.pdf"], false);
    assert!(!s.0.join("report.pdf").exists());
    s.run(&["photos", "one.gif", "--merge", "--output", "conflict"], false);
    assert!(!s.0.join("conflict").exists());
}

#[test]
fn missing_or_broken_inputs_cannot_authorize_replacement_or_abort_other_clips() {
    let s = Sandbox::new();
    s.run(&["photos", "--animate", "--output", "one.gif"], true);
    let gif = fs::read(s.0.join("one.gif")).unwrap();
    let target = s.0.join("previous.gif");
    fs::write(&target, b"preserve").unwrap();
    for args in [
        vec!["one.gif", "missing.gif", "--format", "gif", "--output", "previous.gif"],
        vec!["one.gif", "--format", "gif", "--output", "previous.gif/"],
    ] {
        let log = s.run(&args, false);
        assert!(!log.contains("[3/3]"));
        assert_eq!(fs::read(&target).unwrap(), b"preserve");
    }
    fs::write(s.0.join("bad.gif"), &gif[..16]).unwrap();
    s.run(&["one.gif", "bad.gif", "missing.gif", "--format", "gif", "--output", "previous.gif"], false);
    assert_eq!(fs::read(&target).unwrap(), b"preserve");
    let log = s.run(&["one.gif", "bad.gif", "missing.gif", "--format", "gif", "--output", "out"], false);
    assert!(log.contains("MAYDAY! 2 file(s)"), "{log}");
    assert_eq!(read(&s.0.join("out/one_animated.gif")).len(), 3);
    s.run(&["photos", "bad.gif", "--animate", "--output", "previous.gif"], false);
    assert_eq!(fs::read(&target).unwrap(), b"preserve");
    s.run(&["one.gif", "one.gif", "--format", "gif", "--output", "previous.gif"], false);
    assert_eq!(fs::read(&target).unwrap(), b"preserve");
    s.run(&["one.gif", "--format", "gif", "--output", "previous.gif"], true);
    assert_eq!(read(&target).len(), 3);
    assert_eq!(fs::read(s.0.join("one.gif")).unwrap(), gif);
}

#[test]
fn nocut_overrides_renamed_cut_for_animation() {
    let s = Sandbox::new();
    s.run(&["photos", "--animate", "--output", "clip.gif"], true);
    let exe = s.0.join("SeaMaestro_cut_nopause.exe");
    fs::hard_link(env!("CARGO_BIN_EXE_SeaMaestro"), &exe)
        .or_else(|_| fs::copy(env!("CARGO_BIN_EXE_SeaMaestro"), &exe).map(|_| ()))
        .unwrap();
    let out = common::command(exe).current_dir(&s.0).args(["--nocut", "clip.gif"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(s.0.join("SeaMaestroResized/000003.jpg").exists());
    assert!(!s.0.join("clip_animated.gif").exists());
}

#[test]
fn resize_ignores_hidden_rgb_in_slides_and_icons() {
    let s = Sandbox::new();
    RgbaImage::new(41, 23).save(s.0.join("canvas.png")).unwrap();
    for (name, hidden) in [("a", 0), ("b", 255)] {
        let pic = RgbaImage::from_fn(301, 301, |x, y| {
            if (60..240).contains(&x) && (60..240).contains(&y) {
                Rgba([200, 200, 200, 255])
            } else {
                Rgba([0, hidden, 0, 0])
            }
        });
        pic.save(s.0.join(format!("{name}.png"))).unwrap();
        s.run(&[&format!("{name}.png"), "--format", "ico", "--output", &format!("{name}.ico")], true);
    }
    s.run(&["canvas.png", "a.png", "b.png", "--animate", "--format", "apng", "--output", "show.png"], true);
    let frames = read(&s.0.join("show.png"));
    assert_eq!(frames[1].buffer(), frames[2].buffer());
    let icon = |name| ico::IconDir::read(fs::File::open(s.0.join(name)).unwrap()).unwrap();
    let (a, b) = (icon("a.ico"), icon("b.ico"));
    for (left, right) in a.entries().iter().zip(b.entries()) {
        assert_eq!(left.decode().unwrap().rgba_data(), right.decode().unwrap().rgba_data());
    }
}

#[test]
fn late_apng_failure_is_atomic_and_does_not_cancel_the_next_clip() {
    let s = Sandbox::new();
    s.run(&["photos", "--format", "apng", "--output", "a.png"], true);
    let bytes = fs::read(s.0.join("a.png")).unwrap();
    let data = bytes.windows(4).position(|w| w == b"fdAT").unwrap();
    fs::write(s.0.join("bad.png"), &bytes[..data + 9]).unwrap();
    fs::write(s.0.join("b.png"), bytes).unwrap();
    let log = s.run(&["a.png", "bad.png", "b.png", "--format", "apng", "--output", "batch"], false);
    assert!(log.contains("MAYDAY! 1 file(s)"), "{log}");
    let out = s.0.join("batch");
    assert_eq!(fs::read_dir(&out).unwrap().count(), 2);
    for clip in ["a_animated.png", "b_animated.png"] {
        assert_eq!(read(&out.join(clip)).len(), 3);
    }
    fs::write(s.0.join("previous.png"), b"keep").unwrap();
    s.run(&["bad.png", "--format", "apng", "--output", "previous.png"], false);
    assert_eq!(fs::read(s.0.join("previous.png")).unwrap(), b"keep");
}

#[test]
fn slideshow_and_icon_respect_the_resize_budget_before_replacement() {
    let s = Sandbox::new();
    for (name, side) in [("large", 3700), ("small", 64), ("art", 5800)] {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{side}" height="{side}"><circle cx="23" cy="23" r="20" fill="red" fill-opacity="0.6"/></svg>"#);
        fs::write(s.0.join(format!("{name}.svg")), svg).unwrap();
    }
    // A 256 MiB budget fits decoding but neither the 261 MiB writer/canvas
    // estimate nor the 262 MiB RGBA downsample including premultiplication.
    for (args, file) in [
        (vec!["large.svg", "small.svg", "--animate", "--format", "apng"], "show.png"),
        (vec!["art.svg", "--format", "ico"], "icon.ico"),
    ] {
        let target = s.0.join(file);
        fs::write(&target, b"keep").unwrap();
        let out = common::command(env!("CARGO_BIN_EXE_SeaMaestro"))
            .current_dir(&s.0)
            .env("SEAMAESTRO_RAM_MB", "400")
            .args(args)
            .args(["--output", file, "--nopause", "--lang", "en"])
            .output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        let log = String::from_utf8_lossy(&out.stderr);
        assert!(log.contains("256 MB"), "{log}");
        assert_eq!(fs::read(target).unwrap(), b"keep");
    }
}

#[test]
fn size_preset_and_cli_export_identical_jpegs_without_overwrite() {
    let s = Sandbox::new();
    s.run(&["photos", "--format", "gif", "--output", "dance.gif"], true);
    let gif = fs::read(s.0.join("dance.gif")).unwrap();
    s.run(&["dance.gif", "--format", "jpeg", "--quality", "85", "--size", "1500", "--output", "expected"], true);
    for (n, preset) in ["1500", "_1500", "-1500", " 1500"].iter().enumerate() {
        let exe = s.0.join(format!("SeaMaestro{preset}.exe"));
        let original = env!("CARGO_BIN_EXE_SeaMaestro");
        fs::hard_link(original, &exe).or_else(|_| fs::copy(original, &exe).map(|_| ())).unwrap();
        let wd = s.0.join(n.to_string());
        fs::create_dir(&wd).unwrap();
        fs::write(wd.join("dance.gif"), &gif).unwrap();
        let output = common::command(exe).current_dir(&wd).arg("dance.gif").output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let folder = wd.join("SeaMaestroResized");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 3);
        for i in 1..=3 {
            let frame = format!("{i:06}.jpg");
            assert_eq!(fs::read(folder.join(&frame)).unwrap(), fs::read(s.0.join("expected").join(&frame)).unwrap());
        }
        assert_eq!(fs::read(wd.join("dance.gif")).unwrap(), gif);
    }
    fs::write(s.0.join("wrong.jpg"), &gif).unwrap();
    s.run(&["wrong.jpg", "--size", "24"], true);
    let frame = s.0.join("SeaMaestroResized/000001.jpg");
    assert_eq!(image::image_dimensions(&frame).unwrap(), (24,16));
    let before = fs::read(&frame).unwrap();
    s.run(&["dance.gif"], true);
    assert_eq!(fs::read(frame).unwrap(), before);
    s.run(&["dance.gif", "--output", "bad.jpg"], true);
    for i in 1..=3 {
        assert!(s.0.join(format!("bad_{i:06}.jpg")).is_file());
    }
    s.run(&["photos/pic1.png", "--output", "bad.png"], false);
    assert!(!s.0.join("bad.jpg").exists() && !s.0.join("bad.png").exists());
}

#[test]
fn damaged_gif_only_blocks_its_own_album() {
    let s = Sandbox::new();
    s.run(&["photos", "--format", "GIF", "--output", "source.gif"], true);
    let gif = fs::read(s.0.join("source.gif")).unwrap();
    for dir in ["A", "B"] {
        let path = s.0.join("albums").join(dir);
        fs::create_dir_all(&path).unwrap();
        for name in ["first.gif", "second.gif"] {
            fs::write(path.join(name), &gif).unwrap();
        }
    }
    fs::write(s.0.join("albums/B/bad.gif"), &gif[..16]).unwrap();
    for (out, expected) in [("clips", 6), ("mixed", 7)] {
        let root = s.0.join(out);
        fs::create_dir(&root).unwrap();
        fs::write(root.join("B.gif"), b"keep").unwrap();
        if out == "mixed" {
            fs::copy(s.0.join("photos/pic1.png"), s.0.join("albums/A/photo.png")).unwrap();
        }
        let log = s.run(&["albums", "--format", "gIf", "--output", out], false);
        assert!(log.contains("bad.gif"), "{log}");
        assert_eq!(read(&root.join("A.gif")).len(), expected);
        assert_eq!(fs::read(root.join("B.gif")).unwrap(), b"keep");
        assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    }
    s.run(&["albums/A/first.gif", "albums/B/second.gif", "albums/B/missing.gif",
            "--format", "gif", "--output", "direct"], false);
    assert_eq!(read(&s.0.join("direct/A.gif")).len(), 3);
    assert!(!s.0.join("direct/B.gif").exists());
    s.run(&["albums/B", "--format", "gif", "--output", "blocked"], false);
    assert!(!s.0.join("blocked").exists());
}

#[test]
fn damaged_single_album_reports_the_input_and_preserves_a_named_target() {
    let s = Sandbox::new();
    s.run(&["photos", "--format", "gif", "--output", "out.gif"], true);
    let original = fs::read(s.0.join("out.gif")).unwrap();
    let album = s.0.join("album");
    fs::create_dir(&album).unwrap();
    fs::write(album.join("valid.gif"), &original).unwrap();
    fs::write(album.join("broken.gif"), &original[..16]).unwrap();
    for target in ["out.gif", "new.gif"] {
        let log = s.run(&["album", "--format", "gif", "--output", target], false);
        assert!(log.contains("broken.gif") && !log.contains("--output <DIR>"), "{log}");
        assert_eq!(fs::read(s.0.join("out.gif")).unwrap(), original);
        assert!(!s.0.join("new.gif").exists());
    }
    let log = s.run(&["photos", "album", "--format", "gif", "--output", "new.gif"], false);
    assert!(log.contains("broken.gif") && log.contains("--output <DIR>"), "{log}");
    assert!(!s.0.join("new.gif").exists());
    fs::remove_file(album.join("valid.gif")).unwrap();
    let log = s.run(&["album", "--output", "new.gif"], false);
    assert!(log.contains("broken.gif") && !log.contains("Incompatible options"), "{log}");
    assert!(!s.0.join("new.gif").exists());
}

#[test]
fn broken_only_album_still_participates_in_gif_name_collisions() {
    let s = Sandbox::new();
    s.run(&["photos", "--format", "gif", "--output", "source.gif"], true);
    let gif = fs::read(s.0.join("source.gif")).unwrap();
    for path in ["A/Day", "B/Day"] {
        fs::create_dir_all(s.0.join(path)).unwrap();
    }
    fs::write(s.0.join("A/Day/a.gif"), &gif).unwrap();
    fs::write(s.0.join("B/Day/b.gif"), &gif[..16]).unwrap();
    s.run(&["A", "B", "--format", "gif"], false);
    let root = s.0.join("SeaMaestroResized");
    assert_eq!(read(&root.join("A_Day.gif")).len(), 3);
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
}

#[test]
fn uppercase_apng_keeps_motion_and_rejects_frames() {
    let s = Sandbox::new();
    s.run(&["photos", "--format", "ApNg", "--output", "movie.png"], true);
    assert_eq!(read(&s.0.join("movie.png")).len(), 3);
    s.run(&["movie.png", "--format", "APNG", "--frames", "--output", "blocked"], false);
    assert!(!s.0.join("blocked").exists());
    s.run(&["movie.png", "--format", "PNG", "--output", "ok"], true);
    assert_eq!(fs::read_dir(s.0.join("ok")).unwrap().count(), 3);
    let log = s.run(&["photos/pic1.png", "--output", "bad.webp"], false);
    assert!(log.contains("--format webp") && log.contains(".jpg"), "{log}");
    assert!(!s.0.join("bad.webp").exists());
}

#[test]
fn provider_without_cut_fails_before_mixed_output() {
    let s = Sandbox::new();
    s.run(&["photos", "--format", "gif", "--output", "movie.gif"], true);
    for ep in ["cpu", "dml", "auto"] {
        let log = s.run(&["movie.gif", "photos/pic1.png", "--nocut", "--ep", ep,
                          "--output", "blocked"], false);
        assert!(log.contains("--ep") && log.contains("SeaMaestroCut.exe"), "{log}");
        assert!(!s.0.join("blocked").exists());
    }
}

#[test]
fn mixed_inputs_become_one_gif_per_source_directory_in_input_order() {
    let s = Sandbox::new();
    s.run(&["photos", "--format", "gif", "--delay", "230", "--output", "photos/movie.gif"], true);
    let second = s.0.join("Second");
    fs::create_dir(&second).unwrap();
    fs::copy(s.0.join("photos/movie.gif"),second.join("other.gif")).unwrap();
    fs::copy(s.0.join("photos/pic1.png"),second.join("pic.png")).unwrap();
    let inputs = ["photos/pic10.png","Second/other.gif","photos/movie.gif",
                  "Second/pic.png","photos/pic2.png", "--format","gif"];
    s.run(&inputs, true);
    let dir = s.0.join("SeaMaestroResized");
    assert_eq!(fs::read_dir(&dir).unwrap().count(),2);
    for (file,expected,times) in [
        ("photos.gif",vec![240,40,120,240,120], vec![1000,230,230,230,1000]),
        ("Second.gif",vec![40,120,240,40], vec![230,230,230,1000])
    ] {
        let frames=read(&dir.join(file));
        assert_eq!(frames.iter().map(|f| f.buffer().get_pixel(4,4)[0]).collect::<Vec<_>>(), expected);
        assert_eq!(frames.iter().map(|f| f.delay().numer_denom_ms().0).collect::<Vec<_>>(), times);
    }
    let mut args=inputs.to_vec();
    args.extend(["--output","single.gif"]);
    fs::write(s.0.join("single.gif"),b"keep").unwrap();
    s.run(&args,false);
    assert_eq!(fs::read(s.0.join("single.gif")).unwrap(),b"keep");
}

#[test]
fn mixed_still_output_keeps_the_standard_tree_and_independent_photo_work() {
    let s = Sandbox::new();
    s.run(&["photos", "--format","gif","--output","clip.gif"],true);
    fs::copy(s.0.join("photos/pic1.png"),s.0.join("one.png")).unwrap();
    s.run(&["one.png","clip.gif","--size","24","--name"],true);
    let root=s.0.join("SeaMaestroResized");
    for file in ["one.jpg","clip/000001.jpg","clip/000002.jpg","clip/000003.jpg"] {
        let p=root.join(file);
        assert_eq!(image::image_dimensions(&p).unwrap(), (24,16));
        assert_eq!(image::guess_format(&fs::read(p).unwrap()).unwrap(),image::ImageFormat::Jpeg);
    }
    s.run(&["one.png","clip.gif","--trim","--name","--output","only-photo"],false);
    assert!(s.0.join("only-photo/SeaMaestroResized/one.jpg").is_file());
    s.run(&["one.png","clip.gif","--max","1MB","--output","no-budget"],false);
    assert!(!s.0.join("no-budget").exists());
}

#[test]
fn nested_gif_albums_use_parent_names_only_for_duplicates() {
    let s = Sandbox::new();
    for dir in ["Trip/Day", "Home/Day", "Other"] {
        let path = s.0.join("Albums").join(dir);
        fs::create_dir_all(&path).unwrap();
        fs::copy(s.0.join("photos/pic1.png"), path.join("10.png")).unwrap();
        if dir != "Other" {
            fs::copy(s.0.join("photos/pic2.png"), path.join("2.png")).unwrap();
        }
    }
    s.run(&["Albums", "--format","gif"],true);
    let root=s.0.join("SeaMaestroResized");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
    for name in ["Trip_Day.gif", "Home_Day.gif"] {
        let frames=read(&root.join(name));
        assert_eq!(frames.len(),2);
        assert_eq!(frames[0].buffer().get_pixel(4,4)[0],120);
    }
    assert_eq!(read(&root.join("Other.gif")).len(),1);
    assert!(!s.0.join("Albums/SeaMaestroResized").exists());
}

#[test]
fn gif_names_are_flat_unambiguous_and_independent_of_drop_order() {
    let s = Sandbox::new();
    let cases = [
        ("A/Лето/Дом", "A_Лето_Дом.gif", "1", 40),
        ("B/Лето/Дом", "B_Лето_Дом.gif", "2", 120),
        ("Зима/Дом", "Зима_Дом.gif", "10", 240),
        ("Одесса", "Одесса.gif", "1", 40),
        ("Море/Порт", "Архив_Море_Порт.gif", "1", 40),
        ("Река/Порт", "Река_Порт.gif", "2", 120),
        ("Море_Порт", "Море_Порт.gif", "10", 240),
    ];
    let mut inputs = Vec::new();
    for (folder, _, pic, _) in cases {
        let path = format!("Архив/{folder}");
        fs::create_dir_all(s.0.join(&path)).unwrap();
        fs::copy(
            s.0.join(format!("photos/pic{pic}.png")),
            s.0.join(&path).join("input.png"),
        ).unwrap();
        inputs.push(path);
    }
    for output in ["forward", "reverse"] {
        let mut args: Vec<_> = inputs.iter().map(String::as_str).collect();
        args.extend(["--format", "gif", "--output", output]);
        s.run(&args, true);
        let root = s.0.join(output);
        assert_eq!(fs::read_dir(&root).unwrap().count(), cases.len());
        for (_, name, _, red) in cases {
            let frames = read(&root.join(name));
            assert_eq!(frames.len(), 1);
            assert_eq!(frames[0].buffer().get_pixel(4, 4)[0], red, "{name}");
        }
        inputs.reverse();
    }
}

#[test]
fn gif_parent_prefixes_keep_long_names_bounded_and_do_not_replace_existing_files() {
    let s = Sandbox::new();
    let long = "В".repeat(90);
    let name = "К".repeat(90);
    for parent in [format!("{long}1"), format!("{long}2")] {
        let dir = s.0.join("set").join(&parent).join(&name);
        fs::create_dir_all(&dir).unwrap();
        fs::copy(s.0.join("photos/pic1.png"), dir.join("1.png")).unwrap();
    }
    s.run(&["set", "--format", "gif"], true);
    let out = s.0.join("SeaMaestroResized");
    let paths: Vec<_> = fs::read_dir(&out).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(paths.len(), 2);
    for path in &paths {
        assert!(path.file_stem().unwrap().to_string_lossy().chars().count() <= 120);
        assert_eq!(read(path).len(), 1);
    }
    let old = fs::read(&paths[0]).unwrap();
    s.run(&["set", "--format", "gif", "--output", "SeaMaestroResized"], true);
    assert_eq!(fs::read(&paths[0]).unwrap(), old);
    assert_eq!(fs::read_dir(&out).unwrap().count(), 4);
}

#[test]
fn different_clips_and_stills_share_one_voyage_and_numbering() {
    let s = Sandbox::new();
    s.run(&["photos", "--format", "gif", "--output", "three.gif"], true);
    s.run(&["photos/pic2.png", "photos/pic1.png", "--format", "gif", "--output", "two.gif"], true);
    s.run(&["photos", "--format", "apng", "--output", "three.png"], true);
    let text = s.run(&["two.gif", "three.gif", "three.png", "photos/pic10.png"], true);
    for marker in ["╔", "CAPTAIN'S LOG", "Voyage complete", "[1/4]", "[2/4]", "[3/4]", "[4/4]"] {
        assert_eq!(text.matches(marker).count(), 1, "{marker}\n{text}");
    }
    let top = text.split('╚').next().unwrap();
    assert!(top.contains("GIF / APNG") && top.contains("Extract frames"), "{text}");
    assert!(text.contains("Frames: 8"), "{text}");
}

#[test]
fn queued_frames_preserve_order_alpha_timing_and_extracted_pixels() {
    let s = Sandbox::new();
    fs::create_dir(s.0.join("slides")).unwrap();
    for i in 0..12u8 {
        let color = Rgba([i * 20, 7, 64, 255]);
        let mut frame = RgbaImage::from_pixel(320, 220, color);
        frame.put_pixel(i.into(), 5, Rgba([0; 4]));
        frame.save(s.0.join(format!("slides/{i}.png"))).unwrap();
    }
    for (fmt, file) in [("gif", "movie.gif"), ("apng", "movie.png"), ("webp", "movie.webp")] {
        let mut args = vec!["slides", "--animate", "--format", fmt, "--delay", "120", "--output", file];
        if fmt == "webp" { args.push("--lossless"); }
        s.run(&args, true);
        let frames = read(&s.0.join(file));
        assert_eq!(frames.len(), 12);
        let dir = format!("frames-{fmt}");
        s.run(&[file, "--frames", "--format", "png", "--output", &dir], true);
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f.delay().numer_denom_ms(), (120, 1));
            assert_eq!(f.buffer().get_pixel(100, 8).0, [i as u8 * 20, 7, 64, 255]);
            assert_eq!(f.buffer().get_pixel(i as u32, 5)[3], 0);
            let path = s.0.join(&dir).join(format!("{:06}.png", i + 1));
            assert_eq!(image::open(path).unwrap().to_rgba8(), *f.buffer());
        }
    }
}
