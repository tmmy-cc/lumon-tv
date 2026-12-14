//! Animated Lumon TV boot splash rendered directly onto Linux `/dev/fb0`.
//!
//! Draws the Lumon TV mark and wordmark on `#06070a` with anti-aliased SDF primitives
//! matching `ui/public/lumon-mark.svg`, `ui/public/lumon-word.svg` and `ui/src/styles.css`:
//! frame draw-in, inner L draw-in, indicator dot pop-in, wordmark wipe-in, followed by
//! a subtle breathing pulse on the dot until `SIGTERM`/`SIGINT` when `lumon-shell` takes over.

use std::env;
use std::fs::File;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

const BG_R: u8 = 6;
const BG_G: u8 = 7;
const BG_B: u8 = 10;

/// Design canvas coordinates (scaled to the active framebuffer resolution).
const DESIGN_W: f32 = 1920.0;
const DESIGN_H: f32 = 1080.0;

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_signal(_sig: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

#[derive(Clone, Copy)]
struct Vec2 {
    x: f32,
    y: f32,
}

impl Vec2 {
    const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// Polyline with precomputed cumulative arc lengths for smooth `stroke-dashoffset` draw-in.
struct StrokePath {
    pts: Vec<Vec2>,
    cum_len: Vec<f32>,
    total_len: f32,
    half_width: f32,
    opacity: f32,
    /// Bounding box in design coordinates (expanded by half_width + AA margin).
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
}

impl StrokePath {
    fn new(pts: Vec<Vec2>, width: f32, opacity: f32) -> Self {
        let mut cum_len = Vec::with_capacity(pts.len());
        cum_len.push(0.0);
        let mut total = 0.0_f32;
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for (i, p) in pts.iter().enumerate() {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
            if i > 0 {
                let dx = p.x - pts[i - 1].x;
                let dy = p.y - pts[i - 1].y;
                total += (dx * dx + dy * dy).sqrt();
                cum_len.push(total);
            }
        }
        let half_width = width * 0.5;
        let pad = half_width + 3.0;
        Self {
            pts,
            cum_len,
            total_len: total.max(1e-5),
            half_width,
            opacity,
            min_x: min_x - pad,
            min_y: min_y - pad,
            max_x: max_x + pad,
            max_y: max_y + pad,
        }
    }

    /// Returns anti-aliased coverage in `[0, 1]` at design coordinate `(x, y)` for fraction `progress`.
    fn coverage(&self, x: f32, y: f32, progress: f32) -> f32 {
        if progress <= 0.0 || x < self.min_x || x > self.max_x || y < self.min_y || y > self.max_y {
            return 0.0;
        }
        let max_len = self.total_len * progress.min(1.0);
        let mut min_d2 = f32::INFINITY;
        for i in 0..self.pts.len().saturating_sub(1) {
            let l0 = self.cum_len[i];
            if l0 >= max_len {
                break;
            }
            let l1 = self.cum_len[i + 1];
            let a = self.pts[i];
            let b = if l1 <= max_len {
                self.pts[i + 1]
            } else {
                let frac = ((max_len - l0) / (l1 - l0).max(1e-5)).clamp(0.0, 1.0);
                Vec2::new(a.x + (self.pts[i + 1].x - a.x) * frac, a.y + (self.pts[i + 1].y - a.y) * frac)
            };
            let d2 = dist_sq_segment(x, y, a, b);
            if d2 < min_d2 {
                min_d2 = d2;
            }
        }
        let dist = min_d2.sqrt() - self.half_width;
        // 1.5 px smooth AA transition
        let cov = (0.5 - dist / 1.5).clamp(0.0, 1.0);
        cov * self.opacity
    }
}

fn dist_sq_segment(px: f32, py: f32, a: Vec2, b: Vec2) -> f32 {
    let vx = b.x - a.x;
    let vy = b.y - a.y;
    let wx = px - a.x;
    let wy = py - a.y;
    let len2 = vx * vx + vy * vy;
    if len2 <= 1e-6 {
        return wx * wx + wy * wy;
    }
    let t = ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0);
    let dx = px - (a.x + vx * t);
    let dy = py - (a.y + vy * t);
    dx * dx + dy * dy
}

fn append_arc(pts: &mut Vec<Vec2>, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, steps: usize) {
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let a = a0 + (a1 - a0) * t;
        pts.push(Vec2::new(cx + r * a.cos(), cy + r * a.sin()));
    }
}

