//! Explicit, local video input. Keep the existing photo and animation routing
//! intact, even for mixed camera folders and the Cut edition.
use super::*;
use std::sync::atomic::AtomicBool;
#[cfg(windows)]
mod decoder;
mod delivery;
#[cfg(windows)]
mod matroska;
mod palette;
mod timing;
use std::io::Write;
use std::time::{Duration, Instant};
use timing::{ticks, SEC};

pub(crate) const EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mov", "mkv", "avi", "webm", "wmv", "asf", "ts", "m2ts", "mts", "3gp", "3g2",
    "mpg", "mpeg",
];

#[derive(Clone, Default)]
pub(crate) struct Settings {
    pub enabled: bool,
    pub fps: Option<u8>,
    pub speed: Option<u32>, // thousandths of normal playback
    pub start: Option<i64>,
    pub duration: Option<i64>,
    pub all: bool,
}

pub(crate) fn parse_speed(value: &str) -> Option<u32> {
    let (whole, fraction) = match value.split_once(['.', ',']) {
        Some((w, f)) if (1..=3).contains(&f.len()) => (w, f),
        Some(_) => return None,
        None => (value, ""),
    };
    if whole.is_empty()
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let n =
        whole.parse::<u32>().ok()?.checked_mul(1000)?.checked_add(
            fraction.parse::<u32>().unwrap_or(0) * 10u32.pow(3 - fraction.len() as u32),
        )?;
    (10..=100_000).contains(&n).then_some(n)
}

fn format_name(c: &Config) -> &'static str {
    match c.format {
        Png => "APNG",
        WebP => "WebP",
        _ => "GIF",
    }
}

impl Settings {
    fn frame_rate(&self) -> u8 {
        self.fps.unwrap_or(10)
    }

    pub(crate) fn arguments(&mut self, cli: &Cli) -> Result<()> {
        self.enabled |= cli.video;
        self.fps = cli.fps.or(self.fps);
        if let Some(v) = &cli.speed {
            self.speed = Some(
                parse_speed(v.trim().strip_suffix(['x', 'X']).unwrap_or(v.trim()))
                    .context("--speed 0.01…100 · 0.5 / 1 / 2.6")?,
            );
        }
        if let Some(v) = &cli.start {
            self.start = Some(timing::parse_time(v).context("--start · 0 / 1:20 / 12.5")?);
        }
        if let Some(v) = &cli.duration {
            self.all = v.eq_ignore_ascii_case("all");
            if !self.all {
                self.duration = Some(
                    timing::parse_time(v)
                        .filter(|d| *d > 0)
                        .context("--duration > 0 / all")?,
                );
            }
        }
        Ok(())
    }

    pub(crate) fn validate(&self, c: &Config, paths: &[String]) -> Result<()> {
        if !self.enabled {
            if self.fps.is_some()
                || self.speed.is_some()
                || self.start.is_some()
                || self.duration.is_some()
                || self.all
            {
                return Err(conflict(
                    c,
                    "--fps / --speed / --start / --duration → --video",
                ));
            }
            return Ok(());
        }
        let a = &c.motion;
        for (active, option) in [
            (
                a.named && !matches!(c.format, Gif | Png | WebP),
                "--format gif / png / webp",
            ),
            (a.explicit_cut || a.cut_options, "--cut"),
            (
                a.animate || a.frames || a.delay.is_some(),
                "--animate / --frames / --delay",
            ),
            (
                c.crop || c.scan || c.trim.is_some(),
                "--crop / --scan / --trim",
            ),
            (
                a.dpi || c.print_h_cm.is_some() || c.print_w_cm.is_some(),
                "--dpi / cm / mm",
            ),
            (
                c.merge || c.preview_dir.is_some() || c.keep_exif,
                "--merge / --preview / --exif",
            ),
            (
                (c.quality_explicit || c.lossless) && (!a.named || c.format != WebP),
                "--quality / --lossless → --format webp",
            ),
            (c.quality_explicit && c.lossless, "--quality / --lossless"),
            (c.max_bytes.is_some(), "--max"),
            (
                c.baseline || c.progressive || c.bg_color.is_some(),
                "--baseline / --progressive / --bg",
            ),
            (
                paths.is_empty() && !std::io::stdin().is_terminal(),
                "stdin → file",
            ),
        ] {
            if active {
                return Err(conflict(c, &format!("--video / {option}")));
            }
        }
        for path in paths {
            local(Path::new(path))?;
        }
        Ok(())
    }
}

pub(crate) fn extension(p: &Path) -> bool {
    p.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(s)))
}

// Do not give MF a user-supplied URL. Reject network paths, including mapped
// drives and link redirection, before file discovery or opening a video.
pub(crate) fn local(path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let abs = std::path::absolute(path)?;
        let mut parts = abs.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            bail!("--video · local file")
        };
        let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
            bail!("--video · UNC")
        };
        let drive = [u16::from(letter), 58, 92, 0];
        ensure!(
            matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3 | 5 | 6),
            "--video · local drive"
        );
        let mut here = PathBuf::from(prefix.as_os_str());
        for part in parts {
            here.push(part);
            if let Component::Normal(s) = part {
                ensure!(!s.to_string_lossy().contains(':'), "--video · local file");
                let meta = match fs::symlink_metadata(fs_path(&here)) {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                    Err(e) => return Err(e.into()),
                };
                // On Windows symlink_metadata classifies name-surrogate
                // reparse tags (including junctions) as symlinks. Cloud Files
                // directories may carry a non-redirecting tag.
                ensure!(!meta.is_symlink(), "--video · link");
            }
        }
    }
    Ok(())
}

