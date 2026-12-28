//! The no-argument, terminal-only entry point. A job uses the same input
//! inventory, preset parser, validators and writers as an Explorer drop.
use super::*;
use animation::video;
use console_text::{labels, Labels};
use std::collections::{HashMap, HashSet};

fn read(prompt: &str) -> Result<Option<String>> {
    eprint!("\n  {prompt} › ");
    std::io::stderr().flush()?;
    let mut s = String::new();
    Ok((std::io::stdin().read_line(&mut s)? != 0).then(|| s.trim().to_owned()))
}

fn guide(lang: lang::Lang) {
    eprintln!("{}", help::interactive(lang, cfg!(feature = "bg")));
    eprintln!("  ↑ {}", labels(lang).scroll);
}

// Explorer quotes paths with spaces. Also accept a single pasted path
// without quotes. Backslashes are literal, including a trailing drive root.
fn paths(line: &str) -> Result<Vec<String>> {
    if !line.contains('"') && fs_path(Path::new(line)).exists() {
        return Ok(vec![line.to_owned()]);
    }
    let mut paths = Vec::new();
    let mut tail = line;
    while !tail.is_empty() {
        let (path, rest) = if let Some(q) = tail.strip_prefix('"') {
            q.split_once('"').context("… \"…\"")?
        } else {
            // Successive drops may be adjacent. A quote or a new drive
            // prefix is unambiguous here. Never split an existing single path.
            let end = tail
                .find(|c: char| c.is_whitespace() || c == '"')
                .unwrap_or(tail.len());
            let split = tail.as_bytes()[..end]
                .windows(3)
                .enumerate()
                .skip(1)
                .find(|(_, w)| {
                    w[0].is_ascii_alphabetic() && w[1] == b':' && matches!(w[2], b'\\' | b'/')
                })
                .map_or(end, |(i, _)| i);
            tail.split_at(split)
        };
        anyhow::ensure!(
            !path.is_empty() && !path.contains('"'),
            "{}",
            msg().no_valid_files
        );
        paths.push(path.to_owned());
        tail = rest.trim_start();
    }
    Ok(paths)
}

#[cfg(windows)]
fn picked_paths(picked: Vec<PathBuf>) -> Result<Vec<String>> {
    picked
        .into_iter()
        .map(|path| {
            path.into_os_string()
                .into_string()
                .map_err(|_| anyhow::anyhow!("UTF-16"))
        })
        .collect()
}

#[cfg(windows)]
fn explorer_files() -> Result<Vec<String>> {
    let files = desktop::pasted_files()?;
    anyhow::ensure!(!files.is_empty(), "{}", labels(*LANG.read().unwrap()).empty);
    picked_paths(files)
}

fn source(line: &str) -> Result<Vec<String>> {
    #[cfg(windows)]
    match line {
        // A terminal may consume Ctrl+V and send text instead. An ordinary
        // path never authorizes reading the clipboard.
        "3" | "\u{16}" => return explorer_files(),
        "1" | "2" => {
            return picked_paths(desktop::pick(if line == "2" {
                desktop::Picker::Folders
            } else {
                desktop::Picker::Files
            })?);
        }
        _ => {}
    }
    paths(line)
}

#[derive(Default)]
struct Formats(std::collections::BTreeMap<String, usize>);

impl Formats {
    fn add(&mut self, path: &Path) {
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        let name = match ext.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" | "jpe" | "jfif" => "JPEG".to_owned(),
            "tif" | "tiff" => "TIFF".to_owned(),
            "webp" => "WebP".to_owned(),
            "webm" => "WebM".to_owned(),
            _ if ext.len() <= 10
                && !ext.is_empty()
                && ext.bytes().all(|c| c.is_ascii_alphanumeric()) =>
            {
                ext.to_ascii_uppercase()
            }
            _ => "?".to_owned(),
        };
        self.record(name);
    }

    fn record(&mut self, name: String) {
        *self.0.entry(name).or_default() += 1;
    }

    fn summary(&self) -> String {
        let mut counts: Vec<_> = self.0.iter().collect();
        counts.sort_by_key(|(_, count)| std::cmp::Reverse(**count));
        let mut text = String::new();
        let mut width = 0;
        for (ext, n) in counts {
            let part = if self.0.len() == 1 {
                ext.clone()
            } else {
                format!("{n} {ext}")
            };
            if width > 0 && width + 3 + part.len() > 70 {
                text.push_str("\n    ");
                width = 0;
            }
            if width > 0 {
                text.push_str(" · ");
                width += 3;
            }
            text.push_str(&part);
            width += part.len();
        }
        text
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Photos,
    Movies,
    Clips,
    Album,
}

#[derive(Default)]
struct Group {
    count: usize,
    formats: Formats,
    frames: u64,
}

impl Group {
    fn summary(&self, title: &str) -> String {
        format!("{title}: {} ({})", self.count, self.formats.summary())
    }
}

struct Member {
    kind: Kind,
    entry: InputEntry,
    frames: u32,
}

#[derive(Default)]
struct Slides {
    albums: usize,
    photos: usize,
    clips: usize,
    clip_frames: u64,
}

// Keep the destination with the selected sources, not with a preset or
// video time range. No directories are created or reserved by the preview.
struct Location {
    source: String,
    automatic: String,
    chosen: Option<PathBuf>,
}

impl Location {
    fn new(paths: &[&Path], folders: usize, ui: &Labels) -> Self {
        let mut parts = Vec::new();
        if folders > 0 {
            parts.push(format!("{}: {folders}", ui.folders));
        }
        if folders < paths.len() {
            parts.push(format!("{}: {}", ui.files, paths.len() - folders));
        }
        let first = paths[0];
        let mut source = if paths.len() == 1 {
            output_location(first)
        } else if folders == 0 && paths.iter().all(|path| path.parent() == first.parent()) {
            String::new()
        } else {
            parts.join(" · ")
        };
        // Use the same parent as the planner, even for "." and relative paths.
        let parent = |p: &Path| p.parent().unwrap_or(p).to_owned();
        let base = parent(first);
        let shared = paths.iter().skip(1).all(|p| parent(p) == base);
        if shared && paths.len() > 1 {
            if !source.is_empty() {
                source.push_str(" · ");
            }
            source.push_str(&output_location(&base));
        }
        let removable = is_on_removable_drive(first);
        let automatic = if removable && paths.iter().skip(1).all(|p| is_on_removable_drive(p)) {
            desktop::removable_dir().map_or_else(
                |_| ui.by_source.to_owned(),
                |p| format!("USB/SD → {}", p.display()),
            )
        } else if shared && !removable {
            output_location(&base)
        } else {
            ui.by_source.to_owned()
        };
        Self {
            source,
            automatic,
            chosen: None,
        }
    }

    fn show_source(&self, ui: &Labels) {
        eprintln!("\n  {}: {}", ui.from, self.source);
    }

