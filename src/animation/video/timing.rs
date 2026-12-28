//! Integer time in Media Foundation units (100 ns). Only output boundaries
//! are rounded. Rounding a frame duration instead would make a 15 fps
//! capture run for 1.05 seconds per second.
use super::*;

pub(super) const SEC: i64 = 10_000_000;

pub(super) fn parse_time(raw: &str) -> Option<i64> {
    let field = |s: &str| {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            None
        } else {
            s.parse::<i64>().ok()
        }
    };
    let value = raw.trim();
    let (main, frac) = match value.split_once(['.', ',']) {
        Some((whole, f)) if f.len() <= 7 => (whole, field(f)? * 10i64.pow(7 - f.len() as u32)),
        Some(_) => return None,
        None => (value, 0),
    };
    let mut secs = 0i64;
    for (i, part) in main.split(':').enumerate() {
        let n = field(part)?;
        if i > 2 || (i > 0 && (n >= 60 || part.len() != 2)) {
            return None;
        }
        secs = secs.checked_mul(60)?.checked_add(n)?;
    }
    secs.checked_mul(SEC)?.checked_add(frac)
}

pub(crate) fn clock(t: i64) -> String {
    let s = t / SEC;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        s / 3600,
        s / 60 % 60,
        s % 60,
        t % SEC / 10000
    )
}

#[derive(Debug)]
pub(super) struct Back;

impl std::fmt::Display for Back {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("-")
    }
}

impl std::error::Error for Back {}

// The word "all" at the first prompt means the whole recording. At the
// second prompt it keeps the chosen start and runs through the end.
pub(super) fn choose(
    shortest: i64,
    preset: Option<i64>,
    total: i64,
    text: &Strings,
    mut input: impl BufRead,
    mut out: impl Write,
) -> Result<(i64, Option<i64>)> {
    let stop = if total > 0 { total } else { i64::MAX };
    if let Some(start) = preset {
        writeln!(out, "  {} · {}", text.begin, clock(start))?;
    } else {
        writeln!(out, "  {}", text.all)?;
        writeln!(out, "  {}", text.clip)?;
        writeln!(
            out,
            "    {} · {} 10 → Enter → {} 6 → Enter  (00:10–00:16)",
            text.example, text.begin, text.duration
        )?;
        writeln!(out, "    {} · --start 10 --duration 6", text.command)?;
    }
    writeln!(out, "  {} · 6 / 6,5 / 6.5 / 0:06 / 00:00:06", text.units)?;
    let mut ask =
        |label: &str, default: i64, hint: &str, min: i64, max: i64| -> Result<Option<i64>> {
            let ui = crate::console_text::labels(*LANG.read().unwrap());
            writeln!(out, "  {hint}\n  [-] {}    {}", ui.back, ui.help_link())?;
            loop {
                check_cancel()?;
                write!(out, "  {label} [{default}] > ")?;
                out.flush()?;
                let mut line = String::new();
                ensure!(input.read_line(&mut line)? > 0, "Ctrl+C");
                check_cancel()?;
                let value = line.trim();
                if value == "-" {
                    return Err(Back.into());
                }
                if value == "?" {
                    let lang = *LANG.read().unwrap();
                    let ui = crate::console_text::labels(lang);
                    writeln!(out, "{}", crate::help::interactive(lang, cfg!(feature="bg")))?;
                    writeln!(out, "  ↑ {}\n  {hint}", ui.scroll)?;
                    continue;
                }
                if value.eq_ignore_ascii_case("all") {
                    return Ok(None);
                }
                if value.is_empty() {
                    return Ok(Some(default * SEC));
                }
                if let Some(t) = parse_time(value).filter(|v| (min..=max).contains(v)) {
                    return Ok(Some(t));
                }
                let minimum = format!("{}", shortest as f64 / SEC as f64);
                let hint = text
                    .retry
                    .replace("0.02", &minimum)
                    .replace("0,02", &minimum.replace('.', ","));
                writeln!(out, "  ⚠ {hint}")?;
                if max < i64::MAX && total > 0 {
                    writeln!(out, "    {label} ≤ {}", clock(max))?;
                }
            }
        };
    ensure!(stop - preset.unwrap_or(0) >= shortest, "--speed · ≥ 0.02 s");
    let start = if let Some(start) = preset {
        start
    } else {
        let Some(start) = ask(text.begin, 0, text.enter, 0, stop - shortest)? else {
            return Ok((0, None));
        };
        start
    };
    let hint = if total > 0 {
        format!("{}  (all = {})", text.rest, clock(total - start))
    } else {
        text.rest.into()
    };
    let duration = ask(text.duration, 15, &hint, shortest, i64::MAX)?;
    Ok((start, duration))
}

