//! The animation of a panel that the page describes once: opacity and offset follow a CSS timing function from a start value to the
//! value of the panel, on a clock that starts when the message arrives. The shell evaluates it for every page frame, so the page does
//! not have to measure and post the panels while its own CSS transition runs.

/// A CSS timing function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ease {
    Linear,
    /// `cubic-bezier(x1, y1, x2, y2)`; the keywords are written as their curves.
    Bezier(f32, f32, f32, f32),
}

impl Ease {
    /// Reads `linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out` or `cubic-bezier(a, b, c, d)`.
    pub fn parse(text: &str) -> Result<Ease, String> {
        let t = text.trim();
        match t {
            "linear" => return Ok(Ease::Linear),
            "ease" => return Ok(Ease::Bezier(0.25, 0.1, 0.25, 1.0)),
            "ease-in" => return Ok(Ease::Bezier(0.42, 0.0, 1.0, 1.0)),
            "ease-out" => return Ok(Ease::Bezier(0.0, 0.0, 0.58, 1.0)),
            "ease-in-out" => return Ok(Ease::Bezier(0.42, 0.0, 0.58, 1.0)),
            _ => {}
        }
        let inner = t.strip_prefix("cubic-bezier(").and_then(|r| r.strip_suffix(')')).ok_or_else(|| format!("unknown easing {text}"))?;
        let numbers: Vec<f32> = inner.split(',').map(|n| n.trim().parse::<f32>()).collect::<Result<_, _>>().map_err(|_| format!("bad numbers in {text}"))?;
        match numbers[..] {
            [a, b, c, d] if (0.0..=1.0).contains(&a) && (0.0..=1.0).contains(&c) && [b, d].iter().all(|v| v.abs() <= 4.0) => Ok(Ease::Bezier(a, b, c, d)),
            _ => Err(format!("bad cubic-bezier in {text}")),
        }
    }

    /// The eased progress for a linear progress `p` (clamped to 0..1).
    pub fn at(&self, p: f32) -> f32 {
        let p = p.clamp(0.0, 1.0);
        match *self {
            Ease::Linear => p,
            Ease::Bezier(x1, y1, x2, y2) => {
                let curve = |a: f32, b: f32, t: f32| 3.0 * a * (1.0 - t) * (1.0 - t) * t + 3.0 * b * (1.0 - t) * t * t + t * t * t;
                // x(t) = p is solved by bisection (x is monotonic for 0 <= x1, x2 <= 1)
                let (mut lo, mut hi) = (0.0f32, 1.0f32);
                for _ in 0..24 {
                    let mid = 0.5 * (lo + hi);
                    if curve(x1, x2, mid) < p {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                curve(y1, y2, 0.5 * (lo + hi))
            }
        }
    }
}

/// How long and how a quantity moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    pub ms: f32,
    pub delay: f32,
    pub ease: Ease,
    /// The time the animation had run when the page posted it (`currentTime`, delay included).
    pub t: f32,
}

impl Timing {
    /// The eased progress `elapsed_ms` after the message arrived.
    pub fn progress(&self, elapsed_ms: f32) -> f32 {
        self.ease.at((elapsed_ms + self.t - self.delay) / self.ms)
    }

    pub fn finished(&self, elapsed_ms: f32) -> bool {
        elapsed_ms + self.t >= self.delay + self.ms
    }
}

/// What a panel does from the arrival of its message: the offset at the start (the panel is at its own place at the end), and the opacity
/// at the start (the panel has its own opacity at the end).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anim {
    pub dx: f32,
    pub dy: f32,
    pub a0: f32,
    pub pos: Option<Timing>,
    pub alpha: Option<Timing>,
}

impl Anim {
    /// The offset (page px) from the place of the panel and the opacity `elapsed_ms` after the message arrived, for a panel of opacity `a`.
    pub fn at(&self, elapsed_ms: f32, a: f32) -> ((f32, f32), f32) {
        let offset = self.pos.map_or((0.0, 0.0), |t| {
            let k = 1.0 - t.progress(elapsed_ms);
            (self.dx * k, self.dy * k)
        });
        let alpha = self.alpha.map_or(a, |t| self.a0 + (a - self.a0) * t.progress(elapsed_ms));
        (offset, alpha)
    }

