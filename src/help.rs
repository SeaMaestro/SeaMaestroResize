use unicode_width::UnicodeWidthStr;

use crate::lang::{messages, Lang};

const GREEN: &str = "\x1b[92m";
const YELLOW: &str = "\x1b[93m";
const RESET: &str = "\x1b[0m";

fn color_requested() -> bool {
    std::env::var_os("NO_COLOR").is_none()
        && std::env::var_os("TERM").is_none_or(|t| t != "dumb")
        && std::io::IsTerminal::is_terminal(&std::io::stderr())
}

// Some Windows consoles are real terminals yet print escape codes literally.
// Enable color only for this session, restoring the bits we added on exit.
#[cfg(windows)]
pub(crate) mod terminal {
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_PROCESSED_OUTPUT,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, STD_ERROR_HANDLE,
    };

    const VT: u32 = ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;

    fn mode() -> Option<u32> {
        let mut current = 0;
        let ok = unsafe { GetConsoleMode(GetStdHandle(STD_ERROR_HANDLE), &mut current) };
        (ok != 0).then_some(current)
    }

    pub(super) fn enabled() -> bool {
        mode().is_some_and(|m| m & VT == VT)
    }

    pub(crate) struct Guard(u32);

    pub(crate) fn enter() -> Option<Guard> {
        if !super::color_requested() {
            return None;
        }
        let current = mode()?;
        let missing = VT & !current;
        if missing == 0 {
            return None;
        }
        let ok = unsafe { SetConsoleMode(GetStdHandle(STD_ERROR_HANDLE), current | VT) };
        (ok != 0).then_some(Guard(missing))
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            if let Some(current) = mode() {
                unsafe { SetConsoleMode(GetStdHandle(STD_ERROR_HANDLE), current & !self.0); }
            }
        }
    }
}

fn colors_enabled() -> bool {
    #[cfg(windows)]
    if !terminal::enabled() {
        return false;
    }
    color_requested()
}

pub(crate) fn green(text: &str) -> String {
    paint(text, GREEN)
}

fn paint(text: &str, color: &str) -> String {
    if colors_enabled() {
        format!("{color}{text}{RESET}")
    } else {
        text.to_string()
    }
}

pub(crate) fn pad_right(s: &str, width: usize) -> String {
    fit_cell(s, width)
}

pub(crate) fn text_width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

fn fit_cell(s: &str, width: usize) -> String {
    let w = UnicodeWidthStr::width(s);
    if w <= width {
        return format!("{}{}", s, " ".repeat(width - w));
    }
    if width == 0 {
        return String::new();
    }
    let budget = width - 1;
    let mut out = String::new();
    let mut cur = 0;
    for ch in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if cur + cw <= budget {
            out.push(ch);
            cur += cw;
        } else {
            break;
        }
    }
    out.push('…');
    let used = cur + 1;
    if used < width {
        out.push_str(&" ".repeat(width - used));
    }
    out
}

pub(crate) fn boxed(lines: &str) -> String {
    let rows: Vec<&str> = lines.split('\n').collect();
    let width = rows
        .iter()
        .map(|l| UnicodeWidthStr::width(*l))
        .max()
        .unwrap_or(0);
    let top = format!("  ╔{}╗", "═".repeat(width + 4));
    let mut out = vec![top];
    for line in rows {
        out.push(format!("  ║  {}  ║", fit_cell(line, width)));
    }
    out.push(format!("  ╚{}╝", "═".repeat(width + 4)));
    out.join("\n")
}