fn append_quad(pts: &mut Vec<Vec2>, p0: Vec2, p1: Vec2, p2: Vec2, steps: usize) {
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        let x = u * u * p0.x + 2.0 * u * t * p1.x + t * t * p2.x;
        let y = u * u * p0.y + 2.0 * u * t * p1.y + t * t * p2.y;
        pts.push(Vec2::new(x, y));
    }
}

/// CSS `cubic-bezier(0.2, 0.8, 0.2, 1)` approximation via Newton-Raphson.
fn ease_lumon(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    let mut u = x;
    for _ in 0..5 {
        let bx = 3.0 * (1.0 - u) * (1.0 - u) * u * 0.2 + 3.0 * (1.0 - u) * u * u * 0.2 + u * u * u;
        let dbx = 3.0 * (1.0 - u) * (1.0 - u) * 0.2
            + 6.0 * (1.0 - u) * u * (0.2 - 0.2)
            + 3.0 * u * u * (1.0 - 0.2);
        if dbx.abs() < 1e-5 {
            break;
        }
        u = (u - (bx - x) / dbx).clamp(0.0, 1.0);
    }
    3.0 * (1.0 - u) * (1.0 - u) * u * 0.8 + 3.0 * (1.0 - u) * u * u * 1.0 + u * u * u
}

struct Lockup {
    frame: StrokePath,
    el: StrokePath,
    dot_center: Vec2,
    dot_radius: f32,
    word_paths: Vec<StrokePath>,
    word_left: f32,
    word_right: f32,
    /// Full dirty bounding box of the lockup in design coordinates.
    bbox: (usize, usize, usize, usize),
    /// Tight dirty bounding box around the pulsing indicator dot.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    dot_bbox: (usize, usize, usize, usize),
}

