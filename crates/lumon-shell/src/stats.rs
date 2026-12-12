//! Counters of the glass pass, logged every two seconds of activity.

use std::time::Duration;

#[derive(Debug, Default)]
pub struct Stats {
    page_frames: u32,
    page_time: Duration,
    video_frames: u32,
    video_time: Duration,
    deferred: u32,
    refused: u32,
    new_pictures: u32,
    behind_sum: i64,
    behind_max: i64,
    behind_n: u32,
    behind_late: u32,
    flip_wait: Duration,
    flip_max: Duration,
    flips: u32,
    video_decode: Duration,
    decodes: u32,
    layer_time: Duration,
    layers: u32,
    blit_time: Duration,
    blits: u32,
}

impl Stats {
    /// A composed page frame, with the time it took on the CPU side (the pass waits for the GPU).
    pub fn page(&mut self, took: Duration) {
        self.page_frames += 1;
        self.page_time += took;
    }

    /// An extra commit for a new picture.
    pub fn video(&mut self, took: Duration) {
        self.video_frames += 1;
        self.video_time += took;
    }

    /// Where the time of a frame went (`compose::Parts`).
    pub fn parts(&mut self, video: Option<Duration>, layer: Option<Duration>, blit: Option<Duration>) {
        if let Some(v) = video {
            self.video_decode += v;
            self.decodes += 1;
        }
        if let Some(l) = layer {
            self.layer_time += l;
            self.layers += 1;
        }
        if let Some(b) = blit {
            self.blit_time += b;
            self.blits += 1;
        }
    }

    pub fn deferred(&mut self) {
        self.deferred += 1;
    }

    pub fn refused(&mut self) {
        self.refused += 1;
    }

    /// A sample of how far the glass picture is behind the video layer, microseconds (more than one frame of 24 fps = 42 ms is late).
    pub fn behind(&mut self, us: i64) {
        self.behind_sum += us;
        self.behind_max = self.behind_max.max(us);
        self.behind_n += 1;
        if us > 42_000 {
            self.behind_late += 1;
        }
    }

    /// The time from the poll that found a new picture to the flip of the commit that shows it.
    pub fn picture_to_flip(&mut self, took: Duration) {
        self.flip_wait += took;
        self.flip_max = self.flip_max.max(took);
        self.flips += 1;
    }

    pub fn new_picture(&mut self) {
        self.new_pictures += 1;
    }

    /// The line for the log and the reset counters; None when nothing happened.
    pub fn take_line(&mut self) -> Option<String> {
        let s = std::mem::take(self);
        if s.page_frames + s.video_frames + s.refused == 0 {
            return None;
        }
        let avg = |t: Duration, n: u32| if n == 0 { 0.0 } else { t.as_secs_f64() * 1000.0 / n as f64 };
        Some(format!(
            "glass: pictures={} page_frames={} page_ms={:.2} extra_commits={} extra_ms={:.2} deferred={} refused={} decode_ms={:.2}x{} layer_ms={:.2}x{} blit_ms={:.2} behind_ms={:.1}/{:.1}x{} late={} pic_to_flip_ms={:.1}/{:.1}x{}",
            s.new_pictures,
            s.page_frames,
            avg(s.page_time, s.page_frames),
            s.video_frames,
            avg(s.video_time, s.video_frames),
            s.deferred,
            s.refused,
            avg(s.video_decode, s.decodes),
            s.decodes,
            avg(s.layer_time, s.layers),
            s.layers,
            avg(s.blit_time, s.blits),
            if s.behind_n == 0 { 0.0 } else { s.behind_sum as f64 / 1000.0 / s.behind_n as f64 },
            s.behind_max as f64 / 1000.0,
            s.behind_n,
            s.behind_late,
            avg(s.flip_wait, s.flips),
            s.flip_max.as_secs_f64() * 1000.0,
            s.flips
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_has_the_averages_and_the_counters_start_again() {
        let mut s = Stats::default();
        assert_eq!(s.take_line(), None);
        s.page(Duration::from_millis(2));
        s.page(Duration::from_millis(4));
        s.video(Duration::from_millis(9));
        s.new_picture();
        s.deferred();
        assert_eq!(s.take_line().unwrap(), "glass: pictures=1 page_frames=2 page_ms=3.00 extra_commits=1 extra_ms=9.00 deferred=1 refused=0 decode_ms=0.00x0 layer_ms=0.00x0 blit_ms=0.00 behind_ms=0.0/0.0x0 late=0 pic_to_flip_ms=0.0/0.0x0");
        assert_eq!(s.take_line(), None);
    }

    #[test]
    fn refusals_alone_are_reported() {
        let mut s = Stats::default();
        s.refused();
        assert!(s.take_line().unwrap().contains("refused=1 "));
    }
}
