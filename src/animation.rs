//! Animation is opt-in for stills. Animated sources never silently become stills.
use super::*;
use anyhow::{bail, ensure};
use image::{AnimationDecoder, Delay, DynamicImage, ImageDecoder, RgbaImage};
use std::io::{BufRead, BufReader, BufWriter, Cursor, Seek, SeekFrom};
use ImageFormat::{Gif, Jpeg, Png, WebP};

mod writer;
use writer::Writer;

#[derive(Clone, Default)]
pub(super) struct Options {
    pub animate: bool,
    pub frames: bool,
    pub delay: Option<u32>,
    pub plays: Option<u16>,
    pub explicit_cut: bool,
    pub named: bool,
    pub apng: bool,
    pub dpi: bool,
    pub cut_options: bool,
}

pub(super) fn help(lang: lang::Lang) -> [&'static str; 7] {
    use lang::Lang::*;
    match lang {
        En => [
            "Make a slideshow or keep one animated WebP",
            "Frame time in ms. Photos default to 1000 ms (1 s). GIF step 10 ms",
            "Total plays. 0 = forever, 1 = once",
            "Optional shortcut for separate PNG frames",
            "Two or more photos → one file. APNG uses .png",
            "Separate images. Plain SeaMaestro.exe → JPEG Q85. Size only → keep animation",
            "Only explicit Cut removes the background on every frame",
        ],
        Ru => [
            "Собрать слайд-шоу или сохранить анимированный WebP",
            "Время кадра в мс. Для фото по умолчанию 1000 мс (1 с). Шаг GIF 10 мс",
            "Число показов. 0 = бесконечно, 1 = один раз",
            "Необязательная команда для извлечения кадров в PNG",
            "От двух фото → один файл. APNG сохраняется как .png",
            "Отдельные кадры. SeaMaestro.exe → JPEG Q85. Только размер → сохранить анимацию",
            "Удаление фона каждого кадра только по явной команде Cut",
        ],
        Uk => [
            "Зібрати слайд-шоу або зберегти анімований WebP",
            "Тривалість кадру в мс. Для фото типово 1000 мс (1 с). Крок GIF 10 мс",
            "Кількість показів. 0 = без кінця, 1 = один раз",
            "Необов’язкова команда для видобування кадрів у PNG",
            "Від двох фото → один файл. APNG зберігається як .png",
            "Окремі кадри. SeaMaestro.exe → JPEG Q85. Лише розмір → зберегти анімацію",
            "Видалення тла кожного кадру лише за явною командою Cut",
        ],
        De => [
            "Diashow erstellen oder animiertes WebP erhalten",
            "Bilddauer in ms. Fotos standardmäßig 1000 ms (1 s). GIF in 10-ms-Schritten",
            "Durchläufe. 0 = endlos, 1 = einmal",
            "Optionaler Kurzbefehl für einzelne PNG-Bilder",
            "Ab zwei Fotos → eine Datei. APNG wird als .png gespeichert",
            "Einzelbilder. SeaMaestro.exe → JPEG Q85. Nur Größe → Animation behalten",
            "Nur mit explizitem Cut den Hintergrund jedes Bildes entfernen",
        ],
        Es => [
            "Crear una presentación o conservar un WebP animado",
            "Duración en ms. Fotos por defecto 1000 ms (1 s). GIF en pasos de 10 ms",
            "Reproducciones. 0 = sin fin, 1 = una vez",
            "Atajo opcional para extraer cuadros PNG",
            "Desde dos fotos → un archivo. APNG se guarda como .png",
            "Fotogramas sueltos. SeaMaestro.exe → JPEG Q85. Solo tamaño → conservar animación",
            "Solo con Cut explícito se quita el fondo de cada cuadro",
        ],
        Fr => [
            "Créer un diaporama ou conserver un WebP animé",
            "Durée en ms. Photos par défaut 1000 ms (1 s). GIF par pas de 10 ms",
            "Lectures. 0 = sans fin, 1 = une fois",
            "Raccourci facultatif pour extraire les images en PNG",
            "Deux photos ou plus → un fichier. APNG est enregistré en .png",
            "Images séparées. SeaMaestro.exe → JPEG Q85. Taille seule → garder l’animation",
            "Seul Cut explicite retire le fond de chaque image",
        ],
        El => [
            "Δημιουργία παρουσίασης ή διατήρηση κινούμενου WebP",
            "Διάρκεια σε ms. Φωτογραφίες 1000 ms (1 s) από προεπιλογή. Βήμα GIF 10 ms",
            "Προβολές. 0 = συνεχώς, 1 = μία φορά",
            "Προαιρετική συντόμευση για καρέ PNG",
            "Δύο ή περισσότερες φωτογραφίες → ένα αρχείο. Το APNG αποθηκεύεται ως .png",
            "Μεμονωμένα καρέ. SeaMaestro.exe → JPEG Q85. Μόνο μέγεθος → διατήρηση κίνησης",
            "Αφαίρεση φόντου κάθε καρέ μόνο με ρητή επιλογή Cut",
        ],
        Fil => [
            "Gumawa ng slideshow o panatilihin ang animated WebP",
            "Tagal sa ms. Default sa larawan ang 1000 ms (1 s). Tig-10 ms para sa GIF",
            "Mga pag-play. 0 = walang hanggan, 1 = isang beses",
            "Opsyonal na utos para sa hiwalay na PNG",
            "Dalawang larawan o higit pa → isang file. .png ang gamit ng APNG",
            "Mga larawan. SeaMaestro.exe → JPEG Q85. Laki lang → panatilihin ang animasyon",
            "Gamitin ang Cut para alisin ang likuran sa bawat frame",
        ],
    }
}