static CANCELLED: AtomicBool = AtomicBool::new(false);
fn check_cancel() -> Result<()> {
    ensure!(!CANCELLED.load(Ordering::Relaxed), "Ctrl+C");
    Ok(())
}
pub(crate) fn cancelled() -> bool {
    CANCELLED.load(Ordering::Relaxed)
}

#[cfg(windows)]
mod cancel {
    use super::*;
    type Handler = unsafe extern "system" fn(u32) -> i32;
    extern "system" {
        fn SetConsoleCtrlHandler(handler: Handler, add: i32) -> i32;
    }
    unsafe extern "system" fn interrupt(code: u32) -> i32 {
        if code > 1 {
            return 0;
        }
        CANCELLED.store(true, Ordering::Relaxed);
        1
    }
    pub(super) struct Guard;
    impl Guard {
        pub fn install() -> Result<Self> {
            CANCELLED.store(false, Ordering::Relaxed);
            if unsafe { SetConsoleCtrlHandler(interrupt, 1) } == 0 {
                let err = std::io::Error::last_os_error();
                // A detached process may have no console to signal it.
                if err.raw_os_error() != Some(6) {
                    return Err(err.into());
                }
            }
            Ok(Self)
        }
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                SetConsoleCtrlHandler(interrupt, 0);
            }
        }
    }
}

struct Strings {
    mode: &'static str,
    video: &'static str,
    drop: &'static str,
    length: &'static str,
    all: &'static str,
    clip: &'static str,
    units: &'static str,
    source: &'static str,
    example: &'static str,
    command: &'static str,
    begin: &'static str,
    enter: &'static str,
    duration: &'static str,
    rest: &'static str,
    retry: &'static str,
    large: &'static str,
    smaller: &'static str,
    shorter: &'static str,
}