    // Folder controls live at the first menu for a selection. Keep the
    // same shortcuts available from Help and for recovery after a lost folder.
    fn footer(&self, ui: &Labels, top: bool) {
        if top {
            self.show_destination(ui);
            #[cfg(windows)]
            if self.chosen.is_some() {
                eprintln!("  [8] {}…    [9] {}", ui.choose_dest, ui.restore_auto);
            } else {
                eprintln!("  [8] {}…", ui.choose_dest);
            }
        }
        eprintln!("\n  [-] {}    {}", ui.back, ui.help_link());
    }

    fn show_destination(&self, ui: &Labels) {
        eprintln!();
        if let Some(path) = &self.chosen {
            eprintln!("  {}: {}", ui.destination, path.display());
        } else {
            eprintln!("  {}: {} · {}", ui.destination, self.automatic, ui.auto);
        }
    }

    fn change_here(&mut self, line: &str, ui: &Labels, top: bool) -> bool {
        let changed = self.change(line, ui);
        if changed && !top {
            self.show_destination(ui);
        }
        changed
    }

    fn change(&mut self, line: &str, ui: &Labels) -> bool {
        if line == "9" && self.chosen.is_some() {
            self.chosen = None;
            return true;
        }
        #[cfg(windows)]
        if line == "8" {
            match desktop::pick(desktop::Picker::Destination(ui.destination)) {
                Ok(mut paths) if paths.len() == 1 => self.chosen = paths.pop(),
                Ok(paths) if paths.is_empty() => {} // Cancel preserves the previous choice.
                Ok(_) => eprintln!("  ⚠ {}", ui.destination),
                Err(e) => eprintln!("  ⚠ {e:#}"),
            }
            return true;
        }
        false
    }

    fn apply(&self, c: &mut Config) -> Result<()> {
        c.menu_job = true;
        if let Some(folder) = &self.chosen {
            // The picker can never authorize a file replacement. Recheck
            // after navigation and preserve directory intent even on a race.
            let mut raw = folder.to_str().context("UTF-16")?.to_owned();
            let ui = labels(c.lang);
            let unavailable = || {
                format!(
                    "{}: {raw} · [8] {} · [9] {}",
                    ui.unavailable, ui.choose_dest, ui.restore_auto
                )
            };
            anyhow::ensure!(
                folder.is_absolute()
                    && matches!(
                        probe_output_destination(&raw).with_context(unavailable)?,
                        DestProbe::Dir
                    ),
                "{}",
                unavailable()
            );
            if !has_trailing_dir_sep(&raw) {
                raw.push(std::path::MAIN_SEPARATOR);
            }
            c.output = Some(raw);
            c.output_is_dir = true;
        }
        Ok(())
    }
}

struct Selection {
    location: Location,
    photos: Group,
    movies: Group,
    clips: Group,
    files: Vec<Member>,
    unreadable: Vec<InputEntry>,
    walk_errors: usize,
    folders: usize,
    duplicates: bool,
    duration: Option<i64>,
    bytes: Option<u64>,
}

fn unique_inputs(files: &mut Vec<InputEntry>) -> bool {
    // Keep the broadest folder that actually discovered each file, so the
    // normal tree, album order and automatic destination survive an overlap.
    let mut kept = HashMap::new();
    for (i, entry) in files.iter().enumerate() {
        let priority = (entry.direct_file, entry.root.components().count(), i);
        let best = kept
            .entry(normalized_path_key(&entry.file))
            .or_insert(priority);
        *best = priority.min(*best);
    }
    if kept.len() == files.len() {
        return false;
    }
    let keep: HashSet<_> = kept.into_values().map(|(_, _, i)| i).collect();
    let mut i = 0;
    files.retain(|_| {
        i += 1;
        keep.contains(&(i - 1))
    });
    true
}

fn check_direct_image(path: &Path) -> Result<()> {
    if path.extension().is_some_and(|ext| {
        SUPPORTED_INPUT_EXTS
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
    }) {
        return Ok(());
    }
    // Preserve extensionless photos and supported files with unusual names.
    use std::io::Read;
    let mut buf = [0; 8192];
    let n = fs::File::open(fs_path(path))?.read(&mut buf)?;
    let b = &buf[..n];
    anyhow::ensure!(
        image::guess_format(b).is_ok()
            || decode::looks_like_svg(b)
            || decode::is_jxl(b)
            || decode::is_heif(b)
            || decode::is_avif(b)
            || decode::is_raw_bytes(b),
        "{} · {}",
        msg().err_unsupported,
        path.display()
    );
    Ok(())
}

impl Selection {
    fn open(paths: &[String]) -> Result<Self> {
        anyhow::ensure!(!paths.is_empty(), "{}", msg().no_valid_files);
        for path in paths.iter().filter(|s| video::extension(Path::new(s))) {
            video::local(Path::new(path))?;
        }
        let mut extensions = SUPPORTED_INPUT_EXTS.to_vec();
        extensions.extend_from_slice(video::EXTENSIONS);
        let mut all = discover(paths, &extensions, Discovery::Menu)?;
        let duplicates = paths.len() > 1 && unique_inputs(&mut all.entries);
        anyhow::ensure!(!all.entries.is_empty(), "{}", msg().no_valid_files);
        // Summarize the effective roots once, after a file selected alongside
        // its own folder has been folded into that folder.
        let mut roots = HashSet::new();
        let sources: Vec<_> = all
            .entries
            .iter()
            .filter_map(|e| {
                if e.direct_file {
                    Some(e.file.as_path())
                } else {
                    roots.insert(&e.root).then_some(e.root.as_path())
                }
            })
            .collect();
        let folders = roots.len();
        let ui = labels(*LANG.read().unwrap());
        let mut sel = Self {
            location: Location::new(&sources, folders, ui),
            photos: Group::default(),
            movies: Group::default(),
            clips: Group::default(),
            files: Vec::new(),
            unreadable: Vec::new(),
            walk_errors: all.error_count,
            folders,
            duplicates,
            duration: Some(0),
            bytes: Some(0),
        };
        for entry in all.entries {
            let file = &entry.file;
            let (kind, frames) = if video::extension(file) {
                let duration = video::preview_duration(file);
                sel.duration = sel
                    .duration
                    .zip(duration)
                    .and_then(|(sum, t)| sum.checked_add(t));
                sel.bytes = sel.bytes.and_then(|n| {
                    video::local(file).ok()?;
                    n.checked_add(fs::metadata(fs_path(file)).ok()?.len())
                });
                sel.movies.count += 1;
                sel.movies.formats.add(file);
                (Kind::Movies, 0)
            } else {
                if entry.direct_file {
                    check_direct_image(file)?;
                }
                let clip = match animation::clip_summary(file) {
                    Ok(clip) => clip,
                    Err(err) => {
                        eprintln!("  ⚠ {} — {err:#}", file.display());
                        sel.unreadable.push(entry);
                        continue;
                    }
                };
                if let Some((format, count)) = clip {
                    sel.clips.formats.record(format.to_owned());
                    sel.clips.frames += u64::from(count);
                    sel.clips.count += 1;
                    (Kind::Clips, count)
                } else {
                    sel.photos.formats.add(file);
                    sel.photos.count += 1;
                    (Kind::Photos, 1)
                }
            };
            sel.files.push(Member {
                kind,
                entry,
                frames,
            });
        }
        anyhow::ensure!(!sel.files.is_empty(), "{}", msg().no_valid_files);
        Ok(sel)
    }