    pub fn finished(&self, elapsed_ms: f32) -> bool {
        self.pos.is_none_or(|t| t.finished(elapsed_ms)) && self.alpha.is_none_or(|t| t.finished(elapsed_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keywords_and_cubic_beziers_are_read_and_others_refused() {
        assert_eq!(Ease::parse("linear"), Ok(Ease::Linear));
        assert_eq!(Ease::parse(" ease "), Ok(Ease::Bezier(0.25, 0.1, 0.25, 1.0)));
        assert_eq!(Ease::parse("cubic-bezier(0.2, 0.8, 0.2, 1)"), Ok(Ease::Bezier(0.2, 0.8, 0.2, 1.0)));
        for bad in ["steps(4)", "cubic-bezier(1,2,3)", "cubic-bezier(2,0,0,1)", "cubic-bezier(a,b,c,d)", "bounce"] {
            assert!(Ease::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_easing_starts_at_0_ends_at_1_and_never_goes_back() {
        for text in ["linear", "ease", "ease-in", "ease-out", "ease-in-out", "cubic-bezier(0.2, 0.8, 0.2, 1)"] {
            let e = Ease::parse(text).unwrap();
            assert!(e.at(0.0).abs() < 1e-3 && (e.at(1.0) - 1.0).abs() < 1e-3, "{text}");
            let mut last = -1.0;
            for i in 0..=100 {
                let v = e.at(i as f32 / 100.0);
                assert!(v >= last - 1e-4, "{text} at {i}");
                last = v;
            }
            assert_eq!((e.at(-3.0), e.at(9.0)), (e.at(0.0), e.at(1.0)));
        }
    }

    #[test]
    fn the_ease_of_the_page_matches_known_points_of_the_css_curve() {
        // cubic-bezier(0.25, 0.1, 0.25, 1): about 0.41 at a quarter, 0.80 at the middle (the values of the CSS keyword `ease`)
        let e = Ease::parse("ease").unwrap();
        assert!((e.at(0.25) - 0.4085).abs() < 0.01, "{}", e.at(0.25));
        assert!((e.at(0.5) - 0.8024).abs() < 0.01, "{}", e.at(0.5));
        assert!((Ease::Linear.at(0.3) - 0.3).abs() < 1e-6);
    }

    fn slide_and_fade() -> Anim {
        let ease = Ease::Bezier(0.2, 0.8, 0.2, 1.0);
        Anim {
            dx: 0.0,
            dy: 40.0,
            a0: 0.0,
            pos: Some(Timing { ms: 380.0, delay: 0.0, ease, t: 0.0 }),
            alpha: Some(Timing { ms: 260.0, delay: 0.0, ease: Ease::Bezier(0.25, 0.1, 0.25, 1.0), t: 0.0 }),
        }
    }

    #[test]
    fn a_panel_slides_in_from_its_offset_and_fades_up_to_its_opacity() {
        let a = slide_and_fade();
        let ((dx, dy), alpha) = a.at(0.0, 1.0);
        assert!(dx == 0.0 && (dy - 40.0).abs() < 1e-3 && alpha.abs() < 1e-3, "{dy} {alpha}");
        let ((_, mid), mid_alpha) = a.at(130.0, 1.0);
        assert!(mid > 0.0 && mid < 20.0 && mid_alpha > 0.5 && mid_alpha < 1.0, "{mid} {mid_alpha}");
        let ((_, end), end_alpha) = a.at(400.0, 1.0);
        assert!(end.abs() < 1e-3 && (end_alpha - 1.0).abs() < 1e-3);
        assert!(!a.finished(379.0) && a.finished(380.0));
    }

    #[test]
    fn offset_and_opacity_move_monotonically() {
        let a = slide_and_fade();
        let mut last = (f32::MAX, -1.0f32);
        for ms in (0..=400).step_by(8) {
            let ((_, dy), alpha) = a.at(ms as f32, 1.0);
            assert!(dy <= last.0 + 1e-3 && alpha >= last.1 - 1e-3, "at {ms} ms");
            last = (dy, alpha);
        }
    }

    #[test]
    fn the_time_the_page_had_already_run_and_the_delay_shift_the_clock() {
        let ease = Ease::Linear;
        let t = Timing { ms: 100.0, delay: 50.0, ease, t: 20.0 };
        assert_eq!(t.progress(0.0), 0.0);
        assert!((t.progress(80.0) - 0.5).abs() < 1e-6);
        assert!(t.finished(130.0) && !t.finished(129.0));
    }

    #[test]
    fn a_panel_without_timings_stays_where_it_is() {
        let a = Anim { dx: 5.0, dy: 5.0, a0: 0.2, pos: None, alpha: None };
        assert_eq!(a.at(10.0, 0.7), ((0.0, 0.0), 0.7));
        assert!(a.finished(0.0));
    }
}