impl Lockup {
    fn build() -> Self {
        // Matches app.tsx + styles.css: 168px mark + 44px gap + 750px wordmark = 962px total width.
        let mark_size = 168.0_f32;
        let gap = 44.0_f32;
        let word_h = 120.0_f32;
        let word_w = word_h * (300.0 / 48.0);
        let total_w = mark_size + gap + word_w;

        let mark_x0 = (DESIGN_W - total_w) * 0.5;
        let mark_y0 = (DESIGN_H - mark_size) * 0.5;
        let ms = mark_size / 64.0;
        let mp = |x: f32, y: f32| Vec2::new(mark_x0 + x * ms, mark_y0 + y * ms);

        // Open rounded square: M42 5 H20 A15 15 0 0 0 5 20 V44 A15 15 0 0 0 20 59 H44 A15 15 0 0 0 59 44 V32
        let mut frame_pts = vec![mp(42.0, 5.0), mp(20.0, 5.0)];
        let pi = std::f32::consts::PI;
        append_arc(&mut frame_pts, mark_x0 + 20.0 * ms, mark_y0 + 20.0 * ms, 15.0 * ms, -pi * 0.5, -pi, 14);
        frame_pts.push(mp(5.0, 44.0));
        append_arc(&mut frame_pts, mark_x0 + 20.0 * ms, mark_y0 + 44.0 * ms, 15.0 * ms, pi, pi * 0.5, 14);
        frame_pts.push(mp(44.0, 59.0));
        append_arc(&mut frame_pts, mark_x0 + 44.0 * ms, mark_y0 + 44.0 * ms, 15.0 * ms, pi * 0.5, 0.0, 14);
        frame_pts.push(mp(59.0, 32.0));
        let frame = StrokePath::new(frame_pts, 5.0 * ms, 1.0);

        // Inner L: M24 19 V45 H43
        let el = StrokePath::new(vec![mp(24.0, 19.0), mp(24.0, 45.0), mp(43.0, 45.0)], 7.0 * ms, 1.0);

        let dot_center = mp(50.0, 14.0);
        let dot_radius = 4.5 * ms;

        // Wordmark: viewBox="90 8 300 48" rendered at height 120px (scale 2.5)
        let word_x0 = mark_x0 + mark_size + gap;
        let word_y0 = (DESIGN_H - word_h) * 0.5;
        let ws = word_h / 48.0;
        let wp = |x: f32, y: f32| Vec2::new(word_x0 + (x - 90.0) * ws, word_y0 + (y - 8.0) * ws);
        let sw = 6.0 * ws;

        let mut word_paths = Vec::new();
        // L (translate 96 14): M0 0 V36 H26
        word_paths.push(StrokePath::new(vec![wp(96.0, 14.0), wp(96.0, 50.0), wp(122.0, 50.0)], sw, 1.0));
        // U (translate 136 14): M0 0 V24 Q0 36 13 36 Q26 36 26 24 V0
        let mut u_pts = vec![wp(136.0, 14.0), wp(136.0, 38.0)];
        append_quad(&mut u_pts, wp(136.0, 38.0), wp(136.0, 50.0), wp(149.0, 50.0), 12);
        append_quad(&mut u_pts, wp(149.0, 50.0), wp(162.0, 50.0), wp(162.0, 38.0), 12);
        u_pts.push(wp(162.0, 14.0));
        word_paths.push(StrokePath::new(u_pts, sw, 1.0));
        // M (translate 176 14): M0 36 V0 L13 20 L26 0 V36
        word_paths.push(StrokePath::new(
            vec![wp(176.0, 50.0), wp(176.0, 14.0), wp(189.0, 34.0), wp(202.0, 14.0), wp(202.0, 50.0)],
            sw,
            1.0,
        ));
        // O (translate 216 14): rect 26x36 rx=13
        let mut o_pts = vec![wp(216.0, 27.0)];
        append_arc(&mut o_pts, word_x0 + (229.0 - 90.0) * ws, word_y0 + (27.0 - 8.0) * ws, 13.0 * ws, -pi, 0.0, 16);
        o_pts.push(wp(242.0, 37.0));
        append_arc(&mut o_pts, word_x0 + (229.0 - 90.0) * ws, word_y0 + (37.0 - 8.0) * ws, 13.0 * ws, 0.0, pi, 16);
        o_pts.push(wp(216.0, 27.0));
        word_paths.push(StrokePath::new(o_pts, sw, 1.0));
        // N (translate 256 14): M0 36 V0 L26 36 V0
        word_paths.push(StrokePath::new(
            vec![wp(256.0, 50.0), wp(256.0, 14.0), wp(282.0, 50.0), wp(282.0, 14.0)],
            sw,
            1.0,
        ));
        // T (translate 316 14, opacity 0.62): M0 0 H26  and  M13 0 V36
        word_paths.push(StrokePath::new(vec![wp(316.0, 14.0), wp(342.0, 14.0)], sw, 0.62));
        word_paths.push(StrokePath::new(vec![wp(329.0, 14.0), wp(329.0, 50.0)], sw, 0.62));
        // V (translate 356 14, opacity 0.62): M0 0 L13 36 L26 0
        word_paths.push(StrokePath::new(vec![wp(356.0, 14.0), wp(369.0, 50.0), wp(382.0, 14.0)], sw, 0.62));

        let bbox = (
            (mark_x0 - 32.0).max(0.0) as usize,
            (mark_y0 - 32.0).max(0.0) as usize,
            (word_x0 + word_w + 32.0).min(DESIGN_W) as usize,
            (mark_y0 + mark_size + 32.0).min(DESIGN_H) as usize,
        );
        let halo_pad = dot_radius * 2.8 + 4.0;
        let dot_bbox = (
            (dot_center.x - halo_pad).max(0.0) as usize,
            (dot_center.y - halo_pad).max(0.0) as usize,
            (dot_center.x + halo_pad).min(DESIGN_W) as usize,
            (dot_center.y + halo_pad).min(DESIGN_H) as usize,
        );

        Self {
            frame,
            el,
            dot_center,
            dot_radius,
            word_paths,
            word_left: word_x0,
            word_right: word_x0 + word_w,
            bbox,
            dot_bbox,
        }
    }