    fn show_warnings(&self, ui: &Labels) {
        self.warnings(ui);
        if self.duplicates {
            eprintln!("  {}", ui.duplicates);
        }
    }

    fn groups(&self) -> impl Iterator<Item = Kind> + '_ {
        [
            (Kind::Photos, self.photos.count),
            (Kind::Movies, self.movies.count),
            (Kind::Clips, self.clips.count),
        ]
        .into_iter()
        .filter_map(|(k, n)| (n > 0).then_some(k))
    }

    fn mixed(&self) -> bool {
        self.groups().count() > 1
    }

    fn summary(&self, kind: Kind, ui: &Labels) -> String {
        match kind {
            Kind::Photos => self.photos.summary(ui.pictures),
            Kind::Movies => self.movies.summary(ui.video),
            Kind::Clips => format!(
                "{} · {} {}",
                self.clips.summary(ui.clips),
                msg().label_frames,
                self.clips.frames
            ),
            Kind::Album => ui.combined.into(),
        }
    }

    fn members(&self, kind: Kind) -> impl Iterator<Item = &InputEntry> {
        self.files.iter().filter_map(move |m| {
            (m.kind == kind || (kind == Kind::Album && m.kind != Kind::Movies)).then_some(&m.entry)
        })
    }

    fn albums(&self, kind: Kind) -> usize {
        self.members(kind)
            .map(|e| e.file.parent())
            .collect::<HashSet<_>>()
            .len()
    }

    fn warnings(&self, ui: &Labels) {
        if self.walk_errors > 0 {
            eprintln!("  ⚠ {}", ui.incomplete_walk);
        }
        if !self.unreadable.is_empty() {
            eprintln!("  ⚠ {}: {}", ui.unreadable, self.unreadable.len());
        }
    }

    // Match animation::dispatch: the immediate parent defines one GIF.
    // Compute the preview only from albums that can actually be saved.
    fn slideshow(&self, kind: Kind) -> Slides {
        let mut slides = Slides::default();
        let bad: HashSet<_> = self.unreadable.iter().map(InputEntry::album_key).collect();
        let mut folders = HashMap::new();
        for m in &self.files {
            if m.kind == Kind::Movies || (m.kind == Kind::Clips && kind == Kind::Photos) {
                continue;
            }
            // Resolve at most once per distinct folder, and only if an input failed.
            let include = folders
                .entry(m.entry.file.parent())
                .or_insert_with(|| bad.is_empty() || !bad.contains(&m.entry.album_key()));
            if !*include {
                continue;
            }
            if m.kind == Kind::Photos {
                slides.photos += 1;
            } else {
                slides.clips += 1;
                slides.clip_frames += u64::from(m.frames);
            }
        }
        slides.albums = folders.values().filter(|&&ok| ok).count();
        slides
    }

    fn inputs(&self, kind: Kind) -> CollectedInputs {
        let entries: Vec<_> = self.members(kind).cloned().collect();
        // A failed image probe cannot be classified as a still or animation.
        // Keep it out of counts, but preserve the identity for Merge and GIF.
        // An independently selected movie has no dependency on image probes.
        let failed_files = if kind == Kind::Movies {
            Vec::new()
        } else {
            self.unreadable.clone()
        };
        let any_dir_supplied = entries.iter().chain(&failed_files).any(|e| !e.direct_file);
        CollectedInputs {
            supplied_count: entries.len() + failed_files.len() + self.walk_errors,
            any_dir_supplied,
            entries,
            error_count: self.walk_errors + failed_files.len(),
            failed_files,
        }
    }
}

fn defaults(base: &Config, video: bool) -> Config {
    if base.motion.video.enabled == video {
        return base.clone();
    }
    // No photo-only options (especially Cut or Merge) follow a video selection.
    let mut c = config_default();
    c.lang = base.lang;
    c.motion.video.enabled = video;
    c.cut = !video && cfg!(feature = "bg");
    rename::apply_cut_format_default(&mut c);
    c
}

fn preset(lang: lang::Lang, video: bool, cut: bool, text: &str) -> Result<Config> {
    let mut c = config_default();
    c.lang = lang;
    c.cut = cut && !video;
    c.motion.video.enabled = video;
    // Keep a standalone '-' for Back. Never turn '-1' or '--flag' into a preset.
    for token in text.split_whitespace().flat_map(|s| s.split(['_', '-'])) {
        let lower = token.to_lowercase();
        if token == "0" {
            c.target_size = None;
        } else {
            anyhow::ensure!(
                !token.is_empty() && token.len() <= 128 && rename::apply_token(&mut c, &lower)?,
                "{} «{}»",
                labels(lang).unknown,
                if token.is_empty() { text } else { token }
            );
        }
    }
    anyhow::ensure!(c.motion.video.enabled == video, "{}", labels(lang).video);
    if !cfg!(feature = "bg") && (c.cut || c.motion.cut_options) {
        anyhow::bail!("{}", msg().err_cut_unsupported);
    }
    if (c.print_w_cm.is_some() || c.print_h_cm.is_some()) && c.target_size.is_some() {
        anyhow::bail!("{}", msg().err_print_with_size);
    }
    resolve_print(&mut c)?;
    rename::apply_cut_format_default(&mut c);
    Ok(c)
}

fn validate(c: &mut Config, paths: &[String]) -> Result<()> {
    validate_cut_provider(c)?;
    animation::resolve_merge(c)?;
    validate_max_config(c)?;
    validate_jpeg_mode(c)?;
    c.motion.video.validate(c, paths)?;
    if c.cut && c.bg_color.is_some() {
        if let Some(reason) = cut_format_error(c) {
            anyhow::bail!("{reason}");
        }
    }
    Ok(())
}

fn menu(sel: &Selection, kind: Kind, ui: &Labels) -> Vec<(&'static str, String)> {
    let original = |name: &str| format!("{name} · {}", msg().size_original);
    let long = msg().size_long_edge.replace("{}", "1280");
    let lossless = msg().label_lossless.trim_end_matches(':');
    let mut choices = Vec::new();
    if kind == Kind::Movies {
        let n = sel.movies.count;
        choices.extend([
            ("gif 1280", format!("{n} GIF · {long}")),
            ("webp", original(&format!("{n} WebP (Q85)"))),
            ("apng", original(&format!("{n} APNG ({lossless})"))),
            ("", format!("{}…", ui.range)),
        ]);
    } else if kind == Kind::Clips {
        let n = sel.clips.count;
        let count = sel.clips.frames;
        let extract = msg().extract_frames;
        choices.extend([
            ("gif 1280", format!("{n} GIF · {long}")),
            ("apng", original(&format!("{n} APNG ({lossless})"))),
            ("frames png", original(&format!("{extract} → {count} PNG"))),
            (
                "frames jpg",
                original(&format!("{extract} → {count} JPEG (Q85)")),
            ),
        ]);
    } else if cfg!(feature = "bg") {
        choices.extend([
            ("cut jpg bgwhite", original(ui.white)),
            ("cut webp", original(ui.alpha)),
            ("cut trim png", format!("{} + {} → PNG", ui.erase, ui.trim)),
            ("nocut jpg", original(&format!("{} → JPEG (Q85)", ui.keep))),
        ]);
    } else {
        let merge = if sel.albums(Kind::Photos) > 1 {
            format!("1 PDF {}", ui.each)
        } else {
            ui.merge.into()
        };
        choices.extend([
            ("webp", original("WebP (Q85)")),
            ("png", original(&format!("PNG ({lossless})"))),
            ("avif", original("AVIF (Q85)")),
            ("merge", format!("Merge ({merge})")),
        ]);
    }
    choices
}