fn strings(l: lang::Lang) -> Strings {
    use lang::Lang::*;
    match l {
        En => Strings {
            mode: "Mode:",
            video: "Video",
            drop: "Drop a video or folder onto",
            length: "Video length",
            all: "Type all for the whole video.",
            clip: "For a clip, enter the start, then the duration in the next field.",
            units: "Seconds or time",
            source: "Source file",
            example: "Example",
            command: "Command line",
            begin: "Start",
            enter: "Press Enter to start at 0. Press it twice for the first 15 seconds.",
            duration: "Duration",
            rest: "Type 6 for 6 seconds, all to go to the end, or press Enter for 15 s.",
            retry: "Try again. Use seconds or m:ss and leave at least 0.02 s.",
            large: "The GIF may be large.",
            smaller: "For a smaller GIF, use --size 1280 (long edge in pixels).",
            shorter: "To keep only 15 seconds, use --duration 15.",
        },
        Ru => Strings {
            mode: "Режим:",
            video: "Видео",
            drop: "Перетащите видео или папку на",
            length: "Длина видео",
            all: "Введите all, чтобы взять весь ролик.",
            clip: "Для фрагмента введите начало, затем в следующем поле — длительность.",
            units: "Секунды или время",
            source: "Исходный файл",
            example: "Пример",
            command: "Командная строка",
            begin: "Начало",
            enter: "Enter — с начала. Два раза Enter — первые 15 секунд.",
            duration: "Длительность",
            rest: "Введите 6 для 6 секунд, all — до конца или нажмите Enter для 15 секунд.",
            retry: "Повторите ввод в секундах или м:сс. Нужно хотя бы 0,02 с видео.",
            large: "GIF может занять много места.",
            smaller: "Чтобы уменьшить файл, используйте --size 1280 (пикселей по длинной стороне).",
            shorter: "Чтобы оставить только 15 секунд, используйте --duration 15.",
        },
        Uk => Strings {
            mode: "Режим:",
            video: "Відео",
            drop: "Перетягніть відео або папку на",
            length: "Тривалість відео",
            all: "Введіть all, щоб узяти все відео.",
            clip: "Для фрагмента введіть початок, потім у наступному полі — тривалість.",
            units: "Секунди або час",
            source: "Вхідний файл",
            example: "Приклад",
            command: "Командний рядок",
            begin: "Початок",
            enter: "Двічі натисніть Enter для перших 15 секунд.",
            duration: "Тривалість",
            rest: "Введіть 6 для 6 секунд, all — до кінця або натисніть Enter для 15 секунд.",
            retry: "Введіть час у секундах або м:сс. Потрібно хоча б 0,02 с відео.",
            large: "GIF може зайняти багато місця.",
            smaller: "Щоб зменшити файл, використайте --size 1280 (пікселів по довгій стороні).",
            shorter: "Щоб залишити лише 15 секунд, використайте --duration 15.",
        },
        De => Strings {
            mode: "Modus:",
            video: "Video",
            drop: "Video oder Ordner hier ablegen",
            length: "Videolänge",
            all: "Für das ganze Video all eingeben.",
            clip: "Für einen Ausschnitt zuerst den Start eingeben, im nächsten Feld die Dauer.",
            units: "Sekunden oder Zeit",
            source: "Quelldatei",
            example: "Beispiel",
            command: "Befehlszeile",
            begin: "Start",
            enter: "Zweimal Enter wählt die ersten 15 Sekunden.",
            duration: "Dauer",
            rest: "6 für 6 Sekunden, all bis zum Ende oder Enter für 15 Sekunden.",
            retry: "Zeit in Sekunden oder m:ss eingeben. Mindestens 0,02 s nötig.",
            large: "Die GIF-Datei kann groß werden.",
            smaller: "Für eine kleinere Datei --size 1280 verwenden (lange Seite in Pixeln).",
            shorter: "Für nur 15 Sekunden --duration 15 verwenden.",
        },
        Es => Strings {
            mode: "Modo:",
            video: "Vídeo",
            drop: "Arrastra un vídeo o una carpeta a",
            length: "Duración del vídeo",
            all: "Escribe all para convertir todo el vídeo.",
            clip: "Para un fragmento, indica el inicio y en el siguiente campo la duración.",
            units: "Segundos o tiempo",
            source: "Archivo original",
            example: "Ejemplo",
            command: "Línea de comandos",
            begin: "Inicio",
            enter: "Pulsa Enter dos veces para los primeros 15 segundos.",
            duration: "Duración",
            rest: "Escribe 6 para 6 segundos, all hasta el final o pulsa Enter para 15 s.",
            retry: "Usa segundos o m:ss. Se necesitan al menos 0,02 s de vídeo.",
            large: "El GIF puede ocupar mucho espacio.",
            smaller: "Para reducir el tamaño, usa --size 1280 (lado largo en píxeles).",
            shorter: "Para guardar solo 15 segundos, usa --duration 15.",
        },
        Fr => Strings {
            mode: "Mode :",
            video: "Vidéo",
            drop: "Déposez une vidéo ou un dossier sur",
            length: "Durée de la vidéo",
            all: "Tapez all pour convertir toute la vidéo.",
            clip: "Pour un extrait, indiquez le début puis la durée dans le champ suivant.",
            units: "Secondes ou temps",
            source: "Fichier source",
            example: "Exemple",
            command: "Ligne de commande",
            begin: "Début",
            enter: "Deux appuis sur Entrée sélectionnent les 15 premières secondes.",
            duration: "Durée",
            rest: "Tapez 6 pour 6 secondes, all pour aller à la fin ou Entrée pour 15 s.",
            retry: "Utilisez les secondes ou m:ss. Il faut au moins 0,02 s de vidéo.",
            large: "Le GIF risque d’être volumineux.",
            smaller: "Pour un fichier plus petit, utilisez --size 1280 (grand côté en pixels).",
            shorter: "Pour limiter la durée à 15 secondes, utilisez --duration 15.",
        },
        El => Strings {
            mode: "Λειτουργία:",
            video: "Βίντεο",
            drop: "Σύρετε ένα βίντεο ή φάκελο στο",
            length: "Διάρκεια βίντεο",
            all: "Γράψτε all για όλο το βίντεο.",
            clip: "Για απόσπασμα δώστε την αρχή και στο επόμενο πεδίο τη διάρκεια.",
            units: "Δευτερόλεπτα ή χρόνος",
            source: "Αρχικό αρχείο",
            example: "Παράδειγμα",
            command: "Γραμμή εντολών",
            begin: "Αρχή",
            enter: "Πατήστε Enter δύο φορές για τα πρώτα 15 δευτερόλεπτα.",
            duration: "Διάρκεια",
            rest: "Δώστε 6 για 6 δευτ., all μέχρι το τέλος ή Enter για 15 δευτ.",
            retry: "Δώστε δευτερόλεπτα ή m:ss. Χρειάζονται τουλάχιστον 0,02 δευτ.",
            large: "Το GIF μπορεί να είναι μεγάλο.",
            smaller: "Για μικρότερο αρχείο, βάλτε --size 1280 (μεγάλη πλευρά σε pixel).",
            shorter: "Για μόνο 15 δευτερόλεπτα, βάλτε --duration 15.",
        },
        Fil => Strings {
            mode: "Mode:",
            video: "Video",
            drop: "I-drop ang video o folder sa",
            length: "Haba ng video",
            all: "I-type ang all para sa buong video.",
            clip: "Para sa bahagi, ilagay ang simula, saka ang tagal sa susunod na patlang.",
            units: "Segundo o oras",
            source: "Orihinal na file",
            example: "Halimbawa",
            command: "Command line",
            begin: "Simula",
            enter: "Pindutin ang Enter nang dalawang beses para sa unang 15 segundo.",
            duration: "Tagal",
            rest: "6 para sa 6 na segundo, all hanggang dulo, o Enter para sa 15 segundo.",
            retry: "Gumamit ng segundo o m:ss. Kailangan ng hindi bababa sa 0.02 s.",
            large: "Maaaring malaki ang GIF.",
            smaller: "Para sa mas maliit na file, gamitin ang --size 1280 (mahabang gilid sa pixel).",
            shorter: "Para sa 15 segundo lang, gamitin ang --duration 15.",
        },
    }
}

pub(crate) use timing::clock;
#[cfg(windows)]
pub(crate) use decoder::preview_duration;
#[cfg(not(windows))]
pub(crate) fn preview_duration(_: &Path) -> Option<i64> { None }

pub(crate) fn select_clip(lang: lang::Lang, total: i64) -> Result<Option<(i64, Option<i64>)>> {
    match timing::choose(
        150_000, None, total, &strings(lang),
        std::io::stdin().lock(), std::io::stderr().lock(),
    ) {
        Ok(range) => Ok(Some(range)),
        Err(e) if e.is::<timing::Back>() => Ok(None),
        Err(e) => Err(e),
    }
}

