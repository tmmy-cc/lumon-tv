//! Pure-Rust external sidecar subtitle parsers for SRT (`.srt`), WebVTT (`.vtt`),
//! and ASS/SSA (`.ass`, `.ssa`) files.

use crate::demux::SubtitleCue;
use std::path::Path;

/// Parses an external subtitle file based on its extension (`.srt`, `.vtt`, `.ass`, `.ssa`).
pub fn parse_subtitle_file(path: &Path) -> Option<Vec<SubtitleCue>> {
    let text = std::fs::read_to_string(path).ok()?;
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "srt" => Some(parse_srt(&text)),
        "vtt" => Some(parse_vtt(&text)),
        "ass" | "ssa" => Some(parse_ass(&text)),
        _ => None,
    }
}

/// Parses SubRip (`.srt`) text into timed [`SubtitleCue`]s.
pub fn parse_srt(input: &str) -> Vec<SubtitleCue> {
    let clean = input.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    for block in clean.split("\n\n") {
        let mut lines = block.lines().map(str::trim).filter(|l| !l.is_empty());
        let Some(first) = lines.next() else { continue };
        let timing = if first.contains("-->") {
            first
        } else {
            let Some(second) = lines.next() else { continue };
            second
        };
        let Some((start_us, end_us)) = parse_arrow_timing(timing) else { continue };
        let body: Vec<&str> = lines.collect();
        if body.is_empty() {
            continue;
        }
        let text = strip_basic_tags(&body.join("\n"));
        if !text.is_empty() {
            cues.push(SubtitleCue { start_us, end_us, text, image: None });
        }
    }
    cues
}

/// Parses WebVTT (`.vtt`) text into timed [`SubtitleCue`]s.
pub fn parse_vtt(input: &str) -> Vec<SubtitleCue> {
    let clean = input.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    let body = clean.strip_prefix("WEBVTT").unwrap_or(&clean);
    parse_srt(body)
}

/// Parses SubStation Alpha (`.ass` / `.ssa`) text into timed [`SubtitleCue`]s.
pub fn parse_ass(input: &str) -> Vec<SubtitleCue> {
    let clean = input.trim_start_matches('\u{feff}');
    let mut cues = Vec::new();
    for line in clean.lines() {
        let Some(rest) = line.strip_prefix("Dialogue:") else { continue };
        // Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
        let mut parts = rest.splitn(10, ',');
        let _layer = parts.next();
        let (Some(start_s), Some(end_s)) = (parts.next(), parts.next()) else { continue };
        let Some(start_us) = parse_timestamp(start_s.trim()) else { continue };
        let Some(end_us) = parse_timestamp(end_s.trim()) else { continue };
        let Some(raw_text) = parts.nth(6) else { continue };
        let text = clean_ass_text(raw_text);
        if !text.is_empty() {
            cues.push(SubtitleCue { start_us, end_us, text, image: None });
        }
    }
    cues.sort_by_key(|c| c.start_us);
    cues
}

fn parse_arrow_timing(line: &str) -> Option<(u64, u64)> {
    let (lhs, rhs) = line.split_once("-->")?;
    let start = parse_timestamp(lhs.trim())?;
    let end_tok = rhs.trim().split_whitespace().next()?;
    let end = parse_timestamp(end_tok)?;
    Some((start, end.max(start)))
}

/// Parses `HH:MM:SS,mmm`, `HH:MM:SS.mmm`, `MM:SS.mmm`, or ASS `H:MM:SS.cc` into microseconds.
fn parse_timestamp(s: &str) -> Option<u64> {
    let s = s.trim();
    let (hms, frac_s) = match s.split_once([',', '.']) {
        Some((a, b)) => (a, b),
        None => (s, "0"),
    };
    let nums: Vec<u64> = hms.split(':').map(|p| p.parse::<u64>().ok()).collect::<Option<Vec<_>>>()?;
    let (h, m, sec) = match nums.as_slice() {
        [h, m, s] => (*h, *m, *s),
        [m, s] => (0, *m, *s),
        _ => return None,
    };
    let frac_us = match frac_s.len() {
        0 => 0,
        1 => frac_s.parse::<u64>().ok()? * 100_000,
        2 => frac_s.parse::<u64>().ok()? * 10_000,
        3 => frac_s.parse::<u64>().ok()? * 1_000,
        _ => frac_s[..3].parse::<u64>().ok()? * 1_000,
    };
    Some((h * 3600 + m * 60 + sec) * 1_000_000 + frac_us)
}

fn strip_basic_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.trim().to_string()
}

fn clean_ass_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_brace = false;
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '{' {
            in_brace = true;
            continue;
        }
        if ch == '}' {
            in_brace = false;
            continue;
        }
        if in_brace {
            continue;
        }
        if ch == '\\' {
            if let Some(&next) = chars.peek() {
                if next == 'N' || next == 'n' {
                    chars.next();
                    out.push('\n');
                    continue;
                }
                if next == 'h' {
                    chars.next();
                    out.push(' ');
                    continue;
                }
            }
        }
        out.push(ch);
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_srt_and_vtt_cues() {
        let srt = "\u{feff}1\r\n00:00:01,500 --> 00:00:04,250\r\n<i>Hello</i>\r\nWorld\r\n\r\n2\r\n00:01:00,000 --> 00:01:02,000\r\nSecond\r\n";
        let cues = parse_srt(srt);
        assert_eq!(cues.len(), 2);
        assert_eq!((cues[0].start_us, cues[0].end_us, cues[0].text.as_str()), (1_500_000, 4_250_000, "Hello\nWorld"));
        assert_eq!((cues[1].start_us, cues[1].end_us, cues[1].text.as_str()), (60_000_000, 62_000_000, "Second"));

        let vtt = "WEBVTT\n\n00:02.000 --> 00:05.500 align:center\nCue text\n";
        let vc = parse_vtt(vtt);
        assert_eq!(vc.len(), 1);
        assert_eq!((vc[0].start_us, vc[0].end_us, vc[0].text.as_str()), (2_000_000, 5_500_000, "Cue text"));
    }

    #[test]
    fn parses_ass_dialogue_lines() {
        let ass = "[Events]\nDialogue: 0,0:00:10.50,0:00:13.00,Default,,0,0,0,,{\\i1}First\\NSecond\n";
        let cues = parse_ass(ass);
        assert_eq!(cues.len(), 1);
        assert_eq!((cues[0].start_us, cues[0].end_us, cues[0].text.as_str()), (10_500_000, 13_000_000, "First\nSecond"));
    }
}