pub(super) fn interval(settings: &Settings, total: i64) -> Result<(i64, i64, i64)> {
    let start = settings.start.unwrap_or(0);
    let duration = settings.duration;
    let stop = if total > 0 { total } else { i64::MAX };
    ensure!(start < stop, "--start < {}", clock(stop));
    // Presentation duration can be a demuxer estimate. It is useful for
    // progress, but only the user's requested end cuts a clip.
    let limit = duration.map_or(i64::MAX, |d| start.saturating_add(d));
    let end = limit.min(stop);
    ensure!(end > start, "--duration > 0");
    Ok((start, end, limit))
}

pub(super) fn ticks(dt: i64) -> u64 {
    ((dt as u64) + 50_000) / 100_000
}

pub(super) struct Grid {
    fps: i64,
    end: i64,
    denominator: i128,
    pub units: u64,
    pub elapsed: u64,
}

impl Grid {
    #[cfg(test)]
    fn new(fps: u8, length: i64) -> Self {
        Self::scaled(fps, length, 1000, true)
    }

    pub fn scaled(fps: u8, length: i64, speed: u32, gif: bool) -> Self {
        Self {
            fps: i64::from(fps),
            end: length,
            denominator: i128::from(SEC) * i128::from(speed),
            units: if gif { 100 } else { 1000 },
            elapsed: 0,
        }
    }

    pub fn ticks(&self, source: i64) -> u64 {
        ((i128::from(source) * i128::from(self.units) * 1000 + self.denominator / 2)
            / self.denominator) as u64
    }

