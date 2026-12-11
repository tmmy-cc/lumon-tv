//! Counts the frames that reached the display and the refreshes missed while the picture moved, and writes them every two
//! seconds as `frames: flips=<n> missed=<n> longest_ms=<ms> window_ms=<ms>` (the line tools/wpe/summarize.py reads).

use std::time::{Duration, Instant};

pub struct FlipLog {
    refresh: Duration,
    start: Option<Instant>,
    last: Option<Instant>,
    flips: u32,
    missed: u32,
    longest: Duration,
}

impl FlipLog {
    pub fn new(refresh_hz: u32) -> FlipLog {
        FlipLog { refresh: Duration::from_secs_f64(1.0 / refresh_hz.max(1) as f64), start: None, last: None, flips: 0, missed: 0, longest: Duration::ZERO }
    }

    /// Counts a flip at `now`; returns the line of a finished window.
    pub fn flip(&mut self, now: Instant) -> Option<String> {
        if let Some(last) = self.last {
            let gap = now.duration_since(last);
            // a pause of more than 100 ms is a picture at rest
            if gap < Duration::from_millis(100) {
                let refreshes = (gap.as_secs_f64() / self.refresh.as_secs_f64()).round() as u32;
                self.missed += refreshes.saturating_sub(1);
                self.longest = self.longest.max(gap);
            }
        }
        self.last = Some(now);
        self.flips += 1;
        let start = *self.start.get_or_insert(now);
        let window = now.duration_since(start);
        if window < Duration::from_secs(2) {
            return None;
        }
        let line = format!(
            "frames: flips={} missed={} longest_ms={:.1} window_ms={:.0}",
            self.flips,
            self.missed,
            self.longest.as_secs_f64() * 1000.0,
            window.as_secs_f64() * 1000.0
        );
        self.start = Some(now);
        self.flips = 0;
        self.missed = 0;
        self.longest = Duration::ZERO;
        Some(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_counts_its_flips_the_missed_refreshes_and_the_longest_gap() {
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);
        let mut log = FlipLog::new(60);
        let mut lines = Vec::new();
        // a flip every 16.7 ms, one gap of three refreshes, a pause of a second, and on to two seconds
        let mut t = 0.0;
        for i in 0..130 {
            t += if i == 50 { 50.0 } else if i == 80 { 1000.0 } else { 16.667 };
            if let Some(line) = log.flip(ms(t as u64)) {
                lines.push(line);
            }
        }
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("frames: flips="), "{}", lines[0]);
        assert!(lines[0].contains(" missed=2 "), "{}", lines[0]);
        assert!(lines[0].contains("longest_ms=50.0"), "{}", lines[0]);
    }
}