// Only after validation, so an explicit incompatible format or Cut option
// is still reported. Use the same settings for a preset opened without input.
pub(crate) fn prepare(c: &mut Config) {
    if !c.motion.named {
        c.format = Gif;
    }
    c.motion.apng = c.format == Png;
    c.cut = false;
    let text = strings(c.lang);
    let plays = match c.motion.plays {
        None | Some(0) => "∞".to_owned(),
        Some(n) => n.to_string(),
    };
    let mut labels = vec![
        (text.mode, format!("{} → {}", text.video, format_name(c))),
        ("FPS:", c.motion.video.frame_rate().to_string()),
        (msg().label_plays, plays),
    ];
    if let Some(start) = c.motion.video.start {
        labels.push((text.begin, clock(start)));
    }
    if let Some(duration) = c.motion.video.duration {
        labels.push((text.duration, clock(duration)));
    }
    if let Some(speed) = c.motion.video.speed {
        use lang::Lang::*;
        let label = match c.lang {
            En => "Speed:",
            Ru => "Скорость:",
            Uk => "Швидкість:",
            De => "Tempo:",
            Es => "Velocidad:",
            Fr => "Vitesse :",
            El => "Ταχύτητα:",
            Fil => "Bilis:",
        };
        labels.push((label, format!("{}×", speed as f64 / 1000.)));
    }
    banner_with(c, &labels);
}

pub(crate) fn show_help(c: &mut Config, preset: Option<&Path>) {
    prepare(c);
    print_help_table();
    eprintln!();
    if crate::desktop::packaged() {
        return;
    }
    if let Some(name) = preset.and_then(Path::file_name) {
        eprintln!("  {} {}", strings(c.lang).drop, name.to_string_lossy());
    } else {
        eprintln!("  SeaMaestro.exe --video recording.mp4");
    }
    eprintln!();
}

pub(super) fn process(inputs: &CollectedInputs, c: &mut Config) -> Result<()> {
    ensure!(
        !inputs.entries.is_empty(),
        "--video · 0 · MP4 / MOV / MKV / WebM / AVI"
    );
    if inputs.entries.iter().any(|e| !extension(&e.file)) {
        return Err(conflict(c, "--video · MP4 / MOV / MKV / WebM / AVI"));
    }
    #[cfg(windows)]
    let _signals = cancel::Guard::install()?;
    prepare(c);
    c.motion.batch = inputs.directory_output();
    resolve_invocation_output(c, inputs)?;
    if let Some(file) = c.explicit_output_file() {
        validate_file_format(c, file)?;
        ensure!(!extension(file), "--output · {}", format_name(c));
    }
    if c.motion.batch
        && c.output_dir().is_some_and(|p| {
            p.extension().is_some_and(|s| {
                ["gif", "png", "apng", "webp"]
                    .iter()
                    .any(|e| s.eq_ignore_ascii_case(e))
            }) && !fs_path(p).is_dir()
        })
        && !c.output.as_deref().is_some_and(has_trailing_dir_sep)
    {
        return Err(conflict(c, "--output <DIR>"));
    }
    let explicit = c.allows_explicit_replace();
    let (jobs, bases) = plan_multi_pool_tasks(&partition_into_pools(inputs.entries.clone()), c)?;
    let total = jobs.len();
    captain_log(total);
    let show_preset_hint = !c.motion.batch
        && !c.no_pause
        && std::io::stdin().is_terminal()
        && std::io::stderr().is_terminal();
    let voyage = Instant::now();
    let mut errors = inputs.error_count;
    let (mut written, mut frames, mut before, mut after) = (0usize, 0u64, 0u64, 0u64);
    let settings = &c.motion.video;
    let clip = settings.start.unwrap_or(0) != 0 || settings.duration.is_some();
    let format = format_name(c);
    let text = strings(c.lang);
    if c.menu_job && std::io::stderr().is_terminal() {
        eprintln!("  Ctrl+C · {}", crate::console_text::labels(c.lang).cancel);
    }
    for (n, (input, out)) in jobs.into_iter().enumerate() {
        check_cancel()?;
        let index = n + 1;
        if !c.menu_job {
            eprintln!("  [{index}/{total}] {}", input.display());
        }
        let started = Instant::now();
        match run_safely(|| convert(&input, &out, c, show_preset_hint, explicit, index, total)) {
            Ok((path, count, source_bytes, bytes)) => {
                written += 1;
                frames += count;
                before = before.saturating_add(source_bytes);
                after = after.saturating_add(bytes);
                if c.menu_job {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let detail = if total > 1 {
                        format!(" · {} {count} · {} → {}", msg().label_frames, human_size(source_bytes), human_size(bytes))
                    } else { String::new() };
                    eprintln!("  ✓ {name}{detail}");
                } else {
                    eprintln!("  {} {count} · {} {} → {format} {} · {}", msg().label_frames,
                              text.source, human_size(source_bytes), human_size(bytes), path.display());
                }
            }
            Err(e) => {
                HAD_ERRORS.store(true, Ordering::Relaxed);
                if total == 1 || cancelled() {
                    return Err(e);
                }
                errors += 1;
                eprintln!("  {} {} · {e:#}", msg().mayday_captain, input.display());
            }
        }
        if c.profile {
            eprintln!("  --video · {:.3} s", started.elapsed().as_secs_f64());
        }
    }
    let result = format!("{written} {format} · {} {frames}", msg().label_frames);
    voyage_summary(Voyage::Saved(result), voyage.elapsed(), errors, (!clip).then_some((before, after)));
    if written > 0 {
        if clip {
            eprintln!("  {} {} · {format} {}", text.source, human_size(before), human_size(after));
        }
        for base in bases {
            eprintln!("  {}", msg().output_label.replacen("{}", &output_location(&base), 1));
        }
    }
    finish_voyage(false, errors == 0, !clip && after < before);
    Ok(())
}