fn wrap_value(value: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    let mut line_w = 0usize;
    let mut word = String::new();
    let mut word_w = 0usize;
    let mut sep = String::new();
    let mut sep_w = 0usize;

    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == ' ' {
            sep.push(' ');
            sep_w += 1;
            continue;
        }
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        word.push(ch);
        word_w += cw;
        if chars.peek().is_none_or(|c| *c == ' ') {
            if line_w > 0 && line_w + sep_w + word_w > width {
                out.push(std::mem::take(&mut line));
                line_w = 0;
            }
            if line_w > 0 {
                line.push_str(&sep);
                line_w += sep_w;
            }
            line.push_str(&word);
            line_w += word_w;
            word.clear();
            word_w = 0;
            sep.clear();
            sep_w = 0;
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

fn wrap_line(text: &str, width: usize) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let lead = text.len() - text.trim_start_matches(' ').len();
    let lead_w = UnicodeWidthStr::width(&text[..lead]);
    let rest = &text[lead..];
    let avail = width.saturating_sub(lead_w);
    let mut chunks = wrap_value(rest, avail);
    if chunks.is_empty() {
        chunks.push(String::new());
    }
    let mut out = Vec::with_capacity(chunks.len());
    for (idx, chunk) in chunks.into_iter().enumerate() {
        if idx == 0 {
            out.push(format!("{}{}", &text[..lead], chunk));
        } else {
            out.push(format!("{}{}", " ".repeat(lead_w), chunk));
        }
    }
    out
}

// Both the drag-and-drop manual and clap help use the same rows.
const WIDTH: usize = 80;
struct Manual {
    lines: Vec<String>,
    framed: bool,
    menu: bool,
}

impl Manual {
    fn line(&mut self, line: &str, color: &str) {
        if self.framed {
            let padded = fit_cell(line, WIDTH);
            self.lines.push(format!("  ║  {}  ║", if color.is_empty() { padded } else { paint(&padded, color) }));
        } else {
            self.lines.push(line.trim_end().to_owned());
        }
    }

    fn title(&mut self, text: &str) {
        if self.framed {
            self.lines.push(format!("  ╠{}╣", "─".repeat(WIDTH + 4)));
        } else {
            self.lines.push(String::new());
        }
        self.line(text, GREEN);
    }

    fn text(&mut self, text: &str) {
        for line in text.lines().flat_map(|line| wrap_line(line, WIDTH)) {
            self.line(&line, "");
        }
    }

    fn yellow(&mut self, text: &str) {
        for line in wrap_line(text, WIDTH) {
            self.line(&line, YELLOW);
        }
    }

    fn columns(&mut self, key: &str, value: &str, color: &str) {
        let width = if self.menu { 18 } else { 26 };
        let keys = wrap_value(key, width);
        let values = wrap_value(value, WIDTH - width - 3);
        for i in 0..keys.len().max(values.len()) {
            let left = keys.get(i).map_or("", String::as_str);
            let right = values.get(i).map_or("", String::as_str);
            self.line(&format!("{} │ {right}", pad_right(left, width)), color);
        }
    }

    fn row(&mut self, code: &str, flag: &str, description: &str) {
        let key = if self.menu { code } else { flag };
        if !key.is_empty() {
            self.columns(key, description, "");
        }
    }

    fn formats(&mut self, group: &str, formats: &str) {
        let width = 19;
        for (i, part) in wrap_value(formats, WIDTH - width).iter().enumerate() {
            self.line(&format!("{}{part}", pad_right(if i == 0 { group } else { "" }, width)), "");
        }
    }
}

fn portable_name() -> Option<String> {
    if crate::desktop::packaged() {
        return None;
    }
    let path = std::env::current_exe().ok()?;
    let name = path.file_name()?.to_string_lossy();
    Some(if text_width(&name) > 52 {
        format!("{}.exe", fit_cell(name.trim_end_matches(".exe"), 48).trim_end())
    } else {
        name.into_owned()
    })
}

pub(crate) fn manual(lang: Lang, cut: bool, framed: bool) -> String {
    render(lang, cut, framed, false, portable_name().as_deref())
}

pub(crate) fn interactive(lang: Lang, cut: bool) -> String {
    render(lang, cut, true, true, portable_name().as_deref())
}

pub(crate) fn render(lang: Lang, cut: bool, framed: bool, menu: bool, portable: Option<&str>) -> String {
    let ui = crate::console_text::labels(lang);
    let m = messages(lang);
    let g = &m.guide;
    let mut h = Manual { lines: Vec::new(), framed, menu };
    let program = if cut { "SeaMaestroCut" } else { "SeaMaestro" };
    let no_cut = if cut { "--nocut " } else { "" };
    if framed {
        h.lines.push(format!("  ╔{}╗", "═".repeat(WIDTH + 4)));
    } else {
        let title = if cut { m.banner_title_cut } else { m.banner_title };
        h.text(&format!("{title} {}\n{}\n{}", env!("CARGO_PKG_VERSION"), m.banner_tagline, m.banner_by));
    }
    h.line(g.start, GREEN);
    if menu {
        h.text(g.menu_start);
    } else {
        h.text(g.cli_start);
    }
    if let Some(exe) = portable {
        if menu {
            h.yellow(&m.drop_onto.replacen("{}", exe, 1));
            h.text(&format!("[7] {}", g.named_menu));
        } else {
            h.text(g.preset);
            h.text(&format!("{program}_800_webp.exe  ·  {program}_video_1280_fps15.exe"));
            h.text(&format!("{program}_trim20px_png.exe  →  PNG · 20 px"));
        }
        h.text(g.drop_video);
        h.text(ui.link);
    }
    if !cut {
        h.yellow(m.cut_hint);
    }

    h.title(g.parameters);
    let default = if cut { format!("{} → PNG", ui.erase) } else { "JPEG Q85 · Progressive".into() };
    h.text(&format!("{} · {default} · {}", g.cut_default, m.size_original));
    h.columns(if menu { ui.codes } else { g.option }, g.action, YELLOW);
    for ((name, option), desc) in [
        ("800", "--size 800"), ("w800", "--size w800"), ("h600", "--size h600"),
        ("800x600", "--size 800x600"), ("50p / 50pct", "--size 50pct"), ("0", "--size 0"),
    ].into_iter().zip(g.sizes) {
        h.row(name, option, desc);
    }
    h.row("jpg / png / webp", "--format jpeg", m.format_help);
    h.row("q85", "--quality 85", m.quality_help);
    h.row("lossless", "--lossless", m.lossless_help);
    h.row("baseline", "--baseline", m.baseline_help);
    h.row("max17mb", "--max 17MB", m.max_help);
    if cut {
        h.text(&format!("{} · {}", g.cut_max, if menu { "nocut" } else { "--nocut" }));
    }
    h.row("bw", "--bw", m.bw_help);
    h.row("sharp", "--sharpen", m.sharpen_help);
    h.row("trim / trim20px", "--trim 20px", m.trim_help);
    h.row("bgwhite", "--bg white", m.bg_help);
    h.row("exif", "--exif", m.keep_exif_help);

    h.title(m.h_print);
    h.row("w20cm / h100mm", "--size w20cm", g.print[0]);
    h.row("w20cm_h10cm", "--size w20cm_h10cm", g.print[1]);
    h.row("dpi300", "--dpi 300", m.dpi_help);
    h.row("", "--preview DIR", m.preview_help);
    h.title(g.documents);
    h.row("scan", "--scan", m.scan_help);
    h.row("crop", "--crop", m.crop_help);
    h.row("merge", "--merge", m.merge_help);
    if cut {
        h.title(m.h_cut);
        h.row("cut", "--cut", m.cut_help);
        h.row("nocut", "--nocut", ui.keep);
        h.row("soft", "--soft", m.soft_help);
        h.row("hard", "--hard", m.hard_help);
        h.row("plain", "--plain", m.plain_help);
        h.row("norefine", "--norefine", m.no_refine_help);
        h.row("epauto / epcpu", "--ep auto / --ep cpu", m.ep_help);
        h.row("epdml", "--ep dml", "DirectML");
        h.row("threads4", "--threads 4", m.threads_help);
        h.row("tile", "--tile", m.tile_help);
    }
    h.title(g.output);
    h.row("name", "--name", m.name_help);
    h.row("[8]", "", ui.choose_dest);
    h.row("[9]", "", ui.restore_auto);
    h.row("", "--output PATH", m.output_help);
    h.text(g.auto_output);
    h.title(m.h_misc);
    h.row("nopause", "--nopause", m.no_pause_help);
    h.row("shanty", "--shanty", m.shanty_help);
    h.row("", "--help / --version", g.flags);
    h.row("ru", "--lang ru", &format!("{} en, ru, uk, de, es, fr, el, fil", g.lang_job));

    h.title(m.h_input);
    let extensions = |list: &[&str]| list.join(" ").to_ascii_uppercase().replace("WEBP", "WebP").replace("WEBM", "WebM");
    h.formats(g.images, &extensions(crate::IMAGE_INPUT_EXTS));
    h.formats("RAW", &extensions(&crate::SUPPORTED_INPUT_EXTS[crate::IMAGE_INPUT_EXTS.len()..]));
    h.formats(g.animations, "GIF, APNG, WebP");
    h.text(g.video_only);
    h.formats("", &extensions(crate::animation::video::EXTENSIONS));
    h.text(g.codecs);
    h.title(g.formats);
    h.formats(g.images, "JPEG (JPG) PNG WebP AVIF JXL TIFF (TIF) ICO QOI BMP");
    h.formats(g.document_label, "PDF");
    h.formats(g.animations, "GIF, APNG (.png), WebP");

    h.title(g.slides);
    if menu { h.text(g.photo_codes); }
    h.row("gif", "--format gif", &format!("{} · 1 GIF {}", m.slideshow, ui.each));
    h.row("animate webp", "--animate --format webp", &format!("{} → WebP", m.slideshow));
    h.row("animate png", "--animate --format png", &format!("{} → APNG (.png)", m.slideshow));
    h.row("delay500", "--delay 500", g.delay);
    h.row("loop0", "--loop 0", g.plays);

    h.title(g.existing);
    if menu {
        h.row("webp / gif / apng", "", g.preserve);
        h.row("[Enter]", "", "WebP Q85");
    } else {
        h.row("", "--animate --format webp", g.preserve);
        h.row("", "--format apng", "APNG (.png)");
        h.text(g.separate);
        h.text(g.only_size);
    }
    if cut { h.row("cut", "--cut", g.cut_frames); }
    h.title(g.frames);
    h.row("frames", "--frames", &format!("{} → PNG", m.extract_frames));
    for (code, flag, format) in [
        ("frames jpg", "--frames --format jpeg", "JPEG"),
        ("frames png", "--frames --format png", "PNG"),
        ("frames webp", "--frames --format webp", "WebP"),
    ] {
        h.row(code, flag, &format!("{} {format}", g.frame));
    }

    h.title(g.movies);
    h.text(if menu { g.movie_menu } else { g.movie_cli });
    h.text(g.movie);
    h.row("gif / webp / apng", "--format webp", "GIF / WebP / APNG (png → APNG)");
    h.row("fps15", "--fps 15", &format!("15 {} (1–30)", ui.fps));
    h.row("speed2x", "--speed 2", g.speed);
    h.row("[4]", "", g.segment);
    h.row("", "--start 1:20", g.start_time);
    h.row("", "--duration 15", g.duration);

    h.title(g.examples);
    if menu {
        let plain = if cut { "nocut " } else { "" };
        h.formats(g.images, &format!("{plain}800 webp q85 → WebP · 800 px"));
        if cut { h.formats("SeaMaestroCut", &format!("trim png → {} · PNG", ui.erase)); }
        h.formats(g.document_label, &format!("{plain}scan crop merge → PDF"));
        h.formats(m.slideshow, "gif delay500 loop0 → GIF · 500 ms · ∞");
        h.formats(g.animations, "frames jpg → JPEG");
        h.formats(ui.video, &format!("1280 fps15 → GIF · 1280 px · 15 {}", ui.fps));
        h.formats(ui.video, "webp speed2x → WebP · 2×");
    } else {
        // Light has a verified Store app execution alias. Keep Cut examples
        // as arguments until its Store alias is defined.
        let command = match (portable.is_some(), cut) {
            (true, _) => format!(".\\{program}.exe "),
            (false, false) => "seamaestro ".into(),
            (false, true) => String::new(),
        };
        for args in [
            format!("{no_cut}--size 800 --format webp \"My photo.jpg\""),
            format!("{no_cut}--crop --scan --merge scans\\"),
            "--format gif --delay 500 photos\\".into(),
            "--animate --format webp clip.gif".into(),
            "--frames --format jpeg clip.gif".into(),
            "--video --size 1280 --fps 15 movie.mp4".into(),
            "--video --start 10 --duration 6 --format webp movie.mp4".into(),
            "clip.gif --output pic.webp".into(),
        ] {
            h.text(&format!("{command}{args}"));
        }
        h.text("  → pic_000001.webp, pic_000002.webp, …");
        h.text(&format!("{command}clip.gif --animate --output movie.png"));
        h.text("  → movie.png (APNG)");
        h.text(&format!("cmd  →  {command}{no_cut}--format webp < photo.jpg > out.webp"));
    }
    if framed {
        h.lines.push(format!("  ╚{}╝", "═".repeat(WIDTH + 4)));
    }
    h.lines.join("\n")
}

pub(crate) fn print_help_table() {
    #[cfg(windows)]
    let _colors = terminal::enter();
    eprintln!("{}", manual(*crate::LANG.read().unwrap(), cfg!(feature = "bg"), true));
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn both_guides_cover_the_visible_flags_in_every_language() {
        for lang in [Lang::En, Lang::Ru, Lang::Uk, Lang::De, Lang::Es, Lang::Fr, Lang::El, Lang::Fil] {
            let m = messages(lang);
            for cut in [false, true] {
                for framed in [false, true] {
                    let text = manual(lang, cut, framed);
                    for arg in crate::Cli::command().get_arguments().filter(|a| !a.is_hide_set()) {
                        let Some(name) = arg.get_long() else { continue };
                        if !cut && arg.get_help_heading() == Some("CUT") && name != "bg" { continue; }
                        assert!(text.contains(&format!("--{name}")), "{lang:?} {name}");
                    }
                    assert_eq!(text.contains("--norefine"), cut);
                    if !crate::desktop::packaged() { assert!(text.contains("trim20px")); }
                    assert!(text.contains("--baseline"));
                    assert!(m.format_help.contains("JPEG Q85 · Progressive"));
                    assert!(m.guide.only_size.contains("JPEG Q85 · Progressive"));
                    assert!(text.contains("JPEG Q85 · Progressive"));
                    assert!(!text.contains("--progressive"));
                    let g = &m.guide;
                    assert!(text.lines().any(|line| line.contains(g.document_label) && line.contains("PDF")));
                    let heading = text.lines().position(|line| line.contains(g.option) && line.contains('│')).unwrap();
                    assert!(text.lines().position(|line| line.contains(g.parameters)).unwrap() < heading);
                    assert!(heading < text.lines().position(|line| line.contains("--size 800")).unwrap());
                    let mut end = 0;
                    for title in [g.parameters, m.h_print, g.documents, g.output, m.h_misc, m.h_input, g.formats, g.slides, g.existing, g.frames, g.movies, g.examples] {
                        let pos = text[end..].find(title).unwrap_or_else(|| panic!("{lang:?} {title}"));
                        end += pos + title.len();
                    }
                    if !cut {
                        assert!(text.find(m.cut_hint).unwrap() < text.find(g.parameters).unwrap());
                    }
                    assert!(text.find("--exif").unwrap() < text.find(m.h_print).unwrap());
                    let slides = &text[text.find(g.slides).unwrap()..text.find(g.existing).unwrap()];
                    assert!(!slides.to_lowercase().contains("jpg"));
                    for s in ["--max 17MB", "--trim 20px", "w20cm_h10cm", "JPEG Q85", "APNG", "pic_000001.webp", "--animate --output movie.png", "< photo.jpg > out.webp"] {
                        assert!(text.contains(s), "{lang:?} {s}");
                    }
                    assert!(!text.contains("*.jpg"));
                    if framed && !colors_enabled() {
                        for line in text.lines() { assert_eq!(text_width(line), WIDTH + 8, "{line}"); }
                    }
                }
            }
        }
    }

    #[test]
    fn dev18_reference_matches_its_entry_point() {
        for &(lang, _, _) in crate::lang::LANGUAGES {
            for cut in [false, true] {
                for portable in [None, Some("SeaMaestro_video_1280_ru.exe")] {
                    for menu in [true, false] {
                        let body = render(lang, cut, true, menu, portable);
                        let plain = body.replace(GREEN, "").replace(YELLOW, "").replace(RESET, "");
                        let g = &messages(lang).guide;
                        assert!(plain.contains(g.video_only) && plain.contains("WebM"));
                        let gif = plain.lines().find(|line| line.contains("1 GIF ")).unwrap();
                        assert!(gif.contains(crate::console_text::labels(lang).each) && !gif.contains("APNG"));
                        let frames = plain.lines().find(|line| {
                            let key = line.trim().trim_start_matches('║').split('│').next().unwrap().trim();
                            key == if menu { "frames" } else { "--frames" }
                        }).unwrap();
                        assert!(frames.contains("→ PNG"));
                        if !menu && !cut && portable.is_none() {
                            assert!(plain.contains("seamaestro --size 800"));
                        }
                        assert!(plain.contains("SeaMaestroCut") || cut);
                        assert!(!plain.contains("SeaMaestro Cut"));
                        assert_eq!(plain.to_lowercase().contains(".exe"), portable.is_some(), "{lang:?}");
                        assert_eq!(plain.matches(".lnk").count(), usize::from(portable.is_some()));
                        assert_eq!(plain.contains("[7]"), menu && portable.is_some());
                        assert_eq!(plain.contains("_trim20px_png.exe"), !menu && portable.is_some());
                        assert_eq!(plain.contains("--trim 20px"), !menu);
                        assert_eq!(plain.contains("--size"), !menu);
                        for removed in ["[3]", "[+]", "[?]", "[-]", "[L]", "Ctrl+V", "Strg+V"] {
                            assert!(!plain.contains(removed), "{lang:?} {removed}");
                        }
                        for key in ["[8]", "[9]", "[5]", "animate webp", "animate png", "trim / trim20px", "frames jpg"] {
                            assert_eq!(plain.contains(key), menu, "{lang:?} {key}");
                        }
                        if menu {
                            assert!(!plain.contains("--"), "{lang:?}");
                            if let Some(exe) = portable {
                                assert!(plain.contains(exe) && plain.matches('⚠').count() >= 2);
                            }
                        } else if portable.is_some() {
                            assert!(plain.contains("_800_webp.exe") && plain.contains("_video_1280_fps15.exe"));
                        }
                        for line in plain.lines() {
                            assert_eq!(text_width(line), WIDTH + 8, "{line}");
                            assert!(line.matches('│').count() <= 1, "{line}");
                            assert!(!line.contains('…') || !line.contains('│'), "Truncated cell {line}");
                        }
                    }
                }
            }
        }
    }
}