pub(super) fn label(lang: lang::Lang) -> &'static str {
    use lang::Lang::*;
    match lang {
        En => "Animation",
        Ru => "Анимация",
        Uk => "Анімація",
        De => "Animation",
        Es => "Animación",
        Fr => "Animation",
        El => "Κίνηση",
        Fil => "Animasyon",
    }
}

pub(super) fn conflict(c: &Config, flags: &str) -> anyhow::Error {
    use lang::Lang::*;
    let text = match c.lang {
        Ru => "Несовместимые настройки или входные файлы",
        Uk => "Несумісні параметри або вхідні файли",
        En => "Incompatible options or input",
        De => "Unvereinbare Optionen oder Eingaben",
        Fr => "Options ou entrées incompatibles",
        Es => "Opciones o entradas incompatibles",
        El => "Ασύμβατες επιλογές ή είσοδοι",
        Fil => "Hindi magkatugma ang mga opsyon o input",
    };
    anyhow::anyhow!("{} · {text} · {flags}", label(c.lang))
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Info {
    format: ImageFormat,
    count: u32,
    plays: u32, // total plays, zero denotes infinite
}

// Scan only the container headers. Never infer animation from the filename or
// from an arbitrary occurrence of a chunk name inside compressed pixels.
fn inspect<R: BufRead + Seek>(mut r: R) -> Result<Option<Info>> {
    let mut head = [0; 12];
    if r.read_exact(&mut head).is_err() {
        return Ok(None);
    }
    if &head[..6] == b"GIF89a" || &head[..6] == b"GIF87a" {
        r.rewind()?;
        let mut opt = gif::DecodeOptions::new();
        opt.skip_frame_decoding(true);
        let mut decoder = opt.read_info(r)?;
        let mut count = 0u32;
        while decoder.read_next_frame()?.is_some() {
            count = count.checked_add(1).context("GIF frame count")?;
        }
        let plays = match decoder.repeat() {
            gif::Repeat::Infinite => 0,
            gif::Repeat::Finite(n) => u32::from(n) + 1,
        };
        return Ok((count > 1).then_some(Info {
            format: Gif,
            count,
            plays,
        }));
    }
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        r.seek(SeekFrom::Start(8))?;
        let mut chunk = [0; 8];
        while r.read_exact(&mut chunk).is_ok() {
            let len = u32::from_be_bytes(chunk[..4].try_into().unwrap());
            match &chunk[4..] {
                b"acTL" => {
                    ensure!(len == 8, "APNG acTL");
                    r.read_exact(&mut chunk)?;
                    let count = u32::from_be_bytes(chunk[..4].try_into().unwrap());
                    ensure!(count > 0, "APNG frame count");
                    return Ok(Some(Info {
                        format: Png,
                        count,
                        plays: u32::from_be_bytes(chunk[4..].try_into().unwrap()),
                    }));
                }
                b"IDAT" | b"IEND" => break,
                _ => r.seek_relative(i64::from(len) + 4)?,
            }
        }
    } else if head.starts_with(b"RIFF") && &head[8..] == b"WEBP" {
        let mut chunk = [0; 8];
        if r.read_exact(&mut chunk).is_err() || &chunk[..4] != b"VP8X" {
            return Ok(None);
        }
        let mut ext = [0; 10];
        r.read_exact(&mut ext)?;
        if ext[0] & 2 == 0 {
            return Ok(None);
        }
        let mut plays = None;
        let mut count = 0u32;
        while r.read_exact(&mut chunk).is_ok() {
            let len = u32::from_le_bytes(chunk[4..].try_into().unwrap());
            if &chunk[..4] == b"ANIM" {
                ensure!(len == 6, "WebP ANIM");
                r.read_exact(&mut chunk[..6])?;
                plays = Some(u16::from_le_bytes([chunk[4], chunk[5]]) as u32);
            } else {
                if &chunk[..4] == b"ANMF" {
                    count = count.checked_add(1).context("WebP frame count")?;
                }
                r.seek_relative(i64::from(len) + i64::from(len & 1))?;
            }
        }
        ensure!(count > 0, "WebP ANMF");
        return Ok(Some(Info {
            format: WebP,
            count,
            plays: plays.context("WebP ANIM")?,
        }));
    }
    Ok(None)
}