fn default_label(c: &Config, video: bool) -> String {
    let mut text = if video && !c.motion.named {
        "GIF".into()
    } else if video && c.format == ImageFormat::Png {
        "APNG".into()
    } else if !c.motion.named && c.motion.frames {
        "PNG".into()
    } else if c.format == ImageFormat::Jpeg && !c.merge {
        "JPEG".into()
    } else if c.motion.apng {
        "APNG".into()
    } else if c.merge {
        "Merge → PDF".into()
    } else {
        c.format.extension().to_ascii_uppercase()
    };
    if c.cut && !video {
        text = format!("{} → {text}", labels(c.lang).erase);
    }
    if !c.merge
        && !c.format.is_lossless()
        && !c.lossless
        && (!video || c.format == ImageFormat::WebP)
        && (!c.motion.frames || c.motion.named)
        && (c.max_bytes.is_none() || c.quality_explicit)
    {
        text.push_str(&format!(" (Q{})", c.quality));
    }
    // A crop, a file-size limit or a shared canvas can change the dimensions.
    if c.target_size.is_some()
        || (!c.crop && c.trim.is_none() && c.max_bytes.is_none() && !c.merge && !c.motion.animate)
    {
        text.push_str(" · ");
        text.push_str(&banner_size_value(c, msg()));
    }
    text
}

struct Named {
    config: Config,
    codes: String,
}

impl Named {
    fn label(&self, ui: &Labels) -> String {
        let c = &self.config;
        let m = msg();
        let video = c.motion.video.enabled;
        let mut description = default_label(c, video);
        if !video && cfg!(feature = "bg") && !c.cut {
            description = format!("{} → {description}", ui.keep);
        }
        if let Some(bg) = &c.bg_color {
            description.push_str(&format!(" · {} {bg}", m.label_bg));
        }
        for (enabled, label) in [
            (c.grayscale, m.label_grayscale),
            (c.crop, m.label_crop),
            (c.scan, m.label_scan),
            (c.trim.is_some(), ui.trim),
            (c.sharpen, m.label_sharpen),
            (c.lossless, m.label_lossless),
            (c.motion.frames, m.extract_frames),
        ] {
            if enabled {
                description.push_str(" · ");
                description.push_str(label.trim_end_matches(':'));
            }
        }
        if let Some(limit) = c.max_bytes {
            description.push_str(&format!(
                " · {} {}",
                m.label_max,
                max_size::format_max_decimal(limit)
            ));
        }
        format!("{} ({})\n      → {description}", ui.named, self.codes)
    }
}

fn select_group(sel: &mut Selection, lang: lang::Lang) -> Result<Option<Kind>> {
    if !sel.mixed() {
        return Ok(sel.groups().next());
    }
    let ui = labels(lang);
    loop {
        sel.location.show_source(ui);
        eprintln!("\n  ⚓ {}\n", console_text::aboard(lang, sel.files.len()));
        for (i, kind) in sel.groups().enumerate() {
            eprintln!("  [{}] {}", i + 1, sel.summary(kind, ui));
        }
        let combined = sel.photos.count > 0 && sel.clips.count > 0;
        if combined {
            eprintln!("  [5] {}…", ui.combined);
        }
        sel.location.footer(ui, true);
        let Some(line) = read(ui.choice)? else {
            return Ok(None);
        };
        if sel.location.change_here(&line, ui, true) {
            continue;
        }
        match line.as_str() {
            "-" => return Ok(None),
            "?" => guide(lang),
            "5" if combined => return Ok(Some(Kind::Album)),
            _ => {
                if let Some(k) = line
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| i.checked_sub(1))
                    .and_then(|i| sel.groups().nth(i))
                {
                    return Ok(Some(k));
                }
                eprintln!("  ⚠ {} «{line}»", ui.unknown);
            }
        }
    }
}

fn album(sel: &mut Selection, lang: lang::Lang, combined: bool) -> Result<Option<(Config, Kind)>> {
    let ui = labels(lang);
    let m = msg();
    let mut include_clips = combined;
    loop {
        let kind = if include_clips {
            Kind::Album
        } else {
            Kind::Photos
        };
        if sel.walk_errors > 0 {
            eprintln!("  ⚠ {}", ui.incomplete_walk);
            return Ok(None);
        }
        let Slides {
            albums: n,
            photos,
            clips,
            clip_frames,
        } = sel.slideshow(kind);
        if !sel.unreadable.is_empty() {
            eprintln!("  ⚠ {}", ui.skipped_albums);
        }
        if n == 0 {
            return Ok(None);
        }
        let frames = photos as u64 + clip_frames;
        let edge = m.size_long_edge.replace("{}", "1280");
        let unit = if matches!(lang, lang::Lang::Ru | lang::Lang::Uk) {
            "мс"
        } else {
            "ms"
        };
        eprintln!("\n  ⚓ {} · {}: {} → {n} GIF", ui.gif, ui.pictures, photos);
        if clips > 0 {
            let summary = if clips == sel.clips.count {
                sel.summary(Kind::Clips, ui)
            } else {
                format!("{}: {clips} · {} {clip_frames}", ui.clips, m.label_frames)
            };
            eprintln!("  + {summary} · {}", m.original_timing);
        }
        eprintln!(
            "  {} {frames} · {} ∞ · {}",
            m.label_frames, m.label_plays, ui.canvas
        );
        if n > 1 {
            eprintln!("  1 GIF {}", ui.each);
        }
        eprintln!(
            "\n  [Enter] {n} GIF · {} · 1000 {unit} {}",
            m.size_original, ui.per_photo
        );
        eprintln!("  [1] {n} GIF · {edge} · 1000 {unit} {}", ui.per_photo);
        if include_clips {
            eprintln!("  [4] {}…", ui.stills);
        } else {
            eprintln!(
                "  [2] {n} GIF · {} · 500 {unit} {}",
                m.size_original, ui.per_photo
            );
            eprintln!("  [3] {n} GIF · {edge} · 500 {unit} {}", ui.per_photo);
        }
        sel.location.footer(ui, false);
        eprintln!("  {} · 800 delay300 loop1", ui.help_hint(ui.custom));
        if include_clips {
            eprintln!("  {}", ui.timing);
        }
        let Some(line) = read(ui.choice)? else {
            return Ok(None);
        };
        if sel.location.change_here(&line, ui, false) {
            continue;
        }
        let codes = match line.as_str() {
            "-" if combined && !include_clips => {
                include_clips = true;
                continue;
            }
            "-" => return Ok(None),
            "?" => {
                guide(lang);
                continue;
            }
            "" => "",
            "1" => "1280",
            "2" if !include_clips => "delay500",
            "3" if !include_clips => "1280 delay500",
            "4" if include_clips => {
                include_clips = false;
                continue;
            }
            s if s.len() == 1 && s.as_bytes()[0].is_ascii_digit() => {
                eprintln!("  ⚠ {} «{s}»", ui.unknown);
                continue;
            }
            s => s,
        };
        let choice = preset(lang, false, false, &format!("gif {codes}")).and_then(|mut c| {
            validate(&mut c, &[])?;
            anyhow::ensure!(
                c.format == ImageFormat::Gif && !c.motion.frames && !c.merge,
                "{}",
                ui.help_hint(ui.custom)
            );
            sel.location.apply(&mut c)?;
            Ok(c)
        });
        match choice {
            Ok(c) => return Ok(Some((c, kind))),
            Err(e) => eprintln!("  ⚠ {e:#}"),
        }
    }
}

