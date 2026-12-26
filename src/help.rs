use unicode_width::UnicodeWidthStr;

use crate::lang::{messages, Lang};

const GREEN: &str = "\x1b[92m";
const YELLOW: &str = "\x1b[93m";
const RESET: &str = "\x1b[0m";

fn colors_enabled() -> bool {
    if std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    std::io::IsTerminal::is_terminal(&std::io::stderr())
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

    fn row(&mut self, preset: &str, cli: &str, description: &str) {
        let left = format!("{} │ {} │ ", pad_right(preset, 16), pad_right(cli, 20));
        for (i, line) in wrap_value(description, WIDTH - 42).iter().enumerate() {
            let prefix = if i == 0 { &left } else { "                 │                      │ " };
            self.line(&format!("{prefix}{line}"), "");
        }
    }
}

pub(crate) fn manual(lang: Lang, cut: bool, framed: bool) -> String {
    let m = messages(lang);
    let g = &m.guide;
    let anim = crate::animation::help(lang);
    let mut h = Manual { lines: Vec::new(), framed };
    if framed {
        h.lines.push(format!("  ╔{}╗", "═".repeat(WIDTH + 4)));
    } else {
        let title = if cut { m.banner_title_cut } else { m.banner_title };
        h.text(&format!("{title} {}\n{}\n{}", env!("CARGO_PKG_VERSION"), m.banner_tagline, m.banner_by));
    }
    h.line(g.start, GREEN);
    h.text(g.rename);
    if cut {
        h.text("SeaMaestroCut.exe → PNG     SeaMaestroCut_nocut_jpg.exe → JPEG Q85 · Progressive");
        h.text(m.cut_example);
    } else {
        h.text("SeaMaestro.exe → JPEG Q85 · Progressive");
        h.text("SeaMaestro1500.exe → 1500 px · JPEG Q85 · Progressive");
    }
    h.text("SeaMaestro800webp.exe → 800 px · WebP     SeaMaestro_merge.exe → PDF");
    h.text("SeaMaestro_gif.exe → GIF     SeaMaestro_png.exe → PNG");
    if !cut {
        for line in wrap_line(m.cut_hint, WIDTH) {
            h.line(&line, YELLOW);
        }
    }
    h.title(m.h_resize);
    h.line(&format!("{} │ {} │ {}", pad_right("EXE  (_ / -)",16), pad_right("CLI",20), g.action), YELLOW);
    for ((name, option), desc) in [
        ("800", "--size 800"), ("w800", "--size w800"), ("h600", "--size h600"),
        ("800x600", "--size 800x600"), ("50p / 50pct", "--size 50pct"), ("0", "--size 0"),
    ].into_iter().zip(g.sizes) {
        h.row(name, option, desc);
    }
    h.title(m.h_print);
    h.row("w20cm / h100mm", "--size w20cm", g.print[0]);
    h.row("w20cm_h10cm", "--size w20cm_h10cm", g.print[1]);
    h.row("dpi300", "--dpi 300", m.dpi_help);
    h.title(&crate::animation::label(lang).to_uppercase());
    h.row("gif / apng", "--format gif", anim[4]);
    h.row("jpg / png / webp", "--format png", anim[5]);
    h.row("animate", "--animate", anim[0]);
    h.row("delay500", "--delay 500", anim[1]);
    h.row("loop0", "--loop 0", anim[2]);
    h.row("frames", "--frames", anim[3]);
    h.text(crate::animation::video::help(lang));
    h.text("SeaMaestro_video.exe · --video --fps 1…30 · --start 1:20 --duration 15 / all");
    h.text("SeaMaestro_video_960_fps15.exe · --video --size 960 --fps 15");
    h.text("SeaMaestro_video_webp_speed2x.exe · --video --format webp --speed 2");
    h.text("SeaMaestro_video_png.exe · --video --format png (APNG) · --speed 0.5 / 1 / 2.6");
    if cut { h.row("cut", "--cut", anim[6]); }
    h.text(match lang {
        Lang::En => "One clip, JPG / PNG / WebP. The filename becomes a prefix for numbered frames.",
        Lang::Ru => "Один ролик, JPG / PNG / WebP. К имени добавляется номер кадра.",
        Lang::Uk => "Один ролик, JPG / PNG / WebP. До назви додається номер кадру.",
        Lang::De => "Ein Clip, JPG / PNG / WebP. Die Bildnummer wird an den Dateinamen angehängt.",
        Lang::Es => "Un clip, JPG / PNG / WebP. Se añade al nombre el número de fotograma.",
        Lang::Fr => "Un clip, JPG / PNG / WebP. Le numéro de l’image est ajouté au nom du fichier.",
        Lang::El => "Ένα κλιπ, JPG / PNG / WebP. Ο αριθμός καρέ προστίθεται στο όνομα αρχείου.",
        Lang::Fil => "Isang clip, JPG / PNG / WebP. Idinaragdag ang numero ng frame sa pangalan.",
    });
    h.text("photo.jpg --format webp --output pic.webp  →  pic.webp");
    h.text("clip.gif --output pic.webp  →  pic_000001.webp, pic_000002.webp, …");
    h.text("clip.gif --animate --output movie.webp  →  movie.webp");
    h.text("clip.gif --animate --output movie.png  →  movie.png (APNG)");
    h.text("SeaMaestro_animate_webp.exe  =  --animate --format webp");
    h.text("A/ + B/ → SeaMaestroResized/A.gif + SeaMaestroResized/B.gif");
    h.title(g.parameters);
    h.row("jpg / png / webp", "--format jpeg", m.format_help);
    h.row("q85", "--quality 85", m.quality_help);
    h.row("max17mb", "--max 17MB", m.max_help);
    h.row("bw", "--bw", m.bw_help);
    h.row("lossless", "--lossless", m.lossless_help);
    h.row("baseline", "--baseline", m.baseline_help);
    h.row("sharp", "--sharpen", m.sharpen_help);
    h.row("trim / trim20px", "--trim 20px", m.trim_help);
    h.row("bgwhite", "--bg white", m.bg_help);
    h.title(g.documents);
    h.row("scan", "--scan", m.scan_help);
    h.row("crop", "--crop", m.crop_help);
    h.row("merge", "--merge", m.merge_help);
    if cut {
        h.title(m.h_cut);
        h.row("cut", "--cut", m.cut_help);
        h.row("nocut", "--nocut", m.nocut_help);
        h.row("soft", "--soft", m.soft_help);
        h.row("hard", "--hard", m.hard_help);
        h.row("plain", "--plain", m.plain_help);
        h.row("norefine", "--norefine", m.no_refine_help);
        h.row("epauto / epcpu", "--ep auto", m.ep_help);
        h.row("threads4", "--threads 4", m.threads_help);
        h.row("tile", "--tile", m.tile_help);
    }
    h.title(g.output);
    h.row("name", "--name", m.name_help);
    h.row("exif", "--exif", m.keep_exif_help);
    h.row("—", "--output PATH", m.output_help);
    h.row("—", "--preview DIR", m.preview_help);
    h.title(m.h_misc);
    h.row("nopause", "--nopause", m.no_pause_help);
    h.row("shanty", "--shanty", m.shanty_help);
    h.row("—", "--help / --version", g.flags);
    h.title(g.languages);
    h.row("ru", "--lang ru", "en · ru · uk · de · es · fr · el · fil");
    h.title(m.h_input);
    h.text("JPEG JXL PNG APNG WebP AVIF ICO TIFF QOI BMP GIF SVG SVGZ HEIC HEIF HIF\nTGA PNM PBM PGM PPM PAM DDS HDR EXR FF\nRAW  CR2 CR3 CRW NEF NRW ARW SRF SR2 DNG RAF ORF PEF RW2 MRW MEF ERF KDC DCS DCR SRW IIQ 3FR MOS X3F ARI");
    h.title(g.formats);
    h.text("JPEG (jpg) · PNG · WebP · AVIF · JXL · GIF · APNG · TIFF (tif) · ICO · QOI · BMP · PDF");
    h.title(g.examples);
    h.text(r#"SeaMaestro_q80_w800_webp.exe = --quality 80 --size w800 --format webp
SeaMaestro_trim5p_png.exe    = --trim 5% --format png
SeaMaestro_max17mb_merge.exe = --max 17MB --merge
SeaMaestro.exe --merge --scan scans\
SeaMaestro.exe --format gif --delay 500 --loop 0 photos\
cmd.exe /d /c "SeaMaestro.exe --format webp < photo.jpg > out.webp""#);
    if framed {
        h.lines.push(format!("  ╚{}╝", "═".repeat(WIDTH + 4)));
    }
    h.lines.join("\n")
}

pub(crate) fn print_help_table() {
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
                    assert!(text.contains("--baseline"));
                    assert!(m.format_help.contains("JPEG Q85 · Progressive"));
                    assert!(crate::animation::help(lang)[5].contains("JPEG Q85 · Progressive"));
                    assert!(text.contains("JPEG Q85 · Progressive"));
                    assert!(!text.contains("--progressive"));
                    let heading = text.find("EXE  (_ / -)").unwrap();
                    assert!(text.find(m.h_resize).unwrap() < heading && heading < text.find("--size 800").unwrap());
                    assert!(text.find(m.h_input).unwrap() < text.find(m.guide.formats).unwrap());
                    assert!(text.find(m.guide.formats).unwrap() < text.find(m.guide.examples).unwrap());
                    if !cut {
                        assert!(text.find(m.cut_hint).unwrap() < text.find(m.h_resize).unwrap());
                    }
                    let animation = text.find(&crate::animation::label(lang).to_uppercase()).unwrap();
                    assert!(text.find(m.h_print).unwrap() < animation);
                    assert!(animation < text.find(m.guide.parameters).unwrap());
                    for s in ["--max 17MB", "trim20px", "w20cm_h10cm", "JPEG Q85", "APNG", "pic_000001.webp", "--animate --output movie.png", "< photo.jpg > out.webp"] {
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
}