pub(super) fn check_stdin(c: &Config, data: &[u8]) -> Result<()> {
    if requested(c) || inspect(Cursor::new(data))?.is_some() {
        return Err(conflict(c, "stdin → file"));
    }
    Ok(())
}

fn requested(c: &Config) -> bool {
    let a = &c.motion;
    a.animate || a.frames || a.apng || a.delay.is_some() || a.plays.is_some()
}

// Check the requested output before merge replaces it with PDF. Otherwise
// a folder dropped onto GIFmerge silently becomes a PDF instead of a GIF.
pub(super) fn resolve_merge(c: &mut Config) -> Result<()> {
    if c.merge {
        if c.format == Gif || requested(c) {
            return Err(conflict(
                c,
                "--merge (PDF) / GIF, APNG, --animate, --frames, --delay, --loop",
            ));
        }
        c.format = ImageFormat::Pdf;
    }
    Ok(())
}

fn validate(base: &Config, info: Option<Info>) -> Result<Config> {
    let mut c = base.clone();
    let a = &c.motion;
    c.cut &= a.explicit_cut;
    if !a.named {
        c.format = if a.frames {
            Png
        } else {
            info.map_or(Gif, |i| i.format)
        };
    }
    let reject = |why| Err(conflict(&c, why));
    if a.animate && (a.frames || info.is_some()) {
        return reject("--animate + --frames / GIF, APNG, WebP → --frames");
    }
    if !a.animate && info.is_none() {
        return reject("GIF / APNG / WebP → --animate");
    }
    if a.frames && (a.delay.is_some() || a.plays.is_some() || a.apng) {
        return reject("--frames + --delay / --loop / apng");
    }
    if a.frames && !matches!(c.format, Png | Jpeg | WebP) {
        return reject("--frames → png / jpeg / webp");
    }
    if !a.frames && !matches!(c.format, Png | Gif | WebP) {
        return reject("--format gif / webp / apng · --frames → png / jpeg / webp");
    }
    for (enabled, flag) in [
        (c.max_bytes.is_some(), "--max"),
        (c.merge, "--merge"),
        (c.crop, "--crop"),
        (c.scan, "--scan"),
        (c.trim.is_some(), "--trim"),
        (c.preview_dir.is_some(), "--preview"),
        (c.keep_exif, "--exif"),
        (
            c.progressive && c.format != Jpeg,
            "--progressive → --frames --format jpeg",
        ),
        (
            a.dpi || c.print_h_cm.is_some() || c.print_w_cm.is_some(),
            "--dpi / cm / mm",
        ),
        (
            c.lossless && !matches!(c.format, WebP | Png),
            "--lossless → webp / png",
        ),
        (
            c.quality_explicit && (!matches!(c.format, WebP | Jpeg) || c.lossless),
            "--quality → webp / jpeg",
        ),
        (
            a.cut_options && !c.cut,
            "--ep / --threads / --tile / --plain / --hard / --soft / --norefine → --cut",
        ),
        (
            c.format == Gif && a.delay.is_some_and(|ms| ms % 10 != 0),
            "GIF · --delay 10, 20, … 655350 ms",
        ),
    ] {
        if enabled {
            return reject(flag);
        }
    }
    if c.cut && !cfg!(feature = "bg") {
        bail!("{}", msg().err_cut_unsupported)
    }
    if let Some(err) = cut_format_error(&c) {
        bail!("{err}")
    }
    c.motion.apng = !c.motion.frames && c.format == Png;
    Ok(c)
}

fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering::Equal;
    let (mut x, mut y) = (a.as_bytes(), b.as_bytes());
    while !x.is_empty() && !y.is_empty() {
        if x[0].is_ascii_digit() && y[0].is_ascii_digit() {
            let (left, x2) = x.split_at(x.iter().take_while(|v| v.is_ascii_digit()).count());
            let (right, y2) = y.split_at(y.iter().take_while(|v| v.is_ascii_digit()).count());
            let digits = |s: &[u8]| s.iter().position(|v| *v != b'0').unwrap_or(s.len());
            let (l, r) = (&left[digits(left)..], &right[digits(right)..]);
            let o = l.len().cmp(&r.len()).then_with(|| l.cmp(r));
            if o != Equal {
                return o;
            }
            x = x2;
            y = y2;
        } else {
            let o = x[0].cmp(&y[0]);
            if o != Equal {
                return o;
            }
            x = &x[1..];
            y = &y[1..];
        }
    }
    x.len().cmp(&y.len()).then_with(|| a.cmp(b))
}

fn file_info(path: &Path) -> Result<Option<Info>> {
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "gif" | "webp" | "png" | "apng") {
        return Ok(None);
    }
    let file = fs::File::open(fs_path(path))?;
    ensure!(
        file.metadata()?.len() <= MAX_INPUT_SIZE,
        "{}",
        msg()
            .err_too_large
            .replace("{}", &path.display().to_string())
    );
    inspect(BufReader::new(file))
}