fn choose(
    sel: &mut Selection,
    paths: &[String],
    base: &Config,
    named: Option<&Named>,
) -> Result<Option<(Config, Kind)>> {
    let ui = labels(base.lang);
    sel.show_warnings(ui);
    'select: while let Some(mut kind) = select_group(sel, base.lang)? {
        if kind == Kind::Album {
            if let Some(job) = album(sel, base.lang, true)? {
                return Ok(Some(job));
            }
            continue;
        }
        let mut range = (0, None);
        loop {
            let video = kind == Kind::Movies;
            let default = defaults(base, video);
            let choices = menu(sel, kind, ui);
            let top = !sel.mixed();
            if top {
                sel.location.show_source(ui);
            }
            let mut heading = sel.summary(kind, ui);
            if video {
                if let Some(length) = sel.duration {
                    heading.push_str(&format!(" · {} ≈ {}", ui.total_time, video::clock(length)));
                }
                if let Some(bytes) = sel.bytes {
                    heading.push_str(&format!(" · {}", human_size(bytes)));
                }
            }
            eprintln!("\n  ⚓ {heading}");
            let default_name = match kind {
                Kind::Movies => {
                    if sel.movies.count > 1 {
                        eprintln!("  {}", ui.movies);
                    }
                    let timing = if range == (0, None) {
                        ui.whole.to_owned()
                    } else {
                        let (start, duration): (i64, Option<i64>) = range;
                        let end = duration
                            .map(|t| video::clock(start.saturating_add(t)))
                            .unwrap_or_else(|| ui.until_end.into());
                        format!("{} → {end}", video::clock(start))
                    };
                    eprintln!("  {timing} · 10 {}", ui.fps);
                    format!("{} GIF · {}", sel.movies.count, msg().size_original)
                }
                Kind::Clips => {
                    eprintln!("  {}", msg().original_timing);
                    format!(
                        "{} → {} WebP (Q85) · {}",
                        ui.animated,
                        sel.clips.count,
                        msg().size_original
                    )
                }
                _ => default_label(&default, false),
            };
            eprintln!("\n  [Enter] {default_name}");
            for (i, (_, title)) in choices.iter().enumerate() {
                eprintln!("  [{}] {title}", i + 1);
            }
            let slideshow = kind == Kind::Photos && (sel.photos.count > 1 || sel.folders > 0);
            if slideshow {
                eprintln!("  [5] {}…", ui.gif);
            }
            let other = if sel.movies.count > 0 && sel.photos.count > 0 && sel.clips.count == 0 {
                Some(if video { Kind::Photos } else { Kind::Movies })
            } else {
                None
            };
            if let Some(k) = other {
                eprintln!(
                    "  [6] → {}",
                    if k == Kind::Photos {
                        ui.pictures
                    } else {
                        ui.video
                    }
                );
            }
            let active = named.filter(|p| p.config.motion.video.enabled == video);
            if let Some(p) = active {
                eprintln!("  [7] {}", p.label(ui));
                let c = &p.config;
                if kind == Kind::Clips {
                    let a = &c.motion;
                    if a.frames
                        || (!a.animate
                            && !a.apng
                            && c.format != ImageFormat::Gif
                            && (a.named || (a.delay.is_none() && a.plays.is_none())))
                    {
                        eprintln!(
                            "      {} → {}: {}",
                            msg().extract_frames,
                            ui.files,
                            sel.clips.frames
                        );
                    }
                } else if video {
                    eprintln!(
                        "      {}: {} · {} fps · {}×",
                        ui.files,
                        sel.movies.count,
                        c.motion.video.fps.unwrap_or(10),
                        c.motion.video.speed.unwrap_or(1000) as f64 / 1000.0
                    );
                }
            }
            let example = if video {
                "720 fps15 speed2x"
            } else if kind == Kind::Clips {
                "800 webp"
            } else if cfg!(feature = "bg") {
                "1024 webp"
            } else {
                "800 webp"
            };
            sel.location.footer(ui, top);
            eprintln!("  {} · {example}", ui.help_hint(ui.example));
            let Some(line) = read(ui.choice)? else {
                return Ok(None);
            };
            if sel.location.change_here(&line, ui, top) {
                continue;
            }
            match line.as_str() {
                "?" => {
                    guide(base.lang);
                    continue;
                }
                "-" if sel.mixed() => continue 'select,
                "-" => return Ok(None),
                "4" if video => {
                    let length = if sel.movies.count > 1 {
                        eprintln!("  {}", ui.every);
                        0 // Different lengths. Only the decoder knows each actual end.
                    } else {
                        sel.duration.unwrap_or(0)
                    };
                    if let Some(chosen) = video::select_clip(base.lang, length)? {
                        range = chosen;
                    }
                    continue;
                }
                "5" if slideshow => {
                    if let Some(job) = album(sel, base.lang, false)? {
                        return Ok(Some(job));
                    }
                    continue;
                }
                "6" if other.is_some() => {
                    kind = other.unwrap();
                    range = (0, None);
                    continue;
                }
                _ => {}
            }
            let candidate = if line.is_empty() {
                if kind == Kind::Clips {
                    preset(base.lang, false, false, "webp")
                } else {
                    Ok(default)
                }
            } else if line == "7" {
                let Some(p) = active else {
                    eprintln!("  ⚠ {} «{line}»", ui.unknown);
                    continue;
                };
                Ok(p.config.clone())
            } else {
                let text = if line.len() == 1 && matches!(line.as_bytes()[0], b'1'..=b'9') {
                    let Some((code, _)) = choices.get(usize::from(line.as_bytes()[0] - b'1'))
                    else {
                        eprintln!("  ⚠ {} «{line}»", ui.unknown);
                        continue;
                    };
                    *code
                } else {
                    line.as_str()
                };
                preset(base.lang, video, kind == Kind::Photos && default.cut, text)
            };
            match candidate.and_then(|mut c| {
                if video && range != (0, None) {
                    c.motion.video.start = Some(range.0);
                    c.motion.video.duration = range.1;
                }
                if kind == Kind::Clips && line != "7" && !c.motion.frames && !c.motion.animate {
                    // Only an explicit frame export may turn a clip into stills.
                    if !c.motion.named {
                        c.format = ImageFormat::WebP;
                        c.motion.named = true;
                    }
                    anyhow::ensure!(
                        matches!(
                            c.format,
                            ImageFormat::Gif | ImageFormat::Png | ImageFormat::WebP
                        ),
                        "{} · frames jpg / frames png",
                        msg().extract_frames
                    );
                    c.motion.per_clip = true;
                }
                if !video {
                    let slideshow = (c.format == ImageFormat::Gif && !c.motion.per_clip)
                        || (kind == Kind::Photos && (c.motion.animate || c.motion.apng));
                    if c.merge || slideshow {
                        anyhow::ensure!(sel.walk_errors == 0, "{}", ui.incomplete_walk);
                    }
                    if slideshow && !sel.unreadable.is_empty() {
                        anyhow::ensure!(
                            c.format == ImageFormat::Gif && sel.slideshow(kind).albums > 0,
                            "{}",
                            ui.skipped_albums
                        );
                    }
                }
                if video {
                    let files: Vec<_> = sel
                        .members(kind)
                        .map(|e| e.file.to_string_lossy().into_owned())
                        .collect();
                    validate(&mut c, &files)?;
                } else {
                    validate(&mut c, paths)?;
                }
                sel.location.apply(&mut c)?;
                Ok(c)
            }) {
                Ok(c) => return Ok(Some((c, kind))),
                Err(e) => eprintln!("  ⚠ {e:#}"),
            }
        }
    }
    Ok(None)
}