#[cfg(not(windows))]
fn convert(_: &Path, _: &Path, _: &Config, _: bool, _: bool, _: usize, _: usize) -> Result<(PathBuf, u64, u64, u64)> {
    bail!("--video · Windows Media Foundation")
}

// Reuse the existing pool for colour conversion and palette work. Avoid
// dispatch for small frames and bound per-stripe histograms and caches.
fn stripes(pixels: usize) -> usize {
    (pixels / (512 * 1024)).clamp(1, rayon::current_num_threads().min(8))
}

// Measure wall time at the caller. A queued writer can overlap the next
// decode, so its submission and final drain are not encoder CPU times.
fn measured<T>(enabled: bool, total: &mut Duration, work: impl FnOnce() -> T) -> T {
    if !enabled {
        return work();
    }
    let start = Instant::now();
    let result = work();
    *total += start.elapsed();
    result
}

#[cfg(windows)]
fn progress(total: Option<u64>, ui: &crate::console_text::Labels) -> Option<ProgressBar> {
    if !std::io::stderr().is_terminal() {
        return None;
    }
    let pb = total.map_or_else(ProgressBar::new_spinner, ProgressBar::new);
    if pb.is_hidden() {
        return None;
    }
    let mut template = "{spinner:.green} [{elapsed}] {msg}".to_owned();
    if total.is_some() {
        template.push_str(" {wide_bar:.cyan/blue} {percent}% · ");
        template.push_str(ui.eta);
        template.push_str(" ≈ {eta}");
    }
    pb.set_style(ProgressStyle::with_template(&template).unwrap().progress_chars("█▓▒░ "));
    pb.enable_steady_tick(Duration::from_millis(100));
    Some(pb)
}

// Legacy terminals can redraw the current line with CR but have no
// indicatif bar. Remember its width so a warning, completion or error
// never leaves an old percentage behind. Never touch redirected output.
#[cfg(windows)]
#[derive(Default)]
struct PlainProgress(usize);

#[cfg(windows)]
impl PlainProgress {
    fn show(&mut self, line: &str) {
        let width = unicode_width::UnicodeWidthStr::width(line);
        let pad = self.0.saturating_sub(width);
        eprint!("\r{line}{:pad$}", "");
        self.0 = width;
    }

    fn clear(&mut self) {
        let width = std::mem::take(&mut self.0);
        if width > 0 {
            eprint!("\r{:width$}\r", "");
        }
    }
}