// Classify the batch before ordinary --max / PDF / Cut workers start.
// CLI and renamed EXEs share the same decisions. A named WebP target means
// still frames unless the user also asks for an animation.
pub(super) fn dispatch(inputs: &mut CollectedInputs, base: &Config) -> Result<bool> {
    // A bad path cannot turn a batch into a single-file replacement.
    let directory = inputs.directory_output();
    let original_count = inputs.entries.len();
    let mut infos = Vec::with_capacity(original_count);
    inputs.entries.retain(|entry| match file_info(&entry.file) {
        Ok(info) => {
            infos.push(info);
            true
        }
        Err(err) => {
            eprintln!("  {} {} — {err:#}", msg().mayday_captain, entry.file.display());
            HAD_ERRORS.store(true, Ordering::Relaxed);
            inputs.error_count += 1;
            false
        }
    });
    let animated = infos.iter().filter(|i| i.is_some()).count();
    let out = base.output.as_deref().map(Path::new);
    let probe = base.output.as_deref().map(probe_output_destination).transpose()?;
    let file_target = out.filter(|p| !matches!(probe, Some(DestProbe::Dir))
        && !has_trailing_dir_sep(&p.to_string_lossy()));
    let extension = file_target.and_then(|p| p.extension()?.to_str());
    let output_format = extension.and_then(|e| ImageFormat::from_str(&e.to_ascii_lowercase()));
    let mut resolved = base.clone();
    let gif = if base.motion.named {
        base.format == Gif
    } else {
        output_format == Some(Gif)
    };
    let apng = base.motion.apng
        || (!base.motion.named && extension.is_some_and(|s| s.eq_ignore_ascii_case("apng")));
    if base.motion.animate && (base.motion.frames || (animated > 0 && animated != infos.len())) {
        return Err(conflict(base, "--animate · --frames / GIF / APNG / WebP"));
    }
    let assemble = animated == 0 && (base.motion.animate || (original_count >= 2 && (gif || apng)));
    if assemble && (infos.len() < 2 || inputs.error_count > 0) {
        return Err(conflict(base, "--animate · ≥ 2"));
    }
    if animated == 0 && !assemble && !requested(base) {
        return Ok(false);
    }
    // Dropping an animation on the plain EXE follows the normal JPEG preset.
    // A size-only preset still resizes the animation in its source format.
    if animated > 0 && !base.motion.named && !requested(base)
        && !base.motion.explicit_cut && base.target_size.is_none()
        && !base.lossless && output_format.is_none()
    {
        resolved.format = Jpeg;
        resolved.motion.named = true;
        resolved.motion.frames = true;
    }
    resolved.motion.animate = assemble;
    if animated > 0
        && base.motion.named
        && !apng
        && !base.motion.animate
        && matches!(base.format, Png | Jpeg | WebP)
    {
        resolved.motion.frames = true;
    }
    let many = !assemble && directory;
    let explicit = !many && !resolved.motion.frames && file_target.is_some();
    if let Some(fmt) = output_format.filter(|_| explicit && !base.motion.named) {
        resolved.format = fmt;
        resolved.motion.named = true;
    }
    let mut jobs = Vec::new();
    for (entry, info) in inputs.entries.iter().zip(infos) {
        if info.is_some() || assemble || requested(base) {
            let c = validate(&resolved, info).inspect_err(|_| banner(&resolved))?;
            jobs.push((entry, info, c));
        }
    }
    if jobs.is_empty() {
        return Ok(false);
    }
    if assemble && inputs.any_dir_supplied {
        jobs.sort_by(|x, y| natural(&path_key(&x.0.file), &path_key(&y.0.file)));
    }
    if let Some(p) = out {
        if matches!(probe, Some(DestProbe::Other)) {
            bail!("{}", msg().err_output_unresolved.replacen("{}", &p.display().to_string(), 1))
        }
        if explicit {
            check_target_against_originals(p, matches!(probe, Some(DestProbe::File)), &inputs.entries)?;
            if output_format.is_some_and(|fmt| fmt != jobs[0].2.format) {
                return Err(conflict(base, "--format / --output"));
            }
        } else if matches!(probe, Some(DestProbe::File)) {
            bail!(
                "{}",
                msg()
                    .err_output_not_dir
                    .replacen("{}", &p.display().to_string(), 1)
            )
        }
    }
    let m = msg();
    let mut errors = inputs.error_count;
    let mut before = 0u64;
    let mut after = 0u64;
    let mut previous = None;
    let start = std::time::Instant::now();
    for (index, (entry, info, c)) in jobs.iter().enumerate() {
        let stem = entry.file.file_stem().unwrap_or_default().to_string_lossy();
        let name = if c.motion.frames {
            format!("{stem}_frames")
        } else if assemble {
            format!("animation.{}", c.format.extension())
        } else if c.keep_names {
            format!("{stem}.{}", c.format.extension())
        } else {
            format!("{stem}_animated.{}", c.format.extension())
        };
        let target = match out {
            Some(p) if explicit || (c.motion.frames && !many && !fs_path(p).exists()) => {
                p.to_owned()
            }
            Some(p) => p.join(name),
            None if assemble && !entry.direct_file && entry.root.file_name().is_some() => {
                let folder = entry.root.file_name().unwrap().to_string_lossy();
                entry.root.with_file_name(format!("{folder}_{name}"))
            }
            None => entry.file.with_file_name(name),
        };
        let photos: Vec<_> = if assemble {
            jobs.iter().map(|j| j.0.file.as_path()).collect()
        } else {
            vec![entry.file.as_path()]
        };
        let count = info.map_or(photos.len() as u32, |i| i.count);
        let plays = c
            .motion
            .plays
            .map(u32::from)
            .unwrap_or_else(|| info.map_or(0, |i| i.plays));
        let mode = if c.motion.frames { m.extract_frames }
            else if assemble { m.slideshow } else { m.keep_animation };
        if previous != Some(*info) {
            let action = match info {
                Some(i) => format!("{} · {mode}", match i.format {
                    Gif => "GIF", Png => "APNG", _ => "WebP",
                }),
                None => mode.to_string(),
            };
            let heading = format!("{}:", label(c.lang));
            let mut rows = vec![(heading.as_str(), action), (m.label_frames, count.to_string())];
            if !c.motion.frames {
                let unit = match c.lang { lang::Lang::Ru | lang::Lang::Uk => "мс", _ => "ms" };
                let delay = match c.motion.delay {
                    Some(ms) => format!("{ms} {unit}"),
                    None if assemble => format!("1000 {unit}"),
                    None => m.original_timing.to_string(),
                };
                rows.push((m.label_delay, delay));
                rows.push((m.label_plays, if plays == 0 { "∞".into() } else { plays.to_string() }));
            }
            banner_with(c, &rows);
            previous = Some(*info);
        }
        if index == 0 {
            captain_log(jobs.len());
            #[cfg(feature = "bg")]
            if c.cut { cut::init_ort()?; }
        }
        let input_size = photos.iter().filter_map(|p| fs::metadata(fs_path(p)).ok()).map(|m| m.len()).sum::<u64>();
        let input = if assemble { m.slideshow.to_string() } else {
            entry.file.file_name().unwrap_or_default().to_string_lossy().into_owned()
        };
        eprintln!("  ⚓ {input} · {} {count}", m.label_frames);
        let pb = make_progress_bar(count as usize, c.cut);
        if let Some(bar) = &pb { bar.set_message(mode); }
        let result = run_safely(|| {
            ensure_dir(&target)?;
            if c.motion.frames {
                extract(&photos, c, *info, &target, &pb)
            } else {
                let (mut guard, file) = create_exclusive_temp_near(&target)?;
                {
                    let mut stream = BufWriter::new(file);
                    let mut sink = Some(&mut stream);
                    let mut encoder = None;
                    let mut canvas = None;
                    process(&photos, c, *info, &pb, |_, img, delay, budget| {
                        let dims = *canvas.get_or_insert((img.width(), img.height()));
                        let rgba = fit(img, dims, c, budget)?;
                        if encoder.is_none() {
                            encoder =
                                Some(Writer::new(sink.take().unwrap(), dims, c, count, plays)?)
                        }
                        let dt = c
                            .motion
                            .delay
                            .map(|v| Delay::from_numer_denom_ms(v, 1))
                            .unwrap_or(delay);
                        encoder.as_mut().unwrap().frame(rgba, dt, c)
                    })?;
                    encoder.context("0 frames")?.finish()?;
                    stream.flush()?;
                }
                let out = finalize_staged_file(guard.path(), &target, explicit)?;
                guard.disarm();
                let len = fs::metadata(fs_path(&out)).map_or(0, |f| f.len());
                Ok((out, len))
            }
        });
        if let Some(bar) = pb { bar.finish_and_clear(); }
        let (path, len) = match result {
            Ok(output) => output,
            Err(err) if !assemble => {
                eprintln!("  {} {input} — {err:#}", m.mayday_captain);
                HAD_ERRORS.store(true, Ordering::Relaxed);
                errors += 1;
                continue;
            }
            Err(err) => return Err(err),
        };
        before += input_size;
        after += len;
        eprintln!("  [{count}/{count}] {input} → {} · {}", path.file_name().unwrap_or_default().to_string_lossy(), human_size(len));
        eprintln!("  {}", m.output_label.replacen("{}", &path.display().to_string(), 1));
        if assemble {
            break;
        }
    }
    if base.profile {
        eprintln!(
            "  ⏱ {} {:.2} s",
            label(base.lang),
            start.elapsed().as_secs_f64()
        )
    }
    voyage_summary(jobs.len(), start.elapsed(), errors, before, after, jobs[0].2.cut);
    inputs.error_count = 0; // Already reported, even if ordinary files are still queued.
    if jobs.len() == inputs.entries.len() {
        finish_voyage(jobs[0].2.cut, true);
        return Ok(true);
    }
    let done: HashSet<_> = jobs.into_iter().map(|j| j.0.file.clone()).collect();
    inputs.entries.retain(|e| !done.contains(&e.file));
    if many {
        inputs.any_dir_supplied = true
    }
    Ok(false)
}

