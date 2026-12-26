//! Preserve every frame, whether exporting stills or assembling an animation.
use super::*;
use anyhow::{bail, ensure};
use image::{AnimationDecoder, Delay, DynamicImage, ImageDecoder, RgbaImage};
use std::io::{BufRead, BufReader, BufWriter, Cursor, Seek, SeekFrom};
use ImageFormat::{Gif, Jpeg, Png, WebP};

mod writer;
pub(crate) mod video;
use writer::Writer;

#[derive(Clone, Default)]
pub(super) struct Options {
    pub video: video::Settings,
    pub animate: bool,
    pub frames: bool,
    pub delay: Option<u32>,
    pub plays: Option<u16>,
    pub explicit_cut: bool,
    pub named: bool,
    pub apng: bool,
    pub dpi: bool,
    pub cut_options: bool,
    pub provider_named: bool,
    // Preserve the supplied batch layout even if only one file survives preflight.
    pub batch: bool,
}

pub(super) fn help(lang: lang::Lang) -> [&'static str; 7] {
    use lang::Lang::*;
    match lang {
        En => [
            "Make a slideshow or keep one animated WebP",
            "Frame time in ms. Photos default to 1000 ms (1 s). GIF step 10 ms",
            "Total plays. 0 = forever, 1 = once",
            "Optional shortcut for separate PNG frames",
            "One GIF per folder. APNG uses .png",
            "Frames. Size alone also gives JPEG Q85 · Progressive.",
            "Only explicit Cut removes the background on every frame",
        ],
        Ru => [
            "Собрать слайд-шоу или сохранить анимированный WebP",
            "Время кадра в мс. Для фото по умолчанию 1000 мс (1 с). Шаг GIF 10 мс",
            "Число показов. 0 = бесконечно, 1 = один раз",
            "Необязательная команда для извлечения кадров в PNG",
            "Один GIF на папку. APNG сохраняется как .png",
            "Кадры. Если задан только размер, тоже JPEG Q85 · Progressive.",
            "Удаление фона каждого кадра только по явной команде Cut",
        ],
        Uk => [
            "Зібрати слайд-шоу або зберегти анімований WebP",
            "Тривалість кадру в мс. Для фото типово 1000 мс (1 с). Крок GIF 10 мс",
            "Кількість показів. 0 = без кінця, 1 = один раз",
            "Необов’язкова команда для видобування кадрів у PNG",
            "Один GIF на папку. APNG зберігається як .png",
            "Кадри. Якщо задано лише розмір, теж JPEG Q85 · Progressive.",
            "Видалення тла кожного кадру лише за явною командою Cut",
        ],
        De => [
            "Diashow erstellen oder animiertes WebP erhalten",
            "Bilddauer in ms. Fotos standardmäßig 1000 ms (1 s). GIF in 10-ms-Schritten",
            "Durchläufe. 0 = endlos, 1 = einmal",
            "Optionaler Kurzbefehl für einzelne PNG-Bilder",
            "Eine GIF-Datei pro Ordner. APNG nutzt .png",
            "Einzelbilder. Nur Größe ergibt ebenfalls JPEG Q85 · Progressive.",
            "Nur mit explizitem Cut den Hintergrund jedes Bildes entfernen",
        ],
        Es => [
            "Crear una presentación o conservar un WebP animado",
            "Duración en ms. Fotos por defecto 1000 ms (1 s). GIF en pasos de 10 ms",
            "Reproducciones. 0 = sin fin, 1 = una vez",
            "Atajo opcional para extraer cuadros PNG",
            "Un GIF por carpeta. APNG usa .png",
            "Fotogramas. Solo tamaño también da JPEG Q85 · Progressive.",
            "Solo con Cut explícito se quita el fondo de cada cuadro",
        ],
        Fr => [
            "Créer un diaporama ou conserver un WebP animé",
            "Durée en ms. Photos par défaut 1000 ms (1 s). GIF par pas de 10 ms",
            "Lectures. 0 = sans fin, 1 = une fois",
            "Raccourci facultatif pour extraire les images en PNG",
            "Un GIF par dossier. APNG utilise .png",
            "Images séparées. Taille seule → JPEG Q85 · Progressive.",
            "Seul Cut explicite retire le fond de chaque image",
        ],
        El => [
            "Δημιουργία παρουσίασης ή διατήρηση κινούμενου WebP",
            "Διάρκεια σε ms. Φωτογραφίες 1000 ms (1 s) από προεπιλογή. Βήμα GIF 10 ms",
            "Προβολές. 0 = συνεχώς, 1 = μία φορά",
            "Προαιρετική συντόμευση για καρέ PNG",
            "Ένα GIF ανά φάκελο. APNG με κατάληξη .png",
            "Χωριστά καρέ. Μόνο μέγεθος → JPEG Q85 · Progressive.",
            "Αφαίρεση φόντου κάθε καρέ μόνο με ρητή επιλογή Cut",
        ],
        Fil => [
            "Gumawa ng slideshow o panatilihin ang animated WebP",
            "Tagal sa ms. Default sa larawan ang 1000 ms (1 s). Tig-10 ms para sa GIF",
            "Mga pag-play. 0 = walang hanggan, 1 = isang beses",
            "Opsyonal na utos para sa hiwalay na PNG",
            "Isang GIF bawat folder. .png ang gamit ng APNG",
            "Mga hiwalay na frame. Kapag laki lang, JPEG Q85 · Progressive din.",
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
                    let plays = u32::from_be_bytes(chunk[4..].try_into().unwrap());
                    r.seek_relative(4)?;
                    let mut controls = 0u32;
                    let mut has_data = false;
                    let mut idat = false;
                    loop {
                        r.read_exact(&mut chunk).context("APNG IEND")?;
                        let size = u32::from_be_bytes(chunk[..4].try_into().unwrap());
                        match &chunk[4..] {
                            b"fcTL" => {
                                ensure!(size == 26 && controls < count && (controls == 0 || has_data), "APNG fcTL");
                                controls += 1;
                                has_data = false;
                            }
                            b"IDAT" => {
                                ensure!(controls <= 1, "APNG IDAT");
                                idat = true;
                                has_data |= controls == 1 && size > 0;
                            }
                            b"fdAT" => {
                                ensure!(controls > 0 && idat && size >= 4, "APNG fdAT");
                                has_data |= size > 4;
                            }
                            b"acTL" => anyhow::bail!("APNG acTL"),
                            b"IEND" => {
                                ensure!(size == 0 && controls == count && has_data && idat, "APNG {controls}/{count}");
                                break;
                            }
                            _ => {}
                        }
                        r.seek_relative(i64::from(size) + 4)?;
                    }
                    return Ok(Some(Info {
                        format: Png,
                        count,
                        plays,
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

#[test]
fn natural_sort_keeps_leading_zero_ties_deterministic() {
    let mut names = ["10", "02", "000", "00", "2", "0"];
    names.sort_by(|x, y| natural(x, y));
    assert_eq!(names, ["0", "00", "000", "02", "2", "10"]);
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
    // A drag-and-drop input can have any extension. Read a short signature
    // before allocating a buffered reader for an animation container.
    let mut file = fs::File::open(fs_path(path))?;
    let mut head = [0; 12];
    if file.read_exact(&mut head).is_err()
        || !(head.starts_with(b"GIF8") || head.starts_with(b"\x89PNG\r\n\x1a\n")
            || (head.starts_with(b"RIFF") && &head[8..] == b"WEBP"))
    {
        return Ok(None);
    }
    ensure!(
        file.metadata()?.len() <= MAX_INPUT_SIZE,
        "{}",
        msg().err_too_large.replace("{}", &path.display().to_string())
    );
    file.rewind()?;
    inspect(BufReader::new(file))
}

// Reserve short, unique album names first. For the remaining GIFs, add
// the nearest parent, then another level only where names still collide.
// Resolve each level together so drag order cannot decide who gets a name.
fn qualify_gif_names(
    targets: &mut [PathBuf],
    mut pending: Vec<(usize, PathBuf)>,
    mut reserved: HashSet<String>,
) {
    let mut depth = 1;
    while !pending.is_empty() {
        let mut counts = HashMap::new();
        for (i, folder) in &pending {
            let mut parts: Vec<_> = folder
                .ancestors()
                .filter_map(Path::file_name)
                .take(depth + 1)
                .map(|s| s.to_string_lossy().into_owned())
                .collect();
            parts.reverse();
            if parts.len() <= depth {
                // A drive root has no parent name. Different drives or
                // literal underscores can also flatten to the same stem.
                let id = crc32fast::hash(path_key(folder).as_bytes());
                parts.push(format!("{id:08x}"));
            }
            targets[*i].set_file_name(format!("{}.gif", cap_name_parts(&parts)));
            *counts.entry(normalized_path_key(&targets[*i])).or_insert(0) += 1;
        }
        pending.retain(|(i, folder)| {
            let key = normalized_path_key(&targets[*i]);
            if counts[&key] == 1 && reserved.insert(key) {
                return false;
            }
            // Once the path is exhausted, publication still guarantees
            // no replacement, even in the event of a hash collision.
            folder.ancestors().nth(depth).is_some()
        });
        depth += 1;
    }
}

// Classify the batch before ordinary --max / PDF / Cut workers start.
// CLI and renamed EXEs share the same decisions. A named WebP target means
// still frames unless the user also asks for an animation.
pub(super) fn dispatch(inputs: &mut CollectedInputs, base: &mut Config) -> Result<bool> {
    if base.motion.video.enabled {
        video::process(inputs, base)?;
        return Ok(true);
    }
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
            if base.merge {
                let parent = entry.file.parent().unwrap_or(Path::new("."));
                *std::sync::Arc::make_mut(&mut base.missing_pages)
                    .entry(normalized_path_key(parent)).or_default() += 1;
            }
            inputs.failed_files.push(entry.clone());
            inputs.error_count += 1;
            false
        }
    });
    let animated = infos.iter().filter(|i| i.is_some()).count();
    let rejected = original_count - inputs.entries.len();
    if rejected > 0 {
        base.motion.batch = directory;
    }
    let out = base.output.as_deref().map(Path::new);
    let probe = base.output.as_deref().map(probe_output_destination).transpose()?;
    let file_target = out.filter(|p| !matches!(probe, Some(DestProbe::Dir))
        && !has_trailing_dir_sep(&p.to_string_lossy()));
    let extension = file_target.and_then(|p| p.extension()?.to_str());
    let output_format = extension.and_then(|e| ImageFormat::from_str(&e.to_ascii_lowercase()));
    let mut resolved = base.clone();
    let apng_ext = extension.is_some_and(|s| s.eq_ignore_ascii_case("apng"));
    if !base.motion.named {
        if let Some(fmt) = output_format {
            resolved.format = fmt;
            resolved.motion.named = true;
            resolved.motion.apng = apng_ext;
        }
    }
    let gif = resolved.motion.named && resolved.format == Gif;
    let apng = resolved.motion.apng;
    if base.motion.animate && base.motion.frames {
        return Err(conflict(base, "--animate / --frames"));
    }
    // A folder is the unit of a GIF. Other slideshow formats use the same
    // grouping when photos are present. Independent APNG/WebP transcodes
    // retain their per-clip behavior.
    let photos_present = animated < infos.len();
    // A lone still remains on the photo pipeline (including trim, metadata
    // and --max). A failed batch must not become an explicit replacement.
    let single_photo = !directory && animated == 0 && !requested(base);
    if single_photo {
        return Ok(false);
    }
    let folder_key = |entry: &InputEntry| {
        normalized_path_key(entry.file.parent().unwrap_or_else(|| Path::new(".")))
    };
    let failed_folders: HashSet<_> = inputs.failed_files.iter().map(folder_key).collect();
    let single_failed_album = failed_folders.len() == 1 && inputs.error_count == inputs.failed_files.len()
        && inputs.entries.iter().all(|e| failed_folders.contains(&folder_key(e)));
    let recover_loose_clips = !inputs.any_dir_supplied && !photos_present && single_failed_album;
    let assemble = (gif && !recover_loose_clips) || (photos_present && (base.motion.animate || apng));
    let incomplete_albums = assemble && inputs.error_count > 0;
    if assemble && gif && single_failed_album {
        return Ok(true);
    }
    if assemble && (infos.is_empty() || (incomplete_albums &&
        (!gif || inputs.failed_files.len() != inputs.error_count))) {
        return Err(conflict(base, "GIF / APNG / --animate"));
    }
    if assemble && base.motion.frames {
        return Err(conflict(base, "--frames / GIF / APNG"));
    }
    if animated == 0 && !assemble && !requested(base) {
        return Ok(false);
    }
    if let Some(fmt) = output_format {
        if fmt != resolved.format || (apng_ext && !apng && !base.motion.animate) {
            return Err(conflict(base, "--format / --output"));
        }
    }
    if animated > 0 && !resolved.motion.named && !requested(base) {
        resolved.format = if base.cut && (base.motion.explicit_cut || photos_present) { Png } else { Jpeg };
        resolved.motion.named = true;
    }
    resolved.motion.frames |= animated > 0 && resolved.motion.named && !apng
        && !base.motion.animate && matches!(resolved.format, Png | Jpeg | WebP);
    resolved.motion.animate = assemble;
    if resolved.baseline {
        if !resolved.motion.named {
            resolved.format = if resolved.motion.frames { Png } else { Gif };
        }
        crate::validate_jpeg_mode(&resolved)?;
    }
    let has_stills = photos_present && !assemble && (!requested(base) || (animated > 0 && base.motion.frames));
    if animated == 0 && base.motion.frames {
        return Err(conflict(base, "--frames → GIF / APNG / WebP"));
    }
    if has_stills && base.motion.frames && !base.motion.named {
        base.format = Png;
    }
    if has_stills && base.cut && !base.motion.explicit_cut {
        resolved.motion.cut_options = false;
    }
    let mut jobs: Vec<Vec<(&InputEntry, Option<Info>)>> = Vec::new();
    let mut folders = HashMap::new();
    let mut skipped = 0;
    for (entry, &info) in inputs.entries.iter().zip(&infos) {
        if assemble {
            let index = *folders.entry(folder_key(entry)).or_insert_with(|| {
                jobs.push(Vec::new());
                jobs.len() - 1
            });
            jobs[index].push((entry, info));
        } else if info.is_some() || !has_stills {
            jobs.push(vec![(entry, info)]);
        }
    }
    if incomplete_albums {
        for entry in &inputs.failed_files {
            folders.entry(folder_key(entry)).or_insert_with(|| {
                jobs.push(vec![(entry, None)]);
                jobs.len() - 1
            });
        }
    }
    let many = if assemble { jobs.len() > 1 } else { directory };
    let explicit = !many && !resolved.motion.frames && file_target.is_some();
    let template = file_target.filter(|_| !many && resolved.motion.frames && output_format.is_some());
    // Validate before writing. A shared document or budget must remain whole.
    // Independent photo conversions can finish even if a clip is incompatible.
    let mut planned = Vec::new();
    for mut group in jobs {
        if assemble && group.iter().all(|(entry, _)| !entry.direct_file) {
            group.sort_by(|x,y| natural(&path_key(&x.0.file), &path_key(&y.0.file)));
        }
        let info = if assemble { None } else { group[0].1 };
        match validate(&resolved, info) {
            Ok(c) => planned.push((group, c)),
            Err(err) if has_stills && !base.merge && base.max_bytes.is_none() => {
                eprintln!("  {} {} — {err:#}", msg().mayday_captain, group[0].0.file.display());
                HAD_ERRORS.store(true, Ordering::Relaxed);
                skipped += 1;
            }
            Err(err) => return Err(err),
        }
    }
    if planned.is_empty() {
        if skipped > 0 {
            inputs.error_count += skipped;
            let mut it = infos.iter();
            inputs.entries.retain(|_| it.next().unwrap().is_none());
            base.motion.batch = true;
            inputs.any_dir_supplied = true;
        }
        return Ok(false);
    }
    if let Some(p) = out {
        if many && file_target.is_some() && output_format.is_some() {
            return Err(conflict(base, "--output <DIR>"));
        }
        if matches!(probe, Some(DestProbe::Other)) {
            bail!("{}", msg().err_output_unresolved.replacen("{}", &p.display().to_string(), 1))
        }
        if explicit || template.is_some() {
            if animated > 0 && directory && matches!(probe, Some(DestProbe::File)) {
                return Err(conflict(base, "--output <DIR>"));
            }
            check_target_against_originals(p, matches!(probe, Some(DestProbe::File)), &inputs.entries)?;
            if output_format.is_some_and(|fmt| fmt != planned[0].1.format) {
                return Err(conflict(base, "--format / --output"));
            }
        } else if matches!(probe, Some(DestProbe::File)) {
            bail!(
                "{}",
                msg().err_output_not_dir.replacen("{}", &p.display().to_string(), 1)
            )
        }
    }
    let m = msg();
    let mut errors = inputs.error_count + skipped;
    let clip_paths: HashSet<_> = inputs.entries.iter().zip(&infos)
        .filter(|(_, info)| info.is_some()).map(|(entry, _)| entry.file.clone()).collect();
    let separate = !assemble && (original_count > 1 || inputs.supplied_count > 1);
    let mut destinations = HashMap::new();
    let mut stills = Vec::new();
    let mut roots = Vec::new();
    // Use the ordinary directory planner for the complete batch, before
    // removing any clips. A single explicit frame directory is used as given.
    let plan = !assemble && (has_stills || (many && resolved.motion.frames)
        || (out.is_none() && (resolved.motion.frames || many)));
    if plan {
        let mut layout = base.clone();
        layout.output_is_dir = out.is_some();
        layout.motion.batch = true;
        if !has_stills {
            layout.cut = planned[0].1.cut;
        }
        let pools = partition_into_pools(inputs.entries.clone());
        let (tasks, bases) = plan_multi_pool_tasks(&pools, &layout)?;
        roots = bases;
        for (src, dst) in tasks {
            if clip_paths.contains(&src) {
                destinations.insert(src, dst.parent().context("output directory")?.to_owned());
            } else {
                stills.push((src, dst));
            }
        }
    }
    let mut reserved: HashSet<String> = stills.iter()
        .map(|(_, p)| normalized_path_key(p)).collect();
    // A virtual clip folder must not swallow a real subfolder of the
    // same name, even if neither has been created yet.
    for parent in destinations.values().map(PathBuf::as_path)
        .chain(stills.iter().filter_map(|(_, path)| path.parent())) {
        for ancestor in parent.ancestors() {
            if !reserved.insert(normalized_path_key(ancestor)) { break; }
        }
    }
    let mut targets = Vec::new();
    let mut albums = HashMap::new();
    if assemble && out.is_none() {
        // Follow the normal drop location (beside a folder, inside the
        // directory of loose files). Share a root across sibling albums.
        let mut used = HashSet::new();
        let mut album_entries = inputs.entries.clone();
        album_entries.extend_from_slice(&inputs.failed_files);
        for pool in partition_into_pools(album_entries) {
            let anchor = if pool.entries.iter().any(|e| is_on_removable_drive(&e.root)) {
                exe_dir()
            } else {
                find_common_parent(pool.entries.iter().map(|e| {
                    let root = normalize_path(&e.root);
                    if e.direct_file { root } else { root.parent().unwrap_or(&root).to_owned() }
                }))
            };
            let dir = unique_output_dir_reserved(&anchor.join("SeaMaestroResized"), &mut used)?;
            albums.insert(pool.key, dir);
        }
    }
    for (group, c) in &planned {
        let entry = group[0].0;
        let stem = entry.file.file_stem().unwrap_or_default().to_string_lossy();
        let parent = destinations.get(&entry.file).map(PathBuf::as_path).or(out);
        let target = if c.motion.frames {
            let dir = parent.context("--frames → --output <DIR>")?;
            if separate {
                let base_name = if stem.is_empty() || stem == "." || stem == ".." {
                    "animation"
                } else {
                    &stem
                };
                unique_output_dir_reserved(&dir.join(base_name), &mut reserved)?
            } else {
                dir.to_owned()
            }
        } else if explicit {
            file_target.unwrap().to_owned()
        } else if assemble {
            let folder = normalize_path(entry.file.parent().unwrap_or_else(|| Path::new(".")));
            let album = folder.file_name().unwrap_or_else(|| std::ffi::OsStr::new("animation"));
            let dir = out.unwrap_or_else(|| albums[&pool_key(&entry.root)].as_path());
            dir.join(format!("{}.{}", album.to_string_lossy(), c.format.extension()))
        } else {
            let suffix = if c.keep_names { "" } else { "_animated" };
            let name = format!("{stem}{suffix}.{}", c.format.extension());
            parent.map_or_else(|| entry.file.with_file_name(&name), |dir| dir.join(&name))
        };
        targets.push(target);
    }
    if assemble && many {
        let mut by_target: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, path) in targets.iter().enumerate() {
            by_target.entry(normalized_path_key(path)).or_default().push(i);
        }
        let source_folder = |i: usize| {
            let file = &planned[i].0[0].0.file;
            normalize_path(file.parent().unwrap_or_else(|| Path::new(".")))
        };
        let collisions = by_target.values().filter(|v| v.len() > 1);
        if planned[0].1.format == Gif {
            let pending = collisions.flatten().map(|&i| (i, source_folder(i))).collect();
            qualify_gif_names(&mut targets, pending, by_target.into_keys().collect());
        } else {
            for indices in collisions {
                let parents: Vec<_> = indices.iter().map(|&i| {
                    let folder = source_folder(i);
                    folder.parent().unwrap_or(&folder).to_owned()
                }).collect();
                let shared = find_common_parent(&parents);
                for (&i, parent) in indices.iter().zip(parents) {
                    let relative = parent.strip_prefix(&shared).unwrap_or_else(|_| Path::new(""));
                    let target = &mut targets[i];
                    let dir = target.parent().context("output directory")?;
                    *target = dir.join(relative).join(target.file_name().context("album name")?);
                }
            }
        }
    }
    if incomplete_albums {
        (planned, targets) = planned.into_iter().zip(targets)
            .filter(|((group, _), _)| !failed_folders.contains(&folder_key(group[0].0)))
            .unzip();
        if planned.is_empty() {
            return Ok(true);
        }
    }
    let total = planned.len() + stills.len();
    let mut frame_count = 0u64;
    let mut before = 0u64;
    let mut after = 0u64;
    let start = std::time::Instant::now();
    let cfg = &planned[0].1;
    let parts = || planned.iter().flat_map(|(group, _)| group.iter().map(|(_, i)| *i));
    let frames = parts().map(|i| u64::from(i.map_or(1, |v| v.count))).sum::<u64>();
    let mode = if cfg.motion.frames { m.extract_frames }
        else if assemble && planned.iter().any(|(g, _)| g.len() > 1 || g[0].1.is_none()) {
            m.slideshow
        } else { m.keep_animation };
    let mut formats = Vec::new();
    for info in parts().flatten() {
        let name = match info.format { Gif => "GIF", Png => "APNG", _ => "WebP" };
        if !formats.contains(&name) { formats.push(name); }
    }
    let heading = format!("{}:", label(cfg.lang));
    let action = if formats.is_empty() { mode.to_owned() }
        else { format!("{} · {mode}", formats.join(" / ")) };
    let mut rows = vec![(heading.as_str(), action), (m.label_frames, frames.to_string())];
    if !stills.is_empty() {
        let photo = if base.cut && !cfg.cut { format!("{} · --cut", stills.len()) } else { stills.len().to_string() };
        rows.push((m.cut_photo, photo));
    }
    if !cfg.motion.frames {
        let unit = match cfg.lang { lang::Lang::Ru | lang::Lang::Uk => "мс", _ => "ms" };
        let delay = match cfg.motion.delay {
            Some(ms) => format!("{ms} {unit}"),
            None if formats.is_empty() => format!("1000 {unit}"),
            None if parts().any(|i| i.is_none()) => format!("1000 {unit} + {}", m.original_timing),
            None => m.original_timing.to_owned(),
        };
        rows.push((m.label_delay, delay));
        let mut loops = planned.iter().map(|(g, c)| c.motion.plays.map(u32::from)
            .unwrap_or_else(|| if g.len() == 1 { g[0].1.map_or(0, |i| i.plays) } else { 0 }));
        let first = loops.next().unwrap();
        let plays = if !loops.all(|n| n == first) { m.original_timing.to_owned() }
            else if first == 0 { "∞".into() } else { first.to_string() };
        rows.push((m.label_plays, plays));
    }
    banner_with(cfg, &rows);
    captain_log(total);
    #[cfg(feature = "bg")]
    if cfg.cut { cut::init_ort()?; }
    let cut = cfg.cut || (!stills.is_empty() && base.cut);
    let pb = make_progress_bar(usize::try_from(frames)?.saturating_add(stills.len()), cut);
    let log = |line: String| match &pb {
        Some(bar) => bar.println(line),
        None => eprintln!("{line}"),
    };
    let mut position = 0u64;
    for (index, ((group, c), target)) in planned.iter().zip(targets).enumerate() {
        let (entry, first) = group[0];
        let info = if group.len() == 1 { first } else { None };
        let photos: Vec<_> = group.iter().map(|j| j.0.file.as_path()).collect();
        let count = group.iter().try_fold(0u32, |n, (_, i)| {
            n.checked_add(i.map_or(1, |v| v.count)).context("too many frames")
        })?;
        let plays = c
            .motion
            .plays
            .map(u32::from)
            .unwrap_or_else(|| info.map_or(0, |i| i.plays));
        let input_size = photos.iter().filter_map(|p| fs::metadata(fs_path(p)).ok()).map(|m| m.len()).sum::<u64>();
        let input = if assemble { target.file_name().unwrap_or_default().to_string_lossy().into_owned() } else {
            entry.file.file_name().unwrap_or_default().to_string_lossy().into_owned()
        };
        let current = index + 1;
        if let Some(bar) = &pb {
            bar.set_message(format!("[{current}/{total}] {} · {mode}", short_name(&input, 28)));
        }
        let result = run_safely(|| {
            ensure_dir(&target)?;
            if c.motion.frames {
                extract(&photos, c, info, &target, template, &pb)
            } else {
                let (mut guard, file) = create_exclusive_temp_near(&target)?;
                {
                    let mut stream = BufWriter::new(file);
                    std::thread::scope(|scope| -> Result<()> {
                        let mut sink = Some(&mut stream);
                        let mut encoder = None;
                        let mut canvas = None;
                        let mut emit = |_: usize, img: DynamicImage, delay: Delay, budget: &mut StageBudget<'_>| {
                            let dims = *canvas.get_or_insert((img.width(), img.height()));
                            let rgba = fit(img, dims, c, budget, encoder.as_mut())?;
                            if encoder.is_none() {
                                encoder =
                                    Some(Writer::new(sink.take().unwrap(), scope, dims, c, Some(count), plays, pb.clone())?)
                            }
                            let dt = c
                                .motion
                                .delay
                                .map(|v| Delay::from_numer_denom_ms(v, 1))
                                .unwrap_or(delay);
                            encoder.as_mut().unwrap().frame(DynamicImage::ImageRgba8(rgba), dt)
                        };
                        // One canvas and writer per folder, one input decoder at a time.
                        for (source, part) in group {
                            process(&[source.file.as_path()], c, *part, &pb, &mut emit)?;
                        }
                        encoder.context("0 frames")?.finish()
                    })?;
                    stream.flush()?;
                }
                let out = finalize_staged_file(guard.path(), &target, explicit)?;
                guard.disarm();
                let len = fs::metadata(fs_path(&out)).map_or(0, |f| f.len());
                Ok((out, len))
            }
        });
        position += u64::from(count);
        if let Some(bar) = &pb { bar.set_position(position); }
        let (path, len) = match result {
            Ok(output) => output,
            Err(err) if !assemble || many => {
                log(format!("  [{current}/{total}] {} {input} — {err:#}", m.mayday_captain));
                HAD_ERRORS.store(true, Ordering::Relaxed);
                errors += 1;
                continue;
            }
            Err(err) => return Err(err),
        };
        frame_count += u64::from(count);
        before += input_size;
        after += len;
        let counter = if total == 1 { format!("[{count}/{count}]") } else { format!("[{current}/{total}]") };
        log(format!("  {counter} {input} · {} {count} | {} → {}", m.label_frames, human_size(input_size), human_size(len)));
        let dest = if total == 1 { path.as_path() } else { path.parent().unwrap_or(&path) };
        if !roots.iter().any(|root| dest.starts_with(root)) {
            roots.push(dest.to_owned());
        }
    }
    if stills.is_empty() {
        if let Some(bar) = &pb { bar.finish_and_clear(); }
    }
    if base.profile {
        eprintln!(
            "  ⏱ {} {:.2} s",
            label(base.lang),
            start.elapsed().as_secs_f64()
        )
    }
    if !stills.is_empty() {
        let mut cfg = base.clone();
        cfg.output_is_dir = cfg.output.is_some();
        if cfg.cut && !cfg.format.carries_alpha() && cfg.bg_color.is_none() {
            cfg.bg_color = Some("white".to_owned());
        }

        #[cfg(feature = "bg")]
        if cfg.cut && !planned[0].1.cut { cut::init_ort()?; }
        let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let workers = if cfg.cut { cut_workers(&inputs.entries, &cfg, cpus) } else { cpus };
        set_avif_threads(stills.len(), workers);
        if let Some(bar) = &pb {
            bar.set_message(if cfg.cut { m.progress_cutting } else { m.progress_resizing });
        }
        let (failed, in_bytes, out_bytes) = run_planned_files(&stills, &cfg, workers, pb, planned.len());
        errors += failed;
        before += in_bytes;
        after += out_bytes;
    }
    if errors > 0 { HAD_ERRORS.store(true, Ordering::Relaxed); }
    voyage_summary(total, start.elapsed(), errors, before, after, cut);
    eprintln!("  {} {frame_count}", m.label_frames);
    for root in roots {
        eprintln!("  {}", m.output_label.replacen("{}", &root.display().to_string(), 1));
    }
    finish_voyage(cut, errors == 0);
    Ok(true)
}

// Keep all extracted files staged until the last frame has decoded.
fn extract(paths: &[&Path], c: &Config, info: Option<Info>, dest: &Path,
           template: Option<&Path>, pb: &Option<ProgressBar>) -> Result<(PathBuf, u64)> {
    let mut bytes = 0u64;
    let mut temps = Vec::new();
    // An existing explicit directory is fine. A frame collision fails before
    // publication and the temporary guards roll back just this invocation.
    let (dir, prefix, extension) = if let Some(file) = template {
        let parent = file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        (parent.to_owned(), format!("{}_", file.file_stem().context("--output")?.to_string_lossy()),
            file.extension().and_then(|ext| ext.to_str()).context("--output")?)
    } else {
        (dest.to_owned(), String::new(), c.format.extension())
    };
    let created = match fs::create_dir(fs_path(&dir)) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && fs_path(&dir).is_dir() => false,
        Err(e) => return Err(e.into()),
    };
    let result = (|| -> Result<()> {
        let mut stage = |data: &[u8]| -> Result<()> {
            let path = dir.join(format!("{prefix}{:06}.{extension}", temps.len() + 1));
            let (guard, mut f) = create_exclusive_temp_near(&path)?;
            f.write_all(data)?;
            bytes += data.len() as u64;
            f.flush()?;
            temps.push((guard, path));
            Ok(())
        };
        std::thread::scope(|scope| -> Result<()> {
            let count = info.map_or(paths.len() as u32, |i| i.count);
            let mut writer = Writer::files(scope, &mut stage, c, pb.clone(), count)?;
            process(paths, c, info, pb, |_, img, delay, _| writer.frame(img, delay))?;
            writer.finish()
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
    if created && result.is_err() {
        let _ = fs::remove_dir(fs_path(&dir));
    }
    result.map(|_| (dir, bytes))
}

fn fit(img: DynamicImage, (w, h): (u32, u32), c: &Config, budget: &mut StageBudget<'_>, pending: Option<&mut Writer<'_>>) -> Result<RgbaImage> {
    ensure!(w > 0 && h > 0 && w <= 32768 && h <= 32768, "{w}×{h}");
    check_running_memory()?;
    // The first slide fixes the canvas for every subsequent photo. Its
    // encoder and RGBA buffers cannot be sized from a smaller input.
    let pixels = u64::from(w) * u64::from(h);
    let writer = encode_need_for(w, h, c.format).max(pixels * 20);
    let (tw, th) = contain_fit_dims(img.width(), img.height(), w, h);
    let color = img.color();
    let conversion = u64::from(tw) * u64::from(th) * (u64::from(color.bytes_per_pixel()) + 4);
    let resize = (img.width(), img.height()) != (tw, th);
    let mut reserve = || -> Result<()> {
        budget.ensure_peak(writer.max(conversion))?;
        if resize {
            check_resize_target(img.width(), img.height(), tw, th,
                color.bytes_per_pixel().into(), color.has_alpha(), &mut Some(&mut *budget))?;
        }
        Ok(())
    };
    if let Err(err) = reserve() {
        let Some(pending) = pending else { return Err(err); };
        pending.drain()?;
        reserve()?;
    }
    let frame = if !resize {
        img.into_rgba8()
    } else {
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
    _pb: &Option<ProgressBar>,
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
                Some(parse_svg_for_render(&raw, Some(path))?)
            } else {
                None
            };
            let render = svg
                .as_ref()
                .map(|s| parsed_svg_dims(s, c));
            #[cfg(feature = "bg")]
            let frame = cut_frame_config(c, _pb, i);
            #[cfg(feature = "bg")]
            let c = frame.as_ref().unwrap_or(c);
            let (mut d, _) = run_pipeline_owned_with_evict(raw, c, path, svg, render, permit, None)?;
            let mut budget = StageBudget {
                input: Some(path),
                permit: d.permit.as_mut().context("missing slideshow memory permit")?,
                held_already: 0,
                evictor: None,
            };
            accept(i, d.img, Delay::from_numer_denom_ms(1000, 1), &mut budget)?;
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
        input: Some(paths[0]),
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
        let config = cut_frame_config(c, _pb, n as usize);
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
        n += 1;
    }
    ensure!(n == info.count, "{} · {n}/{}", label(c.lang), info.count);
    Ok(())
}