fn language_link(active: lang::Lang) -> String {
    let local = match active {
        lang::Lang::En => return "[L] Language".into(),
        lang::Lang::Ru => "Язык",
        lang::Lang::Uk => "Мова",
        lang::Lang::De => "Sprache",
        lang::Lang::Es => "Idioma",
        lang::Lang::Fr => "Langue",
        lang::Lang::El => "Γλώσσα",
        lang::Lang::Fil => "Wika",
    };
    format!("[L] Language / {local}")
}

fn choose_language(active: lang::Lang, packaged: bool) -> Result<Option<lang::Lang>> {
    use lang::{Lang::*, LANGUAGES};
    let ui = labels(active);
    loop {
        eprintln!("\n  ⚓ {}", lang::messages(active).guide.languages);
        for (i, &(language, code, name)) in LANGUAGES.iter().enumerate() {
            let mark = if active == language { "✓" } else { " " };
            eprintln!("  [{}] {mark} {name} ({code})", i + 1);
        }
        eprintln!("\n  [Enter] / [-] {}    {}", ui.back, ui.help_link());
        let Some(line) = read(ui.choice)? else { return Ok(None) };
        if line.is_empty() || line == "-" {
            return Ok(None);
        }
        if line == "?" {
            guide(active);
            continue;
        }
        let choice = line.parse::<usize>().ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| LANGUAGES.get(i))
            .map(|v| v.0)
            .or_else(|| lang::Lang::from_code(&line));
        let Some(selected) = choice else {
            eprintln!("  ⚠ {} «{line}»", ui.unknown);
            continue;
        };
        if lang::remember(selected).is_err() {
            let note = match selected {
                En => "Could not save the language. This session only.",
                Ru => "Не удалось сохранить язык. Выбор действует до закрытия программы.",
                Uk => "Не вдалося зберегти мову. Вибір діє до закриття програми.",
                De => "Speichern fehlgeschlagen. Die Sprache gilt nur für diese Sitzung.",
                Es => "No se pudo guardar el idioma. Solo se aplicará durante esta sesión.",
                Fr => "Impossible d’enregistrer la langue. Elle s’applique à cette session uniquement.",
                El => "Η γλώσσα δεν αποθηκεύτηκε. Ισχύει μόνο για αυτήν τη συνεδρία.",
                Fil => "Hindi na-save ang wika. Hanggang sa pagsara lang ito ng programa.",
            };
            eprintln!("  ⚠ {note}");
        } else if !packaged {
            let note = match selected {
                En => "Language saved. A language in the EXE name takes priority at startup.",
                Ru => "Язык сохранён. При запуске язык в имени EXE имеет приоритет.",
                Uk => "Мову збережено. Під час запуску мова в назві EXE має пріоритет.",
                De => "Sprache gespeichert. Beim Start hat die Sprache im EXE-Namen Vorrang.",
                Es => "Idioma guardado. Al iniciar, tiene prioridad el idioma del nombre del EXE.",
                Fr => "Langue enregistrée. Au lancement, la langue du nom de l’EXE est prioritaire.",
                El => "Η γλώσσα αποθηκεύτηκε. Στην εκκίνηση προέχει η γλώσσα στο όνομα του EXE.",
                Fil => "Na-save ang wika. Sa pagbukas, uunahin ang wika sa pangalan ng EXE.",
            };
            eprintln!("  ✓ {note}");
        }
        return Ok(Some(selected));
    }
}