// Keep all extracted files staged until the last frame has decoded.
fn extract(paths: &[&Path], c: &Config, info: Option<Info>, dest: &Path,
           pb: &Option<ProgressBar>) -> Result<(PathBuf, u64)> {
    let mut bytes = 0u64;
    let mut temps = Vec::new();
    let mut next = 0;
    let dir = loop {
        let p = if next == 0 {
            dest.to_owned()
        } else {
            dest.with_file_name(format!(
                "{}_{}",
                dest.file_name().unwrap_or_default().to_string_lossy(),
                next
            ))
        };
        match fs::create_dir(fs_path(&p)) {
            Ok(()) => break p,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => next += 1,
            Err(e) => return Err(e.into()),
        }
    };
    let result = (|| -> Result<()> {
        process(paths, c, info, pb, |i, img, _, _| {
            let path = dir.join(format!("{:06}.{}", i + 1, c.format.extension()));
            let (guard, mut f) = create_exclusive_temp_near(&path)?;
            let data = encode_to_vec(&img, c, None, None)?;
            f.write_all(&data)?;
            bytes += data.len() as u64;
            f.flush()?;
            temps.push((guard, path));
            Ok(())
        })?;
        for (guard, path) in &mut temps {
            rename_no_replace(guard.path(), path)?;
            guard.fs_path = fs_path(path);
        }
        for (guard, _) in &mut temps {
            guard.disarm()
        }
        Ok(())
    })();
    drop(temps);
    if result.is_err() {
        let _ = fs::remove_dir(fs_path(&dir));
    }
    result.map(|_| (dir, bytes))
}

