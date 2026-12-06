use std::process::Command;

fn exe() -> &'static str {
    env!("CARGO_BIN_EXE_SeaMaestro")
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