use std::process::Command;

fn exe() -> &'static str {
    env!("CARGO_BIN_EXE_SeaMaestro")
}

#[test]
fn transparent_background_allows_parallel_opaque_rgba16_sharpen() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("sm_sharpen_{:016x}", fastrand::u64(..)));
    let input = dir.join("input");
    fs::create_dir_all(&input).unwrap();
    let src = input.join("1.png");
    let pixel = image::Rgba([30001u16, 31002, 32003, 65535]);
    image::ImageBuffer::from_pixel(2048, 1536, pixel).save(&src).unwrap();
    for name in ["2.png", "3.png"] {
        fs::copy(&src, input.join(name)).unwrap();
    }
    let out = dir.join("out");
    let run = Command::new(exe()).current_dir(&dir)
        .env("SEAMAESTRO_RAM_MB", "710")
        .args(["input", "--format", "png", "--sharpen", "--bg", "transparent",
               "--nopause", "--lang", "en", "--output", "out"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let mut count = 0;
    for file in jwalk::WalkDir::new(&out) {
        let entry = file.unwrap();
        if entry.file_type().is_file() {
            let im = image::open(entry.path()).unwrap();
            assert_eq!(im.color(), image::ColorType::Rgb16);
            assert_eq!(im.as_rgb16().unwrap().get_pixel(123, 123), &image::Rgb([30001, 31002, 32003]));
            count += 1;
        }
    }
    assert_eq!(count, 3);
    let mut alpha = image::ImageBuffer::from_pixel(32, 32, pixel);
    alpha.get_pixel_mut(0, 0)[3] = 65534;
    alpha.save(&src).unwrap();
    let run = Command::new(exe()).current_dir(&dir).arg(&src)
        .args(["--format", "PNG", "--sharpen", "--bg", "none", "--nopause",
               "--lang", "en", "--output", "alpha.png"]).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let image = image::open(dir.join("alpha.png")).unwrap();
    assert_eq!(image.as_rgba16().unwrap(), &alpha);
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(all(windows, feature = "bg"))]
#[test]
fn cut_cpu_fails_promptly_if_no_runtime_can_load() {
    use std::fs;
    use std::time::{Duration, Instant};

    let dir = std::env::temp_dir().join(format!("sm_cut_load_{:016x}", fastrand::u64(..)));
    fs::create_dir(&dir).unwrap();
    let input = dir.join("in.png");
    let output = dir.join("out.png");
    let log = dir.join("error.txt");
    fs::write(&input, include_bytes!("fixtures/8x8.png")).unwrap();
    fs::write(&output, b"original").unwrap();
    // Both routes must fail. A regular file cannot hold the embedded runtime.
    let mut child = Command::new(exe())
        .env("ONNXRUNTIME_DLL", &input)
        .env("SEAMAESTRO_RUNTIME_DIR", &input)
        .arg(&input)
        .args(["--cut", "--ep", "cpu", "--lang", "en", "--no-pause", "--output"])
        .arg(&output)
        .stderr(fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("Cut stalled while reporting an unavailable inference runtime");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let message = fs::read_to_string(log).unwrap();
    assert_eq!(status.code(), Some(1), "{message}");
    assert!(message.contains("cannot load the inference runtime"), "{message}");
    assert_eq!(fs::read(output).unwrap(), b"original");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn smoke_png_to_jpeg() {
    let dir = std::env::temp_dir().join("smr_smoke");
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join("in.png");
    let out = dir.join("out.jpg");
    std::fs::write(&input, include_bytes!("fixtures/8x8.png")).unwrap();
    let _ = std::fs::remove_file(&out);

    let status = Command::new(exe())
        .arg(&input)
        .arg("--output")
        .arg(&out)
        .arg("--format")
        .arg("jpeg")
        .arg("--no-pause")
        .status()
        .unwrap();

    assert!(status.success());
    let bytes = std::fs::read(&out).unwrap();
    assert!(bytes.starts_with(&[0xFF, 0xD8]));
}

#[test]
fn jxl_encode_need_growth_after_trim_is_enforced_under_tight_ram_budget() {
    let dir = std::env::temp_dir().join(format!(
        "smr_b2_jxl_{}_{:08x}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join("strip.png");
    let output = dir.join("strip_out.jxl");

    // 1000x1000 transparent PNG with a 100x1000 opaque strip:
    // --trim=0 --size w1000 expands the frame to 1000x10000 (JXL encode_need ~1152 MB).
    // Under SEAMAESTRO_RAM_MB=1200 (~720 MB budget), SeaMaestro must refuse cleanly before encoding.
    let mut img = image::RgbaImage::from_pixel(1000, 1000, image::Rgba([0, 0, 0, 0]));
    for y in 0..1000 {
        for x in 450..550 {
            img.put_pixel(x, y, image::Rgba([30, 140, 220, 255]));
        }
    }
    img.save_with_format(&input, image::ImageFormat::Png).unwrap();

    let out = Command::new(exe())
        .env("SEAMAESTRO_RAM_MB", "1200")
        .arg(&input)
        .arg("--trim=0")
        .arg("--size")
        .arg("w1000")
        .arg("--format")
        .arg("jxl")
        .arg("--output")
        .arg(&output)
        .arg("--no-pause")
        .output()
        .unwrap();

    let output_exists = output.exists();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        !out.status.success(),
        "1000x10000 JXL must be refused under SEAMAESTRO_RAM_MB=1200 (stdout={}, stderr={})",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(
        !output_exists,
        "refused JXL output file must not be published"
    );
}