fn fit(img: DynamicImage, (w, h): (u32, u32), c: &Config, budget: &mut StageBudget<'_>) -> Result<RgbaImage> {
    ensure!(w > 0 && h > 0 && w <= 32768 && h <= 32768, "{w}×{h}");
    check_running_memory()?;
    // The first slide fixes the canvas for every subsequent photo. Its
    // encoder and RGBA buffers cannot be sized from a smaller input.
    let pixels = u64::from(w) * u64::from(h);
    let writer = encode_need_for(w, h, c.format).max(pixels * 20);
    let (tw, th) = contain_fit_dims(img.width(), img.height(), w, h);
    let color = img.color();
    let conversion = u64::from(tw) * u64::from(th) * (u64::from(color.bytes_per_pixel()) + 4);
    budget.ensure_peak(writer.max(conversion))?;
    let frame = if (img.width(), img.height()) == (tw, th) {
        img.into_rgba8()
    } else {
        check_resize_target(img.width(), img.height(), tw, th,
            color.bytes_per_pixel().into(), color.has_alpha(), &mut Some(budget))?;
        let resized = resize_for_canvas(&img, tw, th)?;
        drop(img);
        resized.into_rgba8()
    };
    if (tw, th) == (w, h) {
        return Ok(frame);
    }
    let bg = c
        .bg_color
        .as_deref()
        .map(bgcolor::parse_color)
        .transpose()?
        .flatten()
        .map_or([0, 0, 0, 0], |[r, g, b]| [r, g, b, 255]);
    let mut canvas = RgbaImage::from_pixel(w, h, image::Rgba(bg));
    image::imageops::replace(
        &mut canvas,
        &frame,
        ((w - frame.width()) / 2).into(),
        ((h - frame.height()) / 2).into(),
    );
    Ok(canvas)
}