// This loop owns the prompt and per-job status. It does not change the
// command-line exit path or ask a second question after an Explorer drop.
pub(super) fn start(lang: lang::Lang, stem: &str, parsed: Option<Config>) -> Result<Config> {
    #[cfg(windows)]
    let _colors = help::terminal::enter();
    let packaged = desktop::packaged();
    let codes = rename::take_menu_codes(stem, packaged);
    let mut base = config_default();
    base.lang = parsed.as_ref().map_or(lang, |c| c.lang);
    base.cut = cfg!(feature = "bg");
    rename::apply_cut_format_default(&mut base);
    set_lang(base.lang);
    let mut named = parsed.zip(codes).map(|(mut config, codes)| {
        rename::apply_cut_format_default(&mut config);
        Named { config, codes }
    });
    let mut failed = false;
    let mut again = false;
    let mut previous: Option<(Vec<String>, Selection)> = None;
    print_banner_frame(cfg!(feature = "bg"), &[]);
    while !animation::video::cancelled() {
        set_lang(base.lang);
        let ui = labels(base.lang);
        eprintln!(
            "\n  ⚓ {}\n  {}\n",
            if again { ui.again } else { ui.take },
            ui.path
        );
        #[cfg(windows)]
        {
            let copy = if base.lang == lang::Lang::De {
                "Strg+C"
            } else {
                "Ctrl+C"
            };
            eprintln!("  [1] {}…\n  [2] {}…", ui.pick_files, ui.pick_folders);
            eprintln!("  [3] {} ({copy} → 3 → Enter)", ui.paste);
        }
        if previous.is_some() {
            eprintln!("  [4] {}", ui.reuse);
        }
        eprintln!("\n  [Enter] {}    {}    {}", ui.exit, ui.help_link(), language_link(base.lang));
        let Some(line) = read(ui.choice)? else { break };
        if line.is_empty() {
            break;
        }
        if line == "?" {
            guide(base.lang);
            continue;
        }
        if line.eq_ignore_ascii_case("l") {
            if let Some(selected) = choose_language(base.lang, packaged)? {
                base.lang = selected;
                if let Some(preset) = &mut named {
                    preset.config.lang = selected;
                }
                set_lang(selected);
                eprintln!();
                print_banner_frame(cfg!(feature = "bg"), &[]);
            }
            continue;
        }
        let (paths, sel) = if let ("4", Some(saved)) = (line.as_str(), &mut previous) {
            saved
        } else {
            let paths = match source(&line) {
                Ok(paths) if paths.is_empty() => continue,
                Ok(paths) => paths,
                Err(e) => {
                    eprintln!("  ⚠ {e:#}");
                    continue;
                }
            };
            let sel = match Selection::open(&paths) {
                Ok(sel) => sel,
                Err(e) => {
                    eprintln!("  ⚠ {e:#}");
                    continue;
                }
            };
            previous.insert((paths, sel))
        };
        let (mut c, kind) = match choose(sel, paths, &base, named.as_ref()) {
            Ok(Some(c)) => c,
            Ok(None) => {
                previous = None;
                continue;
            }
            Err(e) => {
                eprintln!("  ⚠ {e:#}");
                continue;
            }
        };
        set_lang(c.lang);
        eprintln!();
        let all = sel.inputs(kind);
        if all.error_count > 0 {
            sel.warnings(ui);
        }
        if !sel.mixed() {
            previous = None;
        }
        let stop = c.no_pause;
        if let Err(e) = account_missing(&all, &mut c).and_then(|_| run_files(c, all, None)) {
            eprintln!("  {} {e:#}", msg().mayday_captain);
            failed = true;
        }
        report_partial_outputs();
        failed |= HAD_ERRORS.swap(false, Ordering::Relaxed);
        if stop {
            break;
        }
        again = true;
    }
    HAD_ERRORS.store(failed, Ordering::Relaxed);
    base.no_pause = true;
    Ok(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lang::Lang::*;

    #[cfg(windows)]
    #[test]
    fn dev18_session_language_and_explicit_overrides() {
        for &(active, code, _) in lang::LANGUAGES {
            assert_eq!(lang::Lang::from_code(code), Some(active));
            assert!(language_link(active).contains("Language"));
            assert_eq!(Config::from_stem_with_language("SeaMaestroCut_800", active).unwrap().lang, active);
            for &(explicit, name, _) in lang::LANGUAGES {
                let c = Config::from_stem_with_language(&format!("SeaMaestro_{name}800webp"), active).unwrap();
                assert_eq!(c.lang, explicit);
                assert_eq!(preset(active, false, false, &format!("800 {name} webp")).unwrap().lang, explicit);
            }
        }
    }

    #[test]
    fn dev17_aboard_counts_and_sources() {
        for (n, noun) in [
            (2, "файла"),
            (5, "файлов"),
            (11, "файлов"),
            (14, "файлов"),
            (21, "файл"),
            (22, "файла"),
            (111, "файлов"),
        ] {
            assert!(console_text::aboard(Ru, n).contains(&format!("{n} {noun}.")));
        }
        for lang in [En, Ru, Uk, De, Es, Fr, El, Fil] {
            let ui = labels(lang);
            assert!(console_text::aboard(lang, 3).contains('3'));
            let shared = Location::new(&[Path::new("src/a"), Path::new("src/b")], 0, ui);
            assert_eq!(shared.source, output_location(Path::new("src")));
            assert!(
                !ui.pick_files.is_empty() && !ui.pick_folders.is_empty() && !ui.paste.is_empty()
            );
        }
    }

    #[test]
    fn dev19_mixed_sources_keep_groups_without_an_expansion_command() {
        let cwd = std::env::current_dir().unwrap();
        let image = |name: &str| cwd.join("tests/fixtures").join(name).to_str().unwrap().to_owned();
        let png = image("8x8.png");
        let jpg = image("cmyk-bars.jpg");
        let movie = image("video/chart.mp4");
        let paths = vec![jpg.clone(), png.clone(), movie, jpg];
        let mut sel = Selection::open(&paths).unwrap();
        assert!(sel.duplicates && sel.mixed());
        assert_eq!(sel.inputs(Kind::Photos).entries.len(), 2);
        assert_eq!(sel.inputs(Kind::Movies).entries.len(), 1);
        sel.location.chosen = Some(cwd.clone());
        for video in [true, false] {
            assert!(preset(Ru, video, false, "+").is_err());
        }
        assert!(Selection::open(&[]).is_err());
        assert!(Selection::open(&[png, image("not-an-input-folder/missing.png")]).is_err());
        assert_eq!(sel.location.chosen, Some(cwd));
    }

    #[test]
    fn dev19_localized_copy_instructions() {
        for lang in [En, Ru, Uk, De, Es, Fr, El, Fil] {
            let ui = labels(lang);
            assert!(!ui.paste.is_empty() && !ui.empty.is_empty());
            assert!(!ui.paste.contains("[+]") && !ui.paste.contains("+V"));
        }
    }

    #[test]
    fn dev15_destination_is_scoped_to_the_selection() {
        let ui = labels(Ru);
        let cwd = std::env::current_dir().unwrap();
        let mut location = Location::new(&[Path::new("Cargo.toml")], 0, ui);
        assert_eq!(location.source, output_location(&cwd.join("Cargo.toml")));
        assert!(!location.change("9", ui));
        location.chosen = Some(cwd.clone());
        for video in [true, false] {
            let mut c = defaults(&config_default(), video);
            location.apply(&mut c).unwrap();
            assert!(c.menu_job);
            assert_eq!(c.output_dir(), Some(cwd.as_path()));
            assert!(has_trailing_dir_sep(c.output.as_deref().unwrap()));
            assert!(c.explicit_output_file().is_none());
            c.output_is_dir = false;
            assert!(!c.allows_explicit_replace());
        }
        assert!(location.change("9", ui));
        let mut c = config_default();
        assert!(!c.menu_job);
        location.apply(&mut c).unwrap();
        assert!(c.menu_job && c.output.is_none() && !c.output_is_dir);
    }

    #[test]
    fn dev15_destination_rejects_files_and_missing_folders() {
        let cwd = std::env::current_dir().unwrap();
        let mut loc = Location::new(&[Path::new("src")], 1, labels(En));
        for folder in [
            cwd.join("Cargo.toml"),
            cwd.join("missing-output-directory").join("child"),
            PathBuf::from("src"),
        ] {
            loc.chosen = Some(folder);
            let mut c = config_default();
            c.lang = Ru;
            let error = loc.apply(&mut c).unwrap_err().to_string();
            for text in [labels(Ru).unavailable, "[8]", "[9]"] {
                assert!(error.contains(text), "{error}");
            }
            assert!(c.output.is_none() && !c.allows_explicit_replace());
        }
    }

    #[test]
    fn dev15_directory_preview_and_guide() {
        for lang in [En, Ru, Uk, De, Es, Fr, El, Fil] {
            let ui = labels(lang);
            let loc = Location::new(&[Path::new("src/a"), Path::new("bench/b")], 0, ui);
            assert!(loc.source.contains(&format!("{}: 2", ui.files)));
            assert!(!loc.source.contains("src"));
            assert!(!ui.destination.is_empty() && !ui.choose_dest.is_empty());
            let shared = Location::new(&[Path::new("src"), Path::new("bench")], 2, ui);
            assert!(shared.source.contains(&output_location(Path::new("."))));
            for cut in [true, false] {
                let help = help::interactive(lang, cut);
                assert!(help::manual(lang, cut, false).contains("--output PATH"));
                for text in ["[8]", "[9]", ui.choose_dest, ui.restore_auto] {
                    assert!(help.contains(text), "{lang:?} {text}");
                }
            }
        }
    }

    #[test]
    fn dev13_adjacent_drops_keep_each_file() {
        for line in [
            r#"C:\a.png"D:\two files\clip.mp4""#,
            r#""C:\a.png""D:\two files\clip.mp4""#,
        ] {
            assert_eq!(
                paths(line).unwrap(),
                [r"C:\a.png", r"D:\two files\clip.mp4"]
            );
        }
        for line in [r"C:\a.pngD:\b.gif", r#""C:\a.png"D:\b.gif"#] {
            assert_eq!(paths(line).unwrap(), [r"C:\a.png", r"D:\b.gif"]);
        }
    }

    #[test]
    fn dev11_drop_quotes_and_paste() {
        assert_eq!(
            paths(r#""C:\two words" "D:\Порт 1\2.jpg" other.png"#).unwrap(),
            [r"C:\two words", r"D:\Порт 1\2.jpg", "other.png"]
        );
        assert_eq!(
            paths(r#""C:\" "D:\file.png""#).unwrap(),
            [r"C:\", r"D:\file.png"]
        );
        assert!(paths("\"a file.png").is_err());
    }

    #[test]
    fn dev11_strict_input_and_fresh_defaults() {
        let base = config_default();
        let bad = preset(Ru, false, false, "800 wepb")
            .err()
            .unwrap()
            .to_string();
        assert_eq!(bad, "Неизвестный параметр «wepb»");
        let c = preset(Ru, false, false, "800 WEBP q70").unwrap();
        assert!(matches!(c.target_size, Some(Size::LongEdge(800))));
        assert_eq!(c.quality, 70);
        assert!(matches!(c.format, ImageFormat::WebP));
        let next = defaults(&base, false);
        assert!(next.target_size.is_none());
        assert_eq!(next.quality, 85);
        assert!(matches!(next.format, ImageFormat::Jpeg));
        let mut c = preset(En, false, false, "scan crop merge").unwrap();
        validate(&mut c, &[]).unwrap();
        assert!(c.merge && c.scan && c.crop && matches!(c.format, ImageFormat::Pdf));
        let c = preset(En, true, false, "720 fps15 speed2x").unwrap();
        assert_eq!(c.motion.video.speed, Some(2000));
        assert_eq!(c.motion.video.fps, Some(15));
        assert!(c.motion.video.enabled && !c.cut);
        assert!(preset(En, false, false, "video").is_err());
    }

    #[test]
    fn interactive_separators_preserve_arguments_and_reject_invalid_input() {
        for text in ["800 WeBp Q70", "800-WEBP-Q70", "800_webp_Q70", "800WEBPq70"] {
            let c = preset(Ru, false, false, text).unwrap();
            assert_eq!(c.quality, 70);
            assert!(matches!(c.target_size, Some(Size::LongEdge(800))));
            assert!(matches!(c.format, ImageFormat::WebP));
        }
        for text in ["-800", "800--webp", "--nocut", "800-wepb", "-", "_"] {
            assert!(preset(Ru, false, false, text).is_err(), "{text}");
        }
        let v = preset(Ru, true, false, "720-FPS15_speed2,6x").unwrap();
        assert_eq!(v.motion.video.speed, Some(2600));
        assert_eq!(v.motion.video.fps, Some(15));
    }

    #[test]
    fn interactive_explicit_name_only_in_portable_menu() {
        for name in [
            "SeaMaestro",
            "SeaMaestro_ru",
            "SeaMaestroCut",
            "SeaMaestroCut_ru",
            "SeaMaestroCutru",
        ] {
            assert!(rename::menu_codes(name, false).is_none(), "{name}");
        }
        for name in ["SeaMaestro_2000_webp_ru", "SeaMaestroCut_2000_webp_ru"] {
            assert!(rename::menu_codes(name, true).is_none());
            assert_eq!(
                rename::menu_codes(name, false).as_deref(),
                Some("2000 webp")
            );
        }
        assert_eq!(
            rename::menu_codes("SeaMaestroCut_nocut_jpg", false).as_deref(),
            Some("nocut jpg")
        );
        let c = Config::from_stem("SeaMaestro_2000_bw_webp_q70").unwrap();
        let label = Named {
            config: c,
            codes: "2000 bw webp q70".into(),
        }
        .label(labels(En));
        for part in [
            "2000 px",
            "Q70",
            msg().label_grayscale.trim_end_matches(':'),
        ] {
            assert!(label.contains(part), "{label}");
        }
    }

    #[test]
    fn interactive_labels_and_memory_advice() {
        for lang in [En, Ru, Uk, De, Es, Fr, El, Fil] {
            let m = lang::messages(lang);
            assert!(!labels(lang).named.is_empty());
            assert!(!m.err_mem_too_large.to_ascii_lowercase().contains("jxl"));
            assert_eq!(m.err_mem_too_large.matches("{}").count(), 2);
            assert!(help::interactive(lang, true).contains("nocut scan crop merge"));
            assert!(!help::interactive(lang, false).contains("nocut scan crop merge"));
        }
    }

    #[test]
    fn dev11_full_reference_without_exe_instructions() {
        for lang in [En, Ru, Uk, De, Es, Fr, El, Fil] {
            for cut in [true, false] {
                let text = help::render(lang, cut, true, true, None);
                let cli = help::render(lang, cut, false, false, None);
                assert!(text.contains("800x600") && text.contains("merge") && text.contains("fps15"));
                assert!(
                    cli.contains("--size") && cli.contains("--merge") && cli.contains("--video")
                );
                assert_eq!(cli.contains("--nocut"), cut);
                assert_eq!(text.contains("nocut"), cut);
                assert!(!text.to_lowercase().contains(".exe"), "{lang:?}");
                assert!(text.contains(labels(lang).codes));
            }
        }
    }

    #[test]
    fn dev11_named_defaults_do_not_leak_into_video() {
        let mut base = Config::from_stem("SeaMaestroCut_800_webp").unwrap();
        rename::apply_cut_format_default(&mut base);
        let c = defaults(&base, false);
        assert!(c.cut && matches!(c.target_size, Some(Size::LongEdge(800))));
        assert!(matches!(c.format, ImageFormat::WebP));
        let movie = defaults(&base, true);
        assert!(movie.motion.video.enabled && !movie.cut && !movie.motion.named);
        assert!(movie.target_size.is_none());
    }
}