#[cfg(windows)]
fn convert(
    input: &Path,
    target: &Path,
    c: &Config,
    show_preset_hint: bool,
    explicit: bool,
    index: usize,
    total: usize,
) -> Result<(PathBuf, u64, u64, u64)> {
    local(input)?;
    let mut read = Duration::ZERO;
    let mut rgb = Duration::ZERO;
    let mut transform = Duration::ZERO;
    let mut output = Duration::ZERO;
    let mut samples = 0u64;
    let source_bytes = fs::metadata(fs_path(input))?.len();
    let mut src = decoder::Source::open(input)?;
    let mut read_sample = |src: &mut decoder::Source| measured(c.profile, &mut read, || src.read());
    let settings = &c.motion.video;
    let text = strings(c.lang);
    let gif = c.format == Gif;
    let format = format_name(c);
    let length = if src.info.duration > 0 {
        timing::clock(src.info.duration)
    } else {
        "?".into()
    };
    if !c.menu_job {
        eprintln!("  {} · {}    {} · {length}", text.source, human_size(source_bytes), text.length);
    }
    let (start, end, limit) = timing::interval(settings, src.info.duration)?;
    let fps = settings.frame_rate();
    let speed = settings.speed.unwrap_or(1000);
    let mut grid = timing::Grid::scaled(fps, limit - start, speed, gif);
    ensure!(
        grid.ticks(end - start) >= grid.units / 50,
        "{format} · --speed · ≥ 0.02 s"
    );
    // Some codecs expose the visible aperture only on the first sample.
    let (origin, mut duration) = read_sample(&mut src)?.context("0 frames")?;
    let i = src.info;
    src.advance();
    let wide =
        (u64::from(i.width) * u64::from(i.par_x) + u64::from(i.par_y) / 2) / u64::from(i.par_y);
    ensure!((1..=32768).contains(&wide), "video PAR");
    let source = match i.rotation {
        0 | 180 => (wide as u32, i.height),
        90 | 270 => (i.height, wide as u32),
        _ => bail!("rotation {}", i.rotation),
    };
    let dims = c
        .target_size
        .as_ref()
        .map_or(source, |s| planned_dims(s, source.0, source.1));
    ensure!(
        dims.0.min(dims.1) > 0 && dims.0.max(dims.1) <= 32768,
        "{}×{}",
        dims.0,
        dims.1
    );
    let source_pixels = u64::from(i.width) * u64::from(i.height);
    let view = wide * u64::from(i.height);
    let pixels = u64::from(dims.0) * u64::from(dims.1);
    // One active and one pending sample, resize/rotation scratch, full RGB
    // canvas, indexed patch and worst-case encoder storage. No clip-sized queue.
    let need = source_pixels * 12
        + view * 8
        + pixels * 24
        + 4 * 1024 * 1024
        + if gif {
            palette::extra_bytes(pixels as usize)
        } else {
            encode_need_for(dims.0, dims.1, c.format).max(pixels * 20)
        };
    let budget = mem_budget();
    ensure!(
        pixels.max(view).max(source_pixels) * 4 <= decode::max_alloc() && budget.try_acquire(need),
        "RAM · {} · --size 1280",
        human_size(need)
    );
    let _permit = MemPermit { budget, need };
    // One patch is covered above. Reserve raw indices, worst-case LZW
    // expansion, buffer growth and scratch for each extra worker, plus
    // one shared spare mapping for palette trials. Never wait for more
    // memory while holding the main video permit.
    let mut depth = 1;
    let mut _queue_memory = None;
    if gif && pixels >= 32768 && rayon::current_thread_index().is_none() {
        let slot = pixels * 5 + 512 * 1024;
        for n in (2..=rayon::current_num_threads().min(3)).rev() {
            let need = slot * (n - 1) as u64 + palette::spare_bytes(pixels as usize);
            if budget.try_acquire(need) {
                _queue_memory = Some(MemPermit { budget, need });
                depth = n;
                break;
            }
        }
    }
    if c.menu_job {
        let name = input.file_name().unwrap_or_default().to_string_lossy();
        eprintln!("  [{index}/{total}] {} · {}×{} → {format} {}×{}",
                  short_name(&name, 34), source.0, source.1, dims.0, dims.1);
    } else {
        eprintln!("  {}×{} → {format} {}×{} · {fps} fps", source.0, source.1, dims.0, dims.1);
    }
    if end < i64::MAX {
        if !c.menu_job || start != 0 || settings.duration.is_some() {
            eprintln!("  {} → {}", timing::clock(start), timing::clock(end));
        }
        if speed != 1000 {
            eprintln!(
                "  {format} · {:.3} s",
                grid.ticks(end - start) as f64 / grid.units as f64
            );
        }
    }
    let edge = dims.0.max(dims.1);
    if edge > 1920 || grid.ticks(end - start) > 60 * grid.units {
        eprintln!("  ⚠ {}", text.large.replace("GIF", format));
        if edge > 1280 {
            eprintln!("    {}", text.smaller.replace("GIF", format));
            if !c.menu_job && show_preset_hint && c.target_size.is_none() && fps == 10 && gif && settings.speed.is_none() && !desktop::packaged() {
                eprintln!("    {} SeaMaestro_video_1280.exe", text.drop);
            }
        }
        if end - start > 15 * SEC {
            eprintln!("    {}", text.shorter);
        }
    }
    let mut at = 0i64;
    // Seek only for distant clips. Always retain the sample displayed at S,
    // even when its PTS is earlier. Fall back to a sequential pass on overshoot.
    if start > 3 * SEC && src.seek(start - SEC).is_ok() {
        let first = read_sample(&mut src)?;
        if let Some((p, d)) = first.filter(|(p, _)| p.saturating_sub(origin) <= start) {
            at = p.checked_sub(origin).context("PTS")?;
            duration = d;
            src.advance();
        } else {
            src.seek(0)?;
            let (p, d) = read_sample(&mut src)?.context("seek")?;
            at = p.checked_sub(origin).context("PTS")?;
            duration = d;
            src.advance();
        }
    }
    ensure_dir(target)?;
    let (mut guard, file) = create_exclusive_temp_near(target)?;
    let meter = file.try_clone()?;
    let ui = crate::console_text::labels(c.lang);
    let total = (end < i64::MAX).then(|| grid.ticks(end - start));
    let terminal = std::io::stderr().is_terminal();
    if terminal && !c.menu_job {
        eprintln!("  Ctrl+C · {}", ui.cancel);
    }
    let pb = progress(total, ui);
    // Check the destination, including an explicit output on another volume.
    // Inform only. No duration limit, size prediction or automatic truncation.
    let mut disk_warned = false;
    let mut last_check = None::<Instant>;
    let mut plain = PlainProgress::default();
    let mut check_disk = |plain: &mut PlainProgress| {
        if disk_warned || last_check.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
            return;
        }
        last_check = Some(Instant::now());
        if let Some(free) = target.parent().and_then(desktop::disk_space).filter(|&b| b < 512 * 1024 * 1024) {
            let line = format!("  ⚠ {} · {}", ui.disk, human_size(free));
            if let Some(bar) = &pb {
                bar.println(line);
            } else {
                plain.clear();
                eprintln!("{line}");
            }
            disk_warned = true;
        }
    };
    check_disk(&mut plain);
    let mut out = BufWriter::new(file);
    let count = std::thread::scope(|scope| -> Result<u64> {
        let mut stream = delivery::Delivery::new(&mut out, scope, dims, c, depth)?;
        let mut tail = None;
        let mut short_penultimate = None;
        let mut update = Instant::now();
        let mut repeats = 0u32;
        let elapsed = loop {
            let next = read_sample(&mut src)?;
            let until = if let Some((p, _)) = next {
                p.checked_sub(origin).context("PTS")?
            } else {
                let last = at.checked_add(duration).context("PTS")?;
                ensure!(duration > 0 || i.duration > 0, "video · EOF");
                if i.duration > 0 {
                    // Clean EOS can precede the presentation end (audio tail
                    // or a still display). MF can also report clean EOS for an
                    // incomplete MP4. Check the file bounds before holding it.
                    if last < end && ticks(last.max(0)) < ticks(end) {
                        decoder::check_tail(input)?;
                    }
                    // An edit can trim a final frame. Honour the advertised
                    // end unless an actual video sample starts at or beyond it
                    // (e.g. estimated transport stream duration).
                    if at >= i.duration {
                        last
                    } else {
                        i.duration
                    }
                } else {
                    last
                }
            };
            ensure!(until >= at, "video · PTS {until} < {at}");
            repeats = if until == at { repeats + 1 } else { 0 };
            ensure!(repeats < 1024, "video · PTS {at}");
            let bound = until.min(limit);
            if bound > start && until > at {
                let dt = grid.until(bound - start);
                if dt > 0 {
                    samples += 1;
                    let mut image = measured(c.profile, &mut rgb, || src.image())?;
                    let start_transform = c.profile.then(Instant::now);
                    if wide != u64::from(i.width) {
                        image = resize_for_canvas(&image, wide as u32, i.height)?;
                    }
                    image = match i.rotation {
                        90 => crate::quarter_turn::rotate(&image, true),
                        180 => image.rotate180(),
                        270 => crate::quarter_turn::rotate(&image, false),
                        _ => image,
                    };
                    if let Some(size) = &c.target_size {
                        image = apply_resize(image, size, None)?.0;
                    }
                    if c.grayscale {
                        image = image.grayscale();
                    }
                    if c.sharpen {
                        image = sharpen_par(image, 1, false);
                    }
                    // Keep the last selected display until the next selection.
                    // EOF may fall inside this slot, even on a nominally CFR file.
                    let image = image.into_rgb8();
                    if let Some(t) = start_transform {
                        transform += t.elapsed();
                    }
                    if let Some((previous, delay)) = tail.replace((image, dt)) {
                        // At <= 30 fps only a slot shortened for the requested
                        // endpoint can be this short before the final display.
                        // Keep the earlier frame adjustable until actual EOF.
                        if gif && delay == 2 {
                            // Both RGB images are already in hand. No further
                            // display is possible after reaching the last slot.
                            ensure!(grid.elapsed == grid.ticks(limit - start), "GIF timing");
                            short_penultimate = Some(previous);
                        } else {
                            let next = &tail.as_ref().context("video lookahead")?.0;
                            measured(c.profile, &mut output, || {
                                stream.push(previous, delay, next)
                            })?;
                        }
                    }
                }
            }
            if update.elapsed().as_millis() >= 150 {
                check_disk(&mut plain);
                if terminal {
                    let current = grid.elapsed as f64 / grid.units as f64;
                    let timing = match total {
                        Some(n) => format!("{current:.1}/{:.1} s", n as f64 / grid.units as f64),
                        None => format!("{current:.1} s · {} {samples}", msg().label_frames),
                    };
                    let line = format!("{timing} · {format} {:.2} MB", meter.metadata()?.len() as f64 / 1e6);
                    if let Some(bar) = &pb {
                        bar.set_message(line);
                        bar.set_position(grid.elapsed);
                    } else {
                        // Some terminal hosts suppress indicatif drawing. Keep
                        // duration and byte count visible without ANSI escapes.
                        if let Some(n) = total {
                            let percent = (grid.elapsed.saturating_mul(100) / n).min(100);
                            plain.show(&format!("  {percent:3}% · {line}"));
                        } else {
                            plain.show(&format!("  {line}"));
                        }
                    }
                }
                update = Instant::now();
            }
            if bound >= limit || next.is_none() {
                ensure!(bound > start, "--start · EOF");
                break grid.ticks(bound - start);
            }
            duration = next.unwrap().1;
            at = until;
            src.advance();
        };
        check_cancel()?;
        let (last, delay) = tail.context("video · EOF")?;
        ensure!(elapsed >= grid.units / 50, "{format} · ≥ 0.02 s");
        let remaining = elapsed
            .checked_sub(grid.elapsed - delay)
            .context("video · PTS")?;
        let count = measured(c.profile, &mut output, || {
            stream.finish(short_penultimate, last, remaining, elapsed)
        })?;
        if let Some(bar) = &pb {
            bar.finish_and_clear();
        }
        Ok(count)
    });
    plain.clear();
    let count = count?;
    let finalize = c.profile.then(Instant::now);
    out.flush()?;
    if c.format == Png {
        delivery::finish_png(&mut out, guard.path(), count, c.motion.plays.unwrap_or(0))?;
    }
    let bytes = meter.metadata()?.len();
    drop(out);
    drop(meter);
    check_cancel()?;
    let path = finalize_staged_file(guard.path(), target, explicit)?;
    guard.disarm();
    if let Some(t) = finalize {
        eprintln!("  video_ms samples={samples} mf_read={} rgb={} transform={} submit_drain={} finalize={}",
            read.as_millis(),rgb.as_millis(),transform.as_millis(),output.as_millis(),t.elapsed().as_millis());
    }
    Ok((path, count, source_bytes, bytes))
}