fn process(
    paths: &[&Path],
    c: &Config,
    info: Option<Info>,
    pb: &Option<ProgressBar>,
    mut accept: impl FnMut(usize, DynamicImage, Delay, &mut StageBudget<'_>) -> Result<()>,
) -> Result<()> {
    let Some(info) = info else {
        for (i, &path) in paths.iter().enumerate() {
            let (raw, permit) = read_input(path)?;
            ensure!(
                inspect(Cursor::new(&raw))?.is_none(),
                "--animate · {} → --frames",
                path.display()
            );
            let svg = if looks_like_svg(&raw) {
                Some(parse_svg(&raw, Some(path))?)
            } else {
                None
            };
            let render = svg
                .as_ref()
                .map(|s| svg_render_dims((s.width, s.height), c));
            #[cfg(feature = "bg")]
            let frame = cut_frame_config(c, pb, i);
            #[cfg(feature = "bg")]
            let c = frame.as_ref().unwrap_or(c);
            let (mut d, _) = run_pipeline_owned_with_evict(raw, c, path, svg, render, permit, None)?;
            let mut budget = StageBudget {
                permit: d.permit.as_mut().context("missing slideshow memory permit")?,
                held_already: 0,
                evictor: None,
            };
            accept(i, d.img, Delay::from_numer_denom_ms(1000, 1), &mut budget)?;
            if let Some(bar) = pb { bar.inc(1); }
        }
        return Ok(());
    };
    let (raw, _file) = read_input(paths[0])?;
    ensure!(
        inspect(Cursor::new(&raw))? == Some(info),
        "{} · input changed",
        label(c.lang)
    );
    let dims = probe_dims(&raw).context("animation dimensions")?;
    let pre = preflight_with_orient(false, c, false, dims, None);
    let (w, h) = pre.target;
    ensure!(
        w > 0 && h > 0 && w <= 32768 && h <= 32768 && dims.0 <= 32768 && dims.1 <= 32768,
        "{w}×{h}"
    );
    let mut permit = MemPermit {
        budget: mem_budget(),
        need: 0,
    };
    let mut budget = StageBudget {
        permit: &mut permit,
        held_already: 0,
        evictor: None,
    };
    // Decoder canvas, prior/disposed frame, RGBA working copy, resize + encoder.
    let estimate = u64::from(dims.0) * u64::from(dims.1) * 20 + u64::from(w) * u64::from(h) * 20;
    let cut_dims = cut_stage_dims(dims, pre.target, c);
    budget.ensure_peak(estimate.saturating_add(cut_stage_need(cut_dims.0, cut_dims.1, c)))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(dims.0);
    limits.max_image_height = Some(dims.1);
    limits.max_alloc = Some(crate::decode::max_alloc());
    let data = Cursor::new(raw.as_slice());
    let frames = match info.format {
        Gif => {
            let mut d = image::codecs::gif::GifDecoder::new(data)?;
            d.set_limits(limits)?;
            d.into_frames()
        }
        WebP => {
            let mut d = image::codecs::webp::WebPDecoder::new(data)?;
            d.set_limits(limits)?;
            d.into_frames()
        }
        Png => image::codecs::png::PngDecoder::with_limits(data, limits)?
            .apng()?
            .into_frames(),
        _ => unreachable!(),
    };
    let mut n = 0;
    let mut frames = frames;
    loop {
        check_running_memory()?;
        let Some(frame) = frames.next() else { break; };
        let frame = frame?;
        let delay = frame.delay();
        ensure!(
            n < info.count && frame.buffer().dimensions() == dims,
            "{} · frame {}",
            label(c.lang),
            n + 1
        );
        #[cfg(feature = "bg")]
        let config = cut_frame_config(c, pb, n as usize);
        #[cfg(feature = "bg")]
        let c = config.as_ref().unwrap_or(c);
        let decoded = Decoded {
            img: DynamicImage::ImageRgba8(frame.into_buffer()),
            icc: None,
            exif: None,
            permit: None,
        };
        let (d, _) = finish_pipeline_stages(
            decoded,
            &pre,
            Capture::default(),
            false,
            c,
            std::time::Duration::ZERO,
            &mut budget,
        )?;
        accept(n as usize, d.img, delay, &mut budget)?;
        if let Some(bar) = pb { bar.inc(1); }
        n += 1;
    }
    ensure!(n == info.count, "{} · {n}/{}", label(c.lang), info.count);
    Ok(())
}