    /// Evaluates the pixel brightness (0.0 = background `#06070a`, 1.0 = pure white) at `(x, y)` and time `t_sec`.
    fn sample(&self, x: f32, y: f32, t_sec: f32) -> f32 {
        let frame_p = ease_lumon((t_sec - 0.15) / 1.0);
        let el_p = ease_lumon((t_sec - 0.75) / 0.60);

        let mut alpha = self.frame.coverage(x, y, frame_p);
        alpha = alpha.max(self.el.coverage(x, y, el_p));

        // Indicator dot pop-in (1.20s..1.90s: 0 -> 1.7 -> 1.0), then calm breathing halo after 2.40s.
        if t_sec > 1.20 {
            let dp = ((t_sec - 1.20) / 0.70).clamp(0.0, 1.0);
            let (scale, dot_op) = if dp < 0.60 {
                let u = ease_lumon(dp / 0.60);
                (1.7 * u, u)
            } else {
                let u = ease_lumon((dp - 0.60) / 0.40);
                (1.7 - 0.7 * u, 1.0)
            };
            let dx = x - self.dot_center.x;
            let dy = y - self.dot_center.y;
            let dist = (dx * dx + dy * dy).sqrt();
            let r = self.dot_radius * scale;
            let core = (0.5 - (dist - r) / 1.5).clamp(0.0, 1.0) * dot_op;

            if t_sec > 2.40 {
                // Calm 2.4s breathing pulse on the dot + soft halo while systemd finishes booting.
                let phase = ((t_sec - 2.40) * std::f32::consts::TAU / 2.4).cos();
                let pulse = 0.5 - 0.5 * phase; // 0 at t=2.4s -> 1 -> 0 smoothly
                let core_mod = core * (0.72 + 0.28 * (1.0 - pulse));
                let halo_r = self.dot_radius * (1.5 + 0.9 * pulse);
                let halo = ((1.0 - dist / halo_r).max(0.0)).powi(2) * (0.28 * pulse);
                alpha = alpha.max(core_mod.max(halo));
            } else {
                alpha = alpha.max(core);
            }
        }

        // Wordmark wipe-in (1.45s..2.35s) with soft 28px feathered edge.
        if t_sec > 1.45 && x >= self.word_left - 16.0 && x <= self.word_right + 16.0 {
            let wp = ease_lumon((t_sec - 1.45) / 0.90);
            let wipe_x = self.word_left + (self.word_right - self.word_left + 28.0) * wp;
            let mask = ((wipe_x - x) / 28.0).clamp(0.0, 1.0) * (wp * 6.0).min(1.0);
            if mask > 0.0 {
                let mut w_cov = 0.0_f32;
                for p in &self.word_paths {
                    w_cov = w_cov.max(p.coverage(x, y, 1.0));
                }
                alpha = alpha.max(w_cov * mask);
            }
        }

        alpha
    }
}

#[cfg(target_os = "linux")]
#[inline]
fn blend_pixel(alpha: f32, r_off: u32, g_off: u32, b_off: u32, a_off: u32) -> u32 {
    let a = alpha.clamp(0.0, 1.0);
    let r = (BG_R as f32 + (255.0 - BG_R as f32) * a).round() as u32;
    let g = (BG_G as f32 + (255.0 - BG_G as f32) * a).round() as u32;
    let b = (BG_B as f32 + (255.0 - BG_B as f32) * a).round() as u32;
    (r << r_off) | (g << g_off) | (b << b_off) | (0xff << a_off)
}

#[cfg(target_os = "linux")]
mod fbdev {
    use super::*;
    use std::fs::OpenOptions;
    use std::os::unix::io::AsRawFd;