    // All display slots strictly before the next PTS use the current sample.
    // Multiple slots in a pause require one conversion. Permit 1 hns rounding
    // of frame timestamps in a rational source timebase.
    pub fn until(&mut self, next: i64) -> u64 {
        let time = next.min(self.end);
        if time <= 0 {
            return 0;
        }
        let slots = (i128::from(time - 1) * i128::from(self.fps) * 1000 + self.denominator - 1)
            / self.denominator;
        let mut boundary = ((slots * i128::from(self.units) + i128::from(self.fps) / 2)
            / i128::from(self.fps)) as u64;
        let total = self.ticks(self.end);
        boundary = boundary.min(total);
        if time == self.end {
            boundary = total;
        }
        if self.units == 100 && total == boundary + 1 && boundary > 1 {
            boundary -= 1;
        }
        let dt = boundary.saturating_sub(self.elapsed);
        self.elapsed += dt;
        dt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_next_speed_and_delays_use_absolute_boundaries() {
        for gif in [true, false] {
            for rate in [1, 10, 15, 30] {
                for speed in [10, 125, 500, 1000, 2600, 100_000] {
                    let mut grid = Grid::scaled(rate, 13 * SEC, speed, gif);
                    let mut sum = 0;
                    for i in 1..=13 * 120 {
                        sum += grid.until(i * SEC / 120);
                    }
                    assert_eq!(
                        sum,
                        (13 * grid.units * 1000 + u64::from(speed) / 2) / u64::from(speed)
                    );
                    assert!(grid.ticks(i64::MAX) > sum);
                }
            }
        }
        let mut grid = Grid::scaled(10, SEC, 2000, false);
        assert_eq!(
            [
                grid.until(SEC / 10),
                grid.until(SEC / 5),
                grid.until(SEC / 5 + 2)
            ],
            [100, 0, 100]
        );
    }

    #[test]
    fn dev11_clip_help_keeps_selected_start() {
        let l = strings(lang::Lang::En);
        let mut log = Vec::new();
        let chosen = choose(150_000, None, 60 * SEC, &l,
                            &b"?\n12.5\n?\n6\n"[..], &mut log).unwrap();
        assert_eq!(chosen, (125 * SEC / 10, Some(6 * SEC)));
        let text = String::from_utf8(log).unwrap();
        assert_eq!(text.matches("50p / 50pct").count(), 2);
        assert!(crate::help::manual(lang::Lang::En, false, false).contains("--size"));
        assert_eq!(text.matches("Duration [15]").count(), 2);
    }

    #[test]
    fn video_prompt_explains_choices_and_retries_only_the_invalid_field() {
        let l = strings(lang::Lang::En);
        let mut log = Vec::new();
        let result = choose(
            150_000,
            None,
            35 * SEC,
            &l,
            &b"oops\n35\n0:10\n0\n5.5\n"[..],
            &mut log,
        );
        assert_eq!(result.unwrap(), (10 * SEC, Some(55 * SEC / 10)));
        let log = String::from_utf8(log).unwrap();
        assert!(log.find(l.all).unwrap() < log.find("Start [0]").unwrap());
        assert!(log.find(l.clip).unwrap() < log.find("Start [0]").unwrap());
        assert!(log.find(l.rest).unwrap() < log.find("Duration [15]").unwrap());
        assert_eq!(log.matches("Start [0]").count(), 3);
        assert_eq!(log.matches("Duration [15]").count(), 2);
        assert!(choose(150_000, None, 0, &l, &b"bad\n"[..], Vec::new()).is_err());
    }

    #[test]
    fn video_five_examples_precede_their_prompts() {
        use lang::Lang::*;
        for language in [En, Ru, Uk, De, Es, Fr, El, Fil] {
            let l = strings(language);
            let mut output = Vec::new();
            let answer =
                choose(150_000, None, 35 * SEC, &l, &b"10\n0:06\n"[..], &mut output).unwrap();
            assert_eq!(answer, (10 * SEC, Some(6 * SEC)));
            let s = String::from_utf8(output).unwrap();
            let (before, after) = s.split_once(" [0] > ").unwrap();
            assert!(before.contains(&format!(
                "{} 10 → Enter → {} 6 → Enter",
                l.begin, l.duration
            )));
            assert!(before.contains("--start 10 --duration 6"));
            assert!(before.contains(l.units));
            assert!(after.contains("all = 00:00:25.000"));
            assert!(after.ends_with(" [15] > "));
        }
    }

    #[test]
    fn video_prompt_defaults_all_and_preset_start() {
        use lang::Lang::*;
        for language in [En, Ru, Uk, De, Es, Fr, El, Fil] {
            let l = strings(language);
            let run = |preset, input: &str| {
                let mut output = Vec::new();
                let answer = choose(150_000, preset, 0, &l, input.as_bytes(), &mut output).unwrap();
                let log = String::from_utf8(output).unwrap();
                assert_eq!(log.contains(l.all), preset.is_none());
                assert_eq!(log.contains(l.rest), input != "ALL\n");
                assert!(log.contains("all"));
                answer
            };
            assert_eq!(run(None, "ALL\n"), (0, None));
            assert_eq!(run(None, "\n\n"), (0, Some(15 * SEC)));
            assert_eq!(run(None, "1:20\nall\n"), (80 * SEC, None));
            assert_eq!(run(Some(SEC), "all\n"), (SEC, None));
        }
    }

    #[test]
    fn dev13_user_can_leave_either_clip_prompt() {
        for input in ["-\n","1\n-\n"] {
            let result = choose(150_000,None,0,&strings(lang::Lang::En),input.as_bytes(),Vec::new());
            assert!(result.unwrap_err().is::<Back>());
        }
    }

    #[test]
    fn video_times_are_decimal_and_checked() {
        for s in ["80.5", "80,5", "01:20.5", "1:20,5", "00:01:20.5"] {
            assert_eq!(parse_time(s), Some(805_000_000));
        }
        for s in [
            "",
            "-1",
            "1:",
            ".2",
            "1.3.4",
            "1:60",
            "1:0:60",
            "1:00:00:00",
            "inf",
            "1e8",
            "99999999999999",
        ] {
            assert_eq!(parse_time(s), None, "{s}");
        }
    }
    #[test]
    fn video_rounds_boundaries_and_borrows_for_short_tail() {
        let mut g = Grid::new(10, 1_100_000);
        assert_eq!((g.until(SEC / 10), g.until(SEC)), (9, 2));
        for rate in 1..=30 {
            let mut g = Grid::new(rate, SEC);
            let delays: Vec<_> = (1..=60)
                .map(|n| g.until(n * SEC / 60))
                .filter(|d| *d > 0)
                .collect();
            assert_eq!(delays.len(), rate as usize);
            assert_eq!(delays.iter().sum::<u64>(), 100);
            assert!(delays.iter().all(|d| *d >= 2));
        }
    }
}
