use image::{AnimationDecoder, ImageReader, Rgba, RgbaImage};
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::Command;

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
        let res = Command::new(env!("CARGO_BIN_EXE_SeaMaestro"))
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
        s.run(&[file, "--size", "24", "--bw", "--output", &scaled], true);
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
    let result = Command::new(exe)
        .current_dir(&s.0)
        .arg("photos")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let f = read(&s.0.join("photos_animation.webp"));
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
    for (preset, input) in [("gif", "photos"), ("png", "photos_animation.gif")] {
        let exe = s.0.join(format!("SeaMaestro_{preset}_nopause.exe"));
        let original = env!("CARGO_BIN_EXE_SeaMaestro");
        fs::hard_link(original, &exe)
            .or_else(|_| fs::copy(original, &exe).map(|_| ()))
            .unwrap();
        let result = Command::new(exe)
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
    let output = s.0.join("photos_animation_frames");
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
    for field in ["╔", "GIF", "Extract frames", "JPG", "85"] {
        assert!(header.contains(field), "{plain}");
    }
    assert!(plain.contains("[3/3]") && plain.contains("Voyage complete"));
    s.run(&["album.gif", "--format", "jpg", "--quality", "85", "--output", "manual"], true);
    for i in 1..=3 {
        let n = format!("{i:06}.jpg");
        let bytes = fs::read(s.0.join("album_frames").join(&n)).unwrap();
        assert_eq!(bytes, fs::read(s.0.join("manual").join(&n)).unwrap());
        assert_eq!(image::guess_format(&bytes).unwrap(), image::ImageFormat::Jpeg);
    }
    let resized = s.run(&["album.gif", "--size", "24"], true);
    assert!(resized.contains("Keep animation") && !resized.contains("Quality:"));
    assert_eq!(read(&s.0.join("album_animated.gif")).len(), 3);
}