    const FBIOGET_VSCREENINFO: libc::c_ulong = 0x4600;
    const FBIOPAN_DISPLAY: libc::c_ulong = 0x4606;
    const FBIOGET_FSCREENINFO: libc::c_ulong = 0x4602;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FbBitfield {
        offset: u32,
        length: u32,
        msb_right: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FbVarScreeninfo {
        xres: u32,
        yres: u32,
        xres_virtual: u32,
        yres_virtual: u32,
        xoffset: u32,
        yoffset: u32,
        bits_per_pixel: u32,
        grayscale: u32,
        red: FbBitfield,
        green: FbBitfield,
        blue: FbBitfield,
        transp: FbBitfield,
        nonstd: u32,
        activate: u32,
        height: u32,
        width: u32,
        accel_flags: u32,
        pixclock: u32,
        left_margin: u32,
        right_margin: u32,
        upper_margin: u32,
        lower_margin: u32,
        hsync_len: u32,
        vsync_len: u32,
        sync: u32,
        vmode: u32,
        rotate: u32,
        colorspace: u32,
        reserved: [u32; 4],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct FbFixScreeninfo {
        id: [u8; 16],
        smem_start: libc::c_ulong,
        smem_len: u32,
        type_: u32,
        type_aux: u32,
        visual: u32,
        xpanstep: u16,
        ypanstep: u16,
        ywrapstep: u16,
        line_length: u32,
        mmio_start: libc::c_ulong,
        mmio_len: u32,
        accel: u32,
        capabilities: u16,
        reserved: [u16; 2],
    }

    impl Default for FbFixScreeninfo {
        fn default() -> Self {
            unsafe { std::mem::zeroed() }
        }
    }

    pub fn run(lockup: &Lockup) -> Result<(), String> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/fb0")
            .map_err(|e| format!("open /dev/fb0: {e}"))?;
        let fd = file.as_raw_fd();

        let mut vinfo = FbVarScreeninfo::default();
        let mut finfo = FbFixScreeninfo::default();
        unsafe {
            if libc::ioctl(fd, FBIOGET_VSCREENINFO as _, &mut vinfo) < 0 {
                return Err("FBIOGET_VSCREENINFO failed".into());
            }
            if libc::ioctl(fd, FBIOGET_FSCREENINFO as _, &mut finfo) < 0 {
                return Err("FBIOGET_FSCREENINFO failed".into());
            }
        }
        if vinfo.bits_per_pixel != 32 || vinfo.xres == 0 || vinfo.yres == 0 {
            return Err(format!(
                "unsupported fb0 format: {}x{} {}bpp",
                vinfo.xres, vinfo.yres, vinfo.bits_per_pixel
            ));
        }

        let w = vinfo.xres as usize;
        let h = vinfo.yres as usize;
        let stride_u32 = (finfo.line_length as usize) / 4;
        let double_buf = vinfo.yres_virtual >= vinfo.yres * 2
            && (finfo.smem_len as usize) >= (finfo.line_length as usize) * h * 2;
        let map_len = (finfo.line_length as usize) * h * if double_buf { 2 } else { 1 };

        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                map_len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err("mmap /dev/fb0 failed".into());
        }

        let r_off = vinfo.red.offset;
        let g_off = vinfo.green.offset;
        let b_off = vinfo.blue.offset;
        let a_off = if vinfo.transp.length > 0 { vinfo.transp.offset } else { 24 };
        let bg = blend_pixel(0.0, r_off, g_off, b_off, a_off);

        let fb = unsafe { std::slice::from_raw_parts_mut(ptr as *mut u32, map_len / 4) };
        fb.fill(bg);

        let sx = DESIGN_W / w as f32;
        let sy = DESIGN_H / h as f32;
        let scale_box = |(x0, y0, x1, y1): (usize, usize, usize, usize)| {
            (
                ((x0 as f32 / sx).floor() as usize).min(w),
                ((y0 as f32 / sy).floor() as usize).min(h),
                ((x1 as f32 / sx).ceil() as usize).min(w),
                ((y1 as f32 / sy).ceil() as usize).min(h),
            )
        };
        let full_box = scale_box(lockup.bbox);
        let dot_box = scale_box(lockup.dot_bbox);

        // Local scratch buffer for the lockup bounding box so we copy cleanly into whichever page is active.
        let mut front = 0usize;
        let mut full_synced_pages = 0usize;
        let start = Instant::now();

        while !STOP.load(Ordering::Relaxed) {
            let t_sec = start.elapsed().as_secs_f32();
            let page = if double_buf { 1 - front } else { 0 };
            let page_off = page * h * stride_u32;

            // After the intro finishes (2.40s) and both buffers have the completed logo,
            // only redraw the small pulsing indicator dot region at 30 fps.
            let intro_done = t_sec > 2.45;
            let (rx0, ry0, rx1, ry1) = if intro_done && full_synced_pages >= 2 {
                dot_box
            } else {
                full_box
            };
            if intro_done && full_synced_pages < 2 {
                full_synced_pages += 1;
            }

            for y in ry0..ry1 {
                let dy = (y as f32 + 0.5) * sy;
                let row = page_off + y * stride_u32;
                for x in rx0..rx1 {
                    let dx = (x as f32 + 0.5) * sx;
                    let a = lockup.sample(dx, dy, t_sec);
                    fb[row + x] = if a <= 0.001 {
                        bg
                    } else {
                        blend_pixel(a, r_off, g_off, b_off, a_off)
                    };
                }
            }

            if double_buf {
                vinfo.yoffset = (page * h) as u32;
                unsafe {
                    libc::ioctl(fd, FBIOPAN_DISPLAY as _, &mut vinfo);
                }
                front = page;
            }

            let step = if intro_done && full_synced_pages >= 2 {
                Duration::from_millis(33)
            } else {
                Duration::from_millis(16)
            };
            std::thread::sleep(step);
        }

        unsafe {
            libc::munmap(ptr, map_len);
        }
        Ok(())
    }
}