fn finish_tail<W: Write + Send>(
    stream: &mut palette::Stream<W>,
    short: Option<image::RgbImage>,
    last: image::RgbImage,
    remaining: u64,
    elapsed: u64,
) -> Result<()> {
    if remaining == 1 {
        if elapsed == 3 {
            // Two displays cannot fit in 30 ms. Keep the one at time zero.
            return stream.push(short.context("GIF timing")?.as_raw(), 3);
        }
        stream.shorten_last(1)?;
    }
    if let Some(previous) = short {
        stream.push(previous.as_raw(), 2)?;
    }
    if remaining != 0 {
        stream.push(last.as_raw(), remaining.max(2))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_short_tail_preserves_duration_and_minimum_delay() {
        let rgb = |v| image::RgbImage::from_pixel(1, 1, image::Rgb([v; 3]));
        for (prefix, total, expected) in [
            (&[3, 4][..], 10, &[3, 3, 2, 2][..]),
            (&[3, 4][..], 11, &[3, 4, 2, 2][..]),
            (&[][..], 3, &[3][..]),
        ] {
            let mut bytes = Vec::new();
            let mut stream = palette::Stream::new(&mut bytes, (1, 1), 0);
            for (n, &t) in prefix.iter().enumerate() {
                stream.push(&[n as u8; 3], t).unwrap();
            }
            let left = total - prefix.iter().sum::<u64>() - 2;
            finish_tail(&mut stream, Some(rgb(2)), rgb(3), left, total).unwrap();
            stream.finish(total).unwrap();
            let mut reader = gif::DecodeOptions::new()
                .read_info(bytes.as_slice())
                .unwrap();
            let mut actual = Vec::new();
            while let Some(f) = reader.read_next_frame().unwrap() {
                actual.push(f.delay);
            }
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn video_preset_and_cli_share_rules() {
        for stem in ["SeaMaestro_video_960_fps15", "SeaMaestroCutvideo960fps15"] {
            let mut cfg = Config::from_stem(stem).unwrap();
            assert!(cfg.motion.video.enabled);
            assert!(matches!(cfg.target_size, Some(Size::LongEdge(960))));
            assert_eq!(cfg.motion.video.fps, Some(15));
            assert!(!cfg.motion.explicit_cut);
            let args = normalize_oneline_args(
                [
                    "sm",
                    "--fps30",
                    "--start",
                    "0:01,25",
                    "--duration",
                    "all",
                    "--loop",
                    "2",
                ]
                .map(String::from)
                .to_vec(),
            );
            let matches = cli_command().try_get_matches_from(args).unwrap();
            let cli = Cli::from_arg_matches(&matches).unwrap();
            apply_cli_flags(&mut cfg, &cli, &matches).unwrap();
            let v = &cfg.motion.video;
            assert_eq!(v.fps, Some(30));
            assert_eq!(v.start, Some(12_500_000));
            assert!(v.all);
            assert_eq!(cfg.motion.plays, Some(2));
            v.validate(&cfg, &["demo.mp4".into()]).unwrap();
        }
        for stem in [
            "SeaMaestro_video_fps0",
            "SeaMaestrovideofps31",
            "SeaMaestro_video_fps",
        ] {
            assert!(Config::from_stem(stem).is_err(), "{stem}");
        }
    }

    #[test]
    fn video_mixed_options_fail_before_reading_input() {
        for stem in [
            "SeaMaestro_fps15",
            "SeaMaestro_video_frames",
            "SeaMaestro_video_cut",
            "SeaMaestro_video_scan",
            "SeaMaestro_video_crop",
            "SeaMaestro_video_delay500",
            "SeaMaestrovideojpeg",
            "SeaMaestro_video_animate",
        ] {
            let c = Config::from_stem(stem).unwrap();
            assert!(
                c.motion.video.validate(&c, &["demo.mp4".into()]).is_err(),
                "{stem}"
            );
        }
        for s in [
            "a.jpg",
            "a.cr3",
            "a.avif",
            "a.heic",
            "a.gif",
            "a.apng",
            "a.webp",
            "a.mp4.png",
        ] {
            assert!(!extension(Path::new(s)));
        }
        assert!(extension(Path::new("file.Mp4")));
        assert!(extension(Path::new("file.MOV")));
    }

    #[test]
    fn video_next_speed_format_and_validation() {
        for (stem, fmt) in [
            ("SeaMaestrovideowebpspeed2.6xfps15", WebP),
            ("SeaMaestro_video_png_speed2.6x", Png),
            ("SeaMaestroCut_video_apng_speed2.6x", Png),
        ] {
            let c = Config::from_stem(stem).unwrap();
            assert_eq!(c.motion.video.speed, Some(2600));
            assert!(c.motion.named && c.format == fmt);
            c.motion.video.validate(&c, &["demo.mp4".into()]).unwrap();
        }
        for value in [
            "0",
            "0.009",
            "2.1234",
            "2x",
            "NaN",
            "100.001",
            "-1",
            "1.",
            "1.2.3",
            "99999999999",
        ] {
            assert!(parse_speed(value).is_none());
        }
        for s in ["speed", "speed1", "speed0x", "speed2xx", "speed100.1x"] {
            assert!(
                Config::from_stem(&format!("SeaMaestro_video_{s}")).is_err(),
                "{s}"
            );
        }
        assert_eq!(parse_speed("0,5"), Some(500));
    }

    #[test]
    fn video_entire_input_by_default_even_without_duration_metadata() {
        use timing::interval;
        let mut s = Settings::default();
        for total in [0, 30 * SEC, 30 * SEC + 1, 7200 * SEC] {
            let end = if total > 0 { total } else { i64::MAX };
            for all in [false, true] {
                s.all = all;
                assert_eq!(interval(&s, total).unwrap(), (0, end, i64::MAX));
            }
        }
        s.all = false;
        s.start = Some(4 * SEC);
        assert_eq!(interval(&s, 0).unwrap(), (4 * SEC, i64::MAX, i64::MAX));
        s.duration = Some(20 * SEC);
        s.start = Some(27 * SEC);
        assert_eq!(
            interval(&s, 31 * SEC).unwrap(),
            (27 * SEC, 31 * SEC, 47 * SEC)
        );
        assert!(interval(&s, 27 * SEC).is_err());
    }
}
