mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use common::exe;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "smr_sb_it_{}_{}_{:08x}",
            tag,
            std::process::id(),
            fastrand::u32(..)
        ));
        fs::create_dir_all(&p).unwrap();
        Self { path: p }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_png(path: &Path, w: u32, h: u32, rgb: [u8; 3]) {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).unwrap();
    }
    let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(w, h, image::Rgb(rgb)));
    let mut bytes = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    fs::write(path, bytes).unwrap();
}

fn run_in(cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let out = common::command(exe())
        .current_dir(cwd)
        .stdin(Stdio::null())
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn collect_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, cur: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(rd) = fs::read_dir(cur) else {
            return;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else if p.is_file() {
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, fs::read(&p).unwrap());
            }
        }
    }
    let mut map = BTreeMap::new();
    walk(root, root, &mut map);
    map
}

#[test]
fn f01_t15_mixed_pools_merge_output_refuses_original_overwrite() {
    let dir = TempDir::new("t15");
    let a = dir.path().join("a.png");
    let b = dir.path().join("b.png");
    write_png(&a, 16, 16, [220, 20, 20]);
    write_png(&b, 16, 16, [20, 20, 220]);
    let a_before = fs::read(&a).unwrap();
    let b_before = fs::read(&b).unwrap();
    let abs_b = b.canonicalize().unwrap();
    let abs_b_str = abs_b.to_string_lossy().trim_start_matches(r"\\?\").to_string();

    let (code, _, stderr) = run_in(
        dir.path(),
        &["--nopause", "--merge", "--output", "b.png", "a.png", &abs_b_str],
    );
    assert_ne!(code, 0, "T15 must exit nonzero; stderr={stderr}");
    assert_eq!(fs::read(&a).unwrap(), a_before, "a.png must remain byte-identical");
    assert_eq!(fs::read(&b).unwrap(), b_before, "b.png must remain byte-identical (not overwritten)");
    assert!(
        stderr.contains("Refusing to overwrite"),
        "expected localized overwrite refusal diagnostic; stderr={stderr}"
    );
}

#[test]
fn f01_t06_self_target_and_t07_explicit_replace_normal_and_max() {
    let dir = TempDir::new("t06_t07");
    let orig = dir.path().join("red.png");
    let other = dir.path().join("existing_other.png");
    let sub = dir.path().join("sub");
    fs::create_dir_all(&sub).unwrap();
    write_png(&orig, 24, 24, [200, 40, 40]);
    write_png(&other, 8, 8, [40, 200, 40]);
    let orig_bytes = fs::read(&orig).unwrap();

    // T06 normal + dotdot alias + --max + --merge
    for args in [
        vec!["--nopause", "--format", "png", "--output", "red.png", "red.png"],
        vec!["--nopause", "--format", "png", "--output", r"sub\..\red.png", "red.png"],
        vec!["--nopause", "--format", "png", "--max", "50KB", "--output", "red.png", "red.png"],
        vec!["--nopause", "--merge", "--output", "red.png", "red.png"],
    ] {
        let (code, _, stderr) = run_in(dir.path(), &args);
        assert_ne!(code, 0, "self-overwrite must fail for {args:?}; stderr={stderr}");
        assert_eq!(fs::read(&orig).unwrap(), orig_bytes);
    }

    // T07 unrelated explicit single-file replacement succeeds (normal and --max)
    let other_before = fs::read(&other).unwrap();
    let (code, _, stderr) = run_in(
        dir.path(),
        &["--nopause", "--format", "png", "--output", "existing_other.png", "red.png"],
    );
    assert_eq!(code, 0, "T07 must succeed; stderr={stderr}");
    assert_eq!(fs::read(&orig).unwrap(), orig_bytes);
    assert_ne!(fs::read(&other).unwrap(), other_before);

    let (code2, _, stderr2) = run_in(
        dir.path(),
        &["--nopause", "--format", "png", "--max", "50KB", "--output", "existing_other.png", "red.png"],
    );
    assert_eq!(code2, 0, "T07 with --max must succeed; stderr={stderr2}");
    assert_eq!(fs::read(&orig).unwrap(), orig_bytes);
}

#[test]
fn f04_directory_output_relocates_normal_trees_and_merge_without_flattening() {
    let dir = TempDir::new("f04_relocate");

    // 1. Nested tree: normal vs relocated under --output must have identical relative inventory & bytes.
    let norm_root = dir.path().join("norm_case");
    let reloc_root = dir.path().join("reloc_case");
    let reloc_dest = reloc_root.join("dest_dir");
    write_png(&norm_root.join("tree_in/sub1/x.png"), 16, 16, [200, 10, 10]);
    write_png(&norm_root.join("tree_in/sub2/x.png"), 16, 16, [10, 10, 200]);
    write_png(&reloc_root.join("tree_in/sub1/x.png"), 16, 16, [200, 10, 10]);
    write_png(&reloc_root.join("tree_in/sub2/x.png"), 16, 16, [10, 10, 200]);

    let (c1, _, e1) = run_in(&norm_root, &["--nopause", "--format", "png", "tree_in"]);
    assert_eq!(c1, 0, "normal nested failed: {e1}");
    let (c2, _, e2) = run_in(
        &reloc_root,
        &["--nopause", "--format", "png", "--output", "dest_dir", "tree_in"],
    );
    assert_eq!(c2, 0, "relocated nested failed: {e2}");

    let norm_out = collect_tree(&norm_root.join("SeaMaestroResized"));
    let reloc_out = collect_tree(&reloc_dest.join("SeaMaestroResized"));
    assert_eq!(norm_out.len(), 2);
    assert_eq!(norm_out, reloc_out, "relocated nested tree must match normal tree exactly");

    // 2. One-image directory -> relocated under destination (not written as regular file!).
    let one_dir = dir.path().join("one_dir_case");
    write_png(&one_dir.join("single_dir/only.png"), 16, 16, [90, 180, 90]);
    let (c3, _, e3) = run_in(
        &one_dir,
        &["--nopause", "--format", "png", "--output", "new_dir_single", "single_dir"],
    );
    assert_eq!(c3, 0, "one-image directory failed: {e3}");
    assert!(one_dir.join("new_dir_single").is_dir());
    assert!(one_dir.join("new_dir_single/SeaMaestroResized/only.png").is_file());

    // 3. Single explicit file -> existing dir, trailing separator, and extensionless file target.
    let single_case = dir.path().join("single_case");
    write_png(&single_case.join("a.png"), 16, 16, [10, 150, 220]);
    fs::create_dir_all(single_case.join("existing_dir")).unwrap();

    let (c4, _, e4) = run_in(
        &single_case,
        &["--nopause", "--format", "png", "--output", "existing_dir", "a.png"],
    );
    assert_eq!(c4, 0, "T08a existing_dir failed: {e4}");
    assert!(single_case.join("existing_dir/a.png").is_file());

    let (c5, _, e5) = run_in(
        &single_case,
        &["--nopause", "--format", "png", "--output", r"trailing_dir\", "a.png"],
    );
    assert_eq!(c5, 0, "trailing sep dir failed: {e5}");
    assert!(single_case.join("trailing_dir/a.png").is_file());

    let (c6, _, e6) = run_in(
        &single_case,
        &["--nopause", "--format", "png", "--output", "extless_file", "a.png"],
    );
    assert_eq!(c6, 0, "extensionless file target failed: {e6}");
    assert!(single_case.join("extless_file").is_file());

    // 4. Reject existing regular-file destination for multiple inputs.
    let sentinel_file = single_case.join("not_a_dir.txt");
    fs::write(&sentinel_file, b"KEEP_REGULAR_FILE").unwrap();
    write_png(&single_case.join("b.png"), 16, 16, [220, 150, 10]);
    let (c7, _, e7) = run_in(
        &single_case,
        &["--nopause", "--format", "png", "--output", "not_a_dir.txt", "a.png", "b.png"],
    );
    assert_ne!(c7, 0, "regular-file destination for multi-input must fail: {e7}");
    assert_eq!(fs::read(&sentinel_file).unwrap(), b"KEEP_REGULAR_FILE");

    // 5. Per-folder --merge relocated under destination (normal & --max).
    let merge_case = dir.path().join("merge_case");
    write_png(&merge_case.join("docs/f1/01.png"), 16, 16, [10, 20, 30]);
    write_png(&merge_case.join("docs/f1/02.png"), 16, 16, [40, 50, 60]);
    write_png(&merge_case.join("docs/f2/01.png"), 16, 16, [70, 80, 90]);

    let (cm1, _, em1) = run_in(&merge_case, &["--nopause", "--merge", "--output", "m_out", "docs"]);
    assert_eq!(cm1, 0, "relocated merge failed: {em1}");
    assert!(merge_case.join("m_out/SeaMaestroMerged").is_dir());
    let merged_tree = collect_tree(&merge_case.join("m_out/SeaMaestroMerged"));
    assert_eq!(merged_tree.len(), 2, "expected 2 per-folder PDFs: {:?}", merged_tree.keys());

    let (cm2, _, em2) = run_in(
        &merge_case,
        &["--nopause", "--merge", "--max", "200KB", "--output", "m_max_out", "docs"],
    );
    assert_eq!(cm2, 0, "relocated merge --max failed: {em2}");
    let merged_max_tree = collect_tree(&merge_case.join("m_max_out/SeaMaestroMerged"));
    assert_eq!(merged_max_tree.len(), 2);
}

#[test]
fn f06_missing_input_continues_valid_files_and_exits_nonzero() {
    let dir = TempDir::new("f06_missing");
    write_png(&dir.path().join("ok.png"), 16, 16, [100, 120, 140]);
    let (code, _, stderr) = run_in(
        dir.path(),
        &["--nopause", "--format", "png", "ok.png", "does_not_exist.jpg"],
    );
    assert_ne!(code, 0, "missing explicit input must yield nonzero exit");
    assert!(
        stderr.contains("does_not_exist.jpg"),
        "expected diagnostic mentioning missing path; stderr={stderr}"
    );
    assert!(
        dir.path().join("ok_1.png").is_file(),
        "valid input must still be processed alongside missing path"
    );
}

fn run_in_with_stdin(cwd: &Path, args: &[&str], stdin_bytes: &[u8]) -> (i32, Vec<u8>, String) {
    let mut child = common::command(exe())
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(args)
        .spawn()
        .unwrap();
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(stdin_bytes);
    }
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        out.stdout,
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn png_bytes(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(w, h, image::Rgb(rgb)));
    let mut bytes = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    bytes
}

#[test]
fn f01_f04_piped_stdin_with_empty_dir_cannot_replace_sentinel_while_standalone_stdin_works() {
    let dir = TempDir::new("stdin_empty_dir");
    let empty_folder = dir.path().join("empty_folder");
    fs::create_dir_all(&empty_folder).unwrap();
    let sentinel = dir.path().join("sentinel.bin");
    fs::write(&sentinel, b"DO_NOT_REPLACE_SENTINEL").unwrap();
    let payload = png_bytes(16, 16, [30, 180, 90]);

    // 1. Piped PNG + empty directory + existing regular file --output must refuse before write.
    let (code, _, stderr) = run_in_with_stdin(
        dir.path(),
        &["--nopause", "--format", "png", "--output", "sentinel.bin", "empty_folder"],
        &payload,
    );
    assert_ne!(code, 0, "empty_folder + piped stdin must fail against regular-file --output; stderr={stderr}");
    assert_eq!(
        fs::read(&sentinel).unwrap(),
        b"DO_NOT_REPLACE_SENTINEL",
        "sentinel.bin must remain untouched"
    );
    assert!(
        stderr.contains("must be a folder"),
        "expected directory-output diagnostic; stderr={stderr}"
    );

    // 2. Piped PNG + two missing positional inputs + existing regular file --output must refuse.
    let (code_miss, _, stderr_miss) = run_in_with_stdin(
        dir.path(),
        &["--nopause", "--format", "png", "--output", "sentinel.bin", "miss1.png", "miss2.png"],
        &payload,
    );
    assert_ne!(code_miss, 0, "missing inputs + piped stdin must fail; stderr={stderr_miss}");
    assert_eq!(fs::read(&sentinel).unwrap(), b"DO_NOT_REPLACE_SENTINEL");

    // 3. Standalone stdin (no positional inputs) preserves explicit file replacement semantics.
    let (code_ok, _, stderr_ok) = run_in_with_stdin(
        dir.path(),
        &["--nopause", "--format", "png", "--output", "sentinel.bin"],
        &payload,
    );
    assert_eq!(code_ok, 0, "standalone stdin explicit file output must succeed; stderr={stderr_ok}");
    let written = fs::read(&sentinel).unwrap();
    assert!(written.starts_with(b"\x89PNG\r\n\x1a\n"), "standalone stdin must write valid PNG");

    // 4. Standalone stdin with directory target is still rejected.
    let (code_dir, _, stderr_dir) = run_in_with_stdin(
        dir.path(),
        &["--nopause", "--format", "png", "--output", "empty_folder"],
        &payload,
    );
    assert_ne!(code_dir, 0, "standalone stdin with existing dir --output must fail; stderr={stderr_dir}");
}

#[test]
fn f04_f07_obstructed_seamaestro_resized_file_falls_back_for_nested_and_multi_root() {
    let dir = TempDir::new("obstructed_parent");

    // 1. Nested single-root with dest/SeaMaestroResized occupied by a regular file.
    let nested_case = dir.path().join("nested");
    let nested_dest = nested_case.join("dest");
    fs::create_dir_all(&nested_dest).unwrap();
    let obs_nested = nested_dest.join("SeaMaestroResized");
    fs::write(&obs_nested, b"OBSTRUCT_NESTED").unwrap();
    write_png(&nested_case.join("tree/sub/x.png"), 16, 16, [200, 30, 30]);

    let (c1, _, e1) = run_in(
        &nested_case,
        &["--nopause", "--format", "png", "--output", "dest", "tree"],
    );
    assert_eq!(c1, 0, "nested with obstructed parent must succeed via timestamp fallback: {e1}");
    assert_eq!(fs::read(&obs_nested).unwrap(), b"OBSTRUCT_NESTED");
    let nested_out = collect_tree(&nested_dest);
    let fallback_keys: Vec<&String> = nested_out
        .keys()
        .filter(|k| k.starts_with("SeaMaestroResized_") && k.ends_with("/tree_Resized/sub_Resized/x.png"))
        .collect();
    assert_eq!(fallback_keys.len(), 1, "expected fallback nested output; tree={:?}", nested_out.keys());

    // 2. Multi-root with dest/SeaMaestroResized occupied by a regular file.
    let multi_case = dir.path().join("multi");
    let multi_dest = multi_case.join("dest");
    fs::create_dir_all(&multi_dest).unwrap();
    let obs_multi = multi_dest.join("SeaMaestroResized");
    fs::write(&obs_multi, b"OBSTRUCT_MULTI").unwrap();
    write_png(&multi_case.join("src/dirA/a.png"), 16, 16, [30, 200, 30]);
    write_png(&multi_case.join("src/dirB/b.png"), 16, 16, [30, 30, 200]);

    let (c2, _, e2) = run_in(
        &multi_case,
        &["--nopause", "--format", "png", "--output", "dest", r"src\dirA", r"src\dirB"],
    );
    assert_eq!(c2, 0, "multi-root with obstructed parent must succeed via timestamp fallback: {e2}");
    assert_eq!(fs::read(&obs_multi).unwrap(), b"OBSTRUCT_MULTI");
    let multi_out = collect_tree(&multi_dest);
    let a_keys: Vec<&String> = multi_out
        .keys()
        .filter(|k| k.starts_with("SeaMaestroResized_") && k.ends_with("/dirA_Resized/a.png"))
        .collect();
    let b_keys: Vec<&String> = multi_out
        .keys()
        .filter(|k| k.starts_with("SeaMaestroResized_") && k.ends_with("/dirB_Resized/b.png"))
        .collect();
    assert_eq!(a_keys.len(), 1, "missing dirA fallback output; tree={:?}", multi_out.keys());
    assert_eq!(b_keys.len(), 1, "missing dirB fallback output; tree={:?}", multi_out.keys());
    // Both roots share the same timestamped fallback parent directory.
    let parent_a = a_keys[0].split('/').next().unwrap();
    let parent_b = b_keys[0].split('/').next().unwrap();
    assert_eq!(parent_a, parent_b, "multi-root fallback must share one timestamped parent");
}

#[test]
fn f05_f11_help_version_lang_fallback_and_separator() {
    let dir = TempDir::new("f05_f11");

    // -h and --help exit 0
    let (c_h, out_h, _) = run_in(dir.path(), &["-h"]);
    assert_eq!(c_h, 0);
    assert!(out_h.contains("--output"));

    let (c_help, out_help, _) = run_in(dir.path(), &["--help"]);
    assert_eq!(c_help, 0);
    assert!(out_help.contains("--version"));

    // -V and --version exit 0 with package version
    let (c_v, out_v, _) = run_in(dir.path(), &["-V"]);
    assert_eq!(c_v, 0);
    assert!(out_v.contains("SeaMaestro") && out_v.contains(env!("CARGO_PKG_VERSION")));

    let (c_ver, out_ver, _) = run_in(dir.path(), &["--version"]);
    assert_eq!(c_ver, 0);
    assert_eq!(out_v.trim(), out_ver.trim());

    // Localized help with --lang ru -h
    let (c_ru, out_ru, _) = run_in(dir.path(), &["--lang", "ru", "-h"]);
    assert_eq!(c_ru, 0);
    // Only include continuations of this option. Never match a description
    // belonging to another row, even if the same words occur elsewhere.
    let mut lines = out_ru.lines();
    let description = lines
        .find_map(|line| {
            let (option, value) = line.split_once('│')?;
            (option.trim() == "--output PATH").then_some(value.trim())
        })
        .expect("missing --output PATH in Russian help");
    let continuations = lines.map_while(|line| {
        let (option, value) = line.split_once('│')?;
        option.trim().is_empty().then_some(value.trim())
    });
    let output = std::iter::once(description).chain(continuations).collect::<Vec<_>>().join(" ");
    assert_eq!(
        output,
        "Путь выходного файла (один файл) или папка назначения (переносит дерево вывода)",
        "expected Russian help: {out_ru}"
    );

    // No-argument menu/help stays intact (exit 0)
    let (c_noarg, _, err_noarg) = run_in(dir.path(), &[]);
    assert_eq!(c_noarg, 0);
    assert!(err_noarg.contains("SeaMaestro"));

    // --lang xx silently falls back without aborting
    write_png(&dir.path().join("img.png"), 16, 16, [50, 60, 70]);
    let (c_xx, _, err_xx) = run_in(
        dir.path(),
        &["--nopause", "--lang", "xx", "--format", "png", "img.png"],
    );
    assert_eq!(c_xx, 0, "invalid lang code must fall back silently: {err_xx}");

    // -- separator prevents --lang ru after -- from switching banner language
    let (c_sep, _, err_sep) = run_in(
        dir.path(),
        &["--nopause", "--", "--lang", "ru"],
    );
    assert_ne!(c_sep, 0);
    assert!(
        err_sep.contains("Cannot access input --lang"),
        "after --, --lang must be treated as positional input in EN, not Russian switch: {err_sep}"
    );
}

#[test]
fn jpeg_streams_gray_and_rgb_with_an_exact_byte_limit() {
    let dir = TempDir::new("jpeg_limit");
    for gray in [false, true] {
        let input = if gray { "gray.png" } else { "rgb.png" };
        let mut seed = 42u32;
        let rgb = image::RgbImage::from_fn(1025, 747, |_, _| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let [_, r, g, b] = seed.to_le_bytes();
            image::Rgb([r, g, b])
        });
        let file = dir.path().join(input);
        if gray {
            image::DynamicImage::ImageRgb8(rgb).into_luma8().save(file).unwrap();
        } else {
            rgb.save(file).unwrap();
        }
        let encode = |name: &str, extra: &[&str]| {
            let mut args = vec![input, "--format", "jpg", "--size", "0", "--output", name, "--nopause"];
            if gray { args.push("--bw"); }
            args.extend_from_slice(extra);
            let (rc, _, err) = run_in(dir.path(), &args);
            assert_eq!(rc, 0, "{err}");
            let data = fs::read(dir.path().join(name)).unwrap();
            assert!(data.starts_with(b"\xff\xd8\xff\xe0") && data.ends_with(b"\xff\xd9"));
            assert!(data.windows(2).any(|p| p == b"\xff\xc2"));
            let img = image::load_from_memory(&data).unwrap();
            assert_eq!(img.color().channel_count(), if gray { 1 } else { 3 });
            (data, (img.width(), img.height()))
        };
        let reference = encode(if gray { "g.jpg" } else { "r.jpg" }, &[]);
        assert!(reference.0.len() > 65536);
        assert_eq!(reference.1, (1025, 747));
        let exact = format!("{}.{:03}KB", reference.0.len() / 1000, reference.0.len() % 1000);
        let same = encode(if gray { "gp.jpg" } else { "rp.jpg" },
            &["--quality", "85", "--progressive", "--max", &exact]);
        assert_eq!(same.1, reference.1);
        assert!(same.0 == reference.0);
        let reduced = encode(if gray { "gs.jpg" } else { "rs.jpg" },
            &["--quality", "85", "--max", "180KB"]);
        assert!(reduced.0.len() <= 180000);
        assert!(reduced.1.0 < 1025);
    }
}