fn dump_ppm(lockup: &Lockup, path: &str, t_ms: u64) -> Result<(), String> {
    let w = DESIGN_W as usize;
    let h = DESIGN_H as usize;
    let t_sec = t_ms as f32 / 1000.0;
    let mut buf = vec![0u8; w * h * 3];
    for y in 0..h {
        let dy = y as f32 + 0.5;
        for x in 0..w {
            let a = if x >= lockup.bbox.0 && x < lockup.bbox.2 && y >= lockup.bbox.1 && y < lockup.bbox.3 {
                lockup.sample(x as f32 + 0.5, dy, t_sec)
            } else {
                0.0
            };
            let idx = (y * w + x) * 3;
            buf[idx] = (BG_R as f32 + (255.0 - BG_R as f32) * a).round() as u8;
            buf[idx + 1] = (BG_G as f32 + (255.0 - BG_G as f32) * a).round() as u8;
            buf[idx + 2] = (BG_B as f32 + (255.0 - BG_B as f32) * a).round() as u8;
        }
    }
    let mut f = File::create(path).map_err(|e| format!("create {path}: {e}"))?;
    write!(f, "P6\n{w} {h}\n255\n").map_err(|e| e.to_string())?;
    f.write_all(&buf).map_err(|e| e.to_string())?;
    Ok(())
}

fn main() {
    unsafe {
        libc::signal(libc::SIGTERM, handle_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, handle_signal as *const () as libc::sighandler_t);
    }

    let lockup = Lockup::build();
    let args: Vec<String> = env::args().collect();
    if args.len() == 4 && args[1] == "--dump-ppm" {
        let ms: u64 = args[3].parse().unwrap_or(2400);
        if let Err(e) = dump_ppm(&lockup, &args[2], ms) {
            eprintln!("lumon-splash: {e}");
            std::process::exit(1);
        }
        return;
    }

    #[cfg(target_os = "linux")]
    if let Err(e) = fbdev::run(&lockup) {
        eprintln!("lumon-splash: {e}");
        std::process::exit(1);
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("lumon-splash: /dev/fb0 playback is Linux-only (use --dump-ppm <path> <ms>)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_progresses_from_blank_to_full_lockup() {
        let lockup = Lockup::build();
        // Before 0.15s everything is background.
        assert_eq!(lockup.sample(lockup.dot_center.x, lockup.dot_center.y, 0.0), 0.0);
        // After 1.90s the indicator dot is lit at full brightness.
        assert!(lockup.sample(lockup.dot_center.x, lockup.dot_center.y, 2.0) > 0.95);
        // After 2.40s the wordmark is visible and the dot breathes smoothly without going dark.
        let dot_a = lockup.sample(lockup.dot_center.x, lockup.dot_center.y, 2.4);
        let dot_b = lockup.sample(lockup.dot_center.x, lockup.dot_center.y, 3.6);
        assert!(dot_a > 0.9);
        assert!(dot_b > 0.65 && dot_b < dot_a);
    }
}
