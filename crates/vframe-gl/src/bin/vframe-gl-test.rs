//! vframe-gl-test: tests /dev/vframe_dmabuf and the decode pass with the GPU of the box.
//!
//!   vframe-gl-test probe  [--platform P]                           EGL and GL strings and the extensions that matter
//!   vframe-gl-test fake   OUT.ppm [--platform P]                   synthetic planes, swapped like the decoder writes them, through the decode pass
//!   vframe-gl-test udmabuf OUT.ppm [--platform P]                  the same planes through real dma-bufs made with /dev/udmabuf
//!   vframe-gl-test grab   OUT.ppm [--platform P] [--mode M]        the frame on the video layer through the decode pass, written as a PPM
//!   vframe-gl-test soak   SECONDS [--platform P] [--mode M]        every new frame imported and decoded; reports the costs
//!
//! P is `default`, `surfaceless` or `gbm:/dev/dri/renderD128`; M is `decode` (RGBA images of the planes, un-swapped
//! and converted by the decode pass) or `external` (one NV12 image and samplerExternalOES: the driver converts and
//! does not un-swap). `--endian N` replaces the mask the module reports, `--swap-uv` flips the chroma order. The
//! picture is read back only to write the file and to check a sample of frames in `soak`.

use std::os::fd::AsRawFd;
#[cfg(target_os = "linux")]
use std::fs::File;
#[cfg(target_os = "linux")]
use std::os::fd::{FromRawFd, OwnedFd};
use std::time::{Duration, Instant};
use vframe_gl::decode::*;
use vframe_gl::egl::*;
use vframe_gl::frame::*;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn write_ppm(path: &str, rgba: &[u8], w: u32, h: u32) -> Result<(), String> {
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    for px in rgba.chunks(4) {
        out.extend_from_slice(&px[..3]);
    }
    std::fs::write(path, out).map_err(|e| format!("{path}: {e}"))
}

struct Session {
    gl: Gl,
    display: Display,
}

fn start(platform: &str) -> Result<Session, String> {
    let gl = Gl::load()?;
    let display = gl.display(platform)?;
    gl.context(display)?;
    Ok(Session { gl, display })
}

fn probe(s: &Session) {
    let gl = &s.gl;
    println!("EGL vendor     {}", gl.egl_string(s.display, EGL_VENDOR));
    let egl_ext = gl.egl_string(s.display, EGL_EXTENSIONS);
    println!("EGL extensions {egl_ext}");
    println!("GL vendor      {}", gl.gl_string(GL_VENDOR));
    println!("GL renderer    {}", gl.gl_string(GL_RENDERER));
    println!("GL version     {}", gl.gl_string(GL_VERSION));
    let gl_ext = gl.gl_string(GL_EXTENSIONS);
    println!("GL extensions  {gl_ext}");
    for (name, haystack) in [
        ("EGL_EXT_image_dma_buf_import", &egl_ext),
        ("EGL_EXT_image_dma_buf_import_modifiers", &egl_ext),
        ("EGL_KHR_image_base", &egl_ext),
        ("GL_OES_EGL_image", &gl_ext),
        ("GL_OES_EGL_image_external", &gl_ext),
    ] {
        println!("{:<42} {}", name, if haystack.split_whitespace().any(|e| e == name) { "yes" } else { "no" });
    }
}

/// Synthetic planes (logical bytes): a luma ramp, and chroma that is blue on the left half and red on the right.
fn fake_planes(w: usize, h: usize, nv21: bool) -> (Vec<u8>, Vec<u8>) {
    let mut y = vec![0u8; w * h];
    for row in 0..h {
        for col in 0..w {
            y[row * w + col] = 16 + (row * 219 / (h - 1)) as u8;
        }
    }
    let mut uv = vec![0u8; w * h / 2];
    for row in 0..h / 2 {
        for col in 0..w / 2 {
            let (u, v) = if col < w / 4 { (200, 100) } else { (100, 200) };
            let (a, b) = if nv21 { (v, u) } else { (u, v) };
            uv[row * w + col * 2] = a;
            uv[row * w + col * 2 + 1] = b;
        }
    }
    (y, uv)
}

/// The planes as the decoder writes them: every group of 8 bytes of a line swapped by the mask.
fn memory_planes(w: usize, h: usize, nv21: bool, endian: u32) -> (Vec<u8>, Vec<u8>) {
    let (y, uv) = fake_planes(w, h, nv21);
    let swap = |plane: Vec<u8>| plane.chunks(w).flat_map(|line| swap_for_memory(line, endian)).collect::<Vec<u8>>();
    (swap(y), swap(uv))
}

fn check_halves(label: &str, rgba: &[u8], w: usize) -> Result<(), String> {
    let px = |x: usize, row: usize| &rgba[(row * w + x) * 4..(row * w + x) * 4 + 3];
    let (left, right) = (px(8, 20), px(w - 8, 20));
    println!("{label}: left {left:?} right {right:?}");
    if left[2] > left[0] && right[0] > right[2] {
        println!("{label}: OK");
        Ok(())
    } else {
        Err(format!("{label}: the colours of the halves are wrong"))
    }
}

fn fake(s: &Session, out: &str, args: &[String]) -> Result<(), String> {
    let gl = &s.gl;
    let (w, h) = (64usize, 36usize);
    let endian: u32 = arg(args, "--endian").and_then(|e| e.parse().ok()).unwrap_or(7);
    let nv21 = args.iter().any(|a| a == "--nv21");
    let (y, uv) = memory_planes(w, h, nv21, endian);
    let mut decoder = Decoder::new(gl)?;
    let mut tex = [0u32; 2];
    unsafe {
        (gl.gen_textures)(2, tex.as_mut_ptr());
        for (unit, (t, data, rows)) in [(tex[0], &y, h), (tex[1], &uv, h / 2)].into_iter().enumerate() {
            (gl.active_texture)(GL_TEXTURE0 + unit as u32);
            (gl.bind_texture)(GL_TEXTURE_2D, t);
            (gl.pixel_storei)(GL_UNPACK_ALIGNMENT, 1);
            (gl.tex_image_2d)(GL_TEXTURE_2D, 0, GL_RGBA as i32, texels(w as u32) as i32, rows as i32, 0, GL_RGBA, GL_UNSIGNED_BYTE, data.as_ptr() as *const _);
            (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, 0x2600);
            (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, 0x2600);
        }
    }
    let params = Params { width: w as u32, height: h as u32, nv21, full_range: false, matrix: 1, endian, argb: false, pq: false };
    decoder.decode_textures(gl, &params, tex[0], tex[1])?;
    let rgba = decoder.read_back(gl);
    write_ppm(out, &rgba, w as u32, h as u32)?;
    check_halves("fake", &rgba, w)
}

/// A neutral grey ramp (luma ramp, chroma 128) through the pass, as PQ and as SDR: the output must have R = G = B.
fn neutral(s: &Session, args: &[String]) -> Result<(), String> {
    let gl = &s.gl;
    let (w, h) = (64usize, 36usize);
    let matrix: u32 = arg(args, "--matrix").and_then(|e| e.parse().ok()).unwrap_or(2);
    let mut worst = 0i32;
    for pq in [false, true] {
        let mut y = vec![0u8; w * h];
        for row in 0..h {
            for col in 0..w {
                y[row * w + col] = 16 + (row * 219 / (h - 1)) as u8;
            }
        }
        let uv = vec![128u8; w * h / 2];
        let swap = |plane: Vec<u8>| plane.chunks(w).flat_map(|line| swap_for_memory(line, 7)).collect::<Vec<u8>>();
        let (y, uv) = (swap(y), swap(uv));
        let mut decoder = Decoder::new(gl)?;
        let mut tex = [0u32; 2];
        unsafe {
            (gl.gen_textures)(2, tex.as_mut_ptr());
            for (unit, (t, data, rows)) in [(tex[0], &y, h), (tex[1], &uv, h / 2)].into_iter().enumerate() {
                (gl.active_texture)(GL_TEXTURE0 + unit as u32);
                (gl.bind_texture)(GL_TEXTURE_2D, t);
                (gl.pixel_storei)(GL_UNPACK_ALIGNMENT, 1);
                (gl.tex_image_2d)(GL_TEXTURE_2D, 0, GL_RGBA as i32, texels(w as u32) as i32, rows as i32, 0, GL_RGBA, GL_UNSIGNED_BYTE, data.as_ptr() as *const _);
                (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, 0x2600);
                (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, 0x2600);
            }
        }
        let params = Params { width: w as u32, height: h as u32, nv21: false, full_range: false, matrix, endian: 7, argb: false, pq };
        decoder.decode_textures(gl, &params, tex[0], tex[1])?;
        let rgba = decoder.read_back(gl);
        println!("{} grey ramp, matrix {matrix}: row R G B", if pq { "PQ" } else { "SDR" });
        for row in (0..h).step_by(5) {
            let i = (row * w + 10) * 4;
            let (r, g, b) = (i32::from(rgba[i]), i32::from(rgba[i + 1]), i32::from(rgba[i + 2]));
            println!("  {row:>2}: {r:>3} {g:>3} {b:>3}");
        }
        for row in 0..h {
            let i = (row * w + 10) * 4;
            let (r, g, b) = (i32::from(rgba[i]), i32::from(rgba[i + 1]), i32::from(rgba[i + 2]));
            worst = worst.max((r - g).abs()).max((g - b).abs());
        }
    }
    println!("largest difference between two channels of a grey: {worst}");
    if worst <= 1 { println!("neutral: OK"); Ok(()) } else { Err("neutral: the grey ramp has a cast".into()) }
}

#[cfg(target_os = "linux")]
fn udmabuf(s: &Session, out: &str, args: &[String]) -> Result<(), String> {
    let (w, h) = (64usize, 36usize);
    let endian: u32 = arg(args, "--endian").and_then(|e| e.parse().ok()).unwrap_or(7);
    // format 1 names NV12 in memory; the mask reverses the pair, so the logical planes are V first
    let (y, uv) = memory_planes(w, h, vframe_gl::decode::chroma_v_first(1, endian), endian);
    let (y_fd, uv_fd) = unsafe {
        let memfd = libc::memfd_create(c"vframe-gl-test".as_ptr(), libc::MFD_ALLOW_SEALING);
        if memfd < 0 || libc::ftruncate(memfd, 8192) < 0 {
            return Err(format!("memfd: {}", std::io::Error::last_os_error()));
        }
        let map = libc::mmap(std::ptr::null_mut(), 8192, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, memfd, 0) as *mut u8;
        std::ptr::copy_nonoverlapping(y.as_ptr(), map, y.len());
        std::ptr::copy_nonoverlapping(uv.as_ptr(), map.add(4096), uv.len());
        libc::munmap(map as *mut _, 8192);
        libc::fcntl(memfd, libc::F_ADD_SEALS, libc::F_SEAL_SHRINK);
        let dev = File::options().read(true).write(true).open("/dev/udmabuf").map_err(|e| format!("/dev/udmabuf: {e}"))?;
        // struct udmabuf_create { u32 memfd; u32 flags; u64 offset; u64 size; }, _IOW('u', 0x42, ...)
        let create = |offset: u64| -> Result<OwnedFd, String> {
            let arg: [u64; 3] = [memfd as u64, offset, 4096];
            let r = libc::ioctl(dev.as_raw_fd(), 0x4018_7542, &arg);
            if r < 0 { Err(format!("UDMABUF_CREATE: {}", std::io::Error::last_os_error())) } else { Ok(OwnedFd::from_raw_fd(r)) }
        };
        let fds = (create(0)?, create(4096)?);
        libc::close(memfd);
        fds
    };
    let info = GetFrame { width: w as u32, height: h as u32, format: 1, matrix: 1, y_pitch: w as u32, uv_pitch: w as u32, y_endian: endian, uv_endian: endian, y_fd: y_fd.as_raw_fd(), uv_fd: uv_fd.as_raw_fd(), ..Default::default() };
    let frame = Frame { info, y: y_fd, uv: uv_fd };
    let mut decoder = Decoder::new(&s.gl)?;
    decoder.decode(&s.gl, s.display, &frame)?;
    let rgba = decoder.read_back(&s.gl);
    write_ppm(out, &rgba, w as u32, h as u32)?;
    check_halves("udmabuf", &rgba, w)
}

#[cfg(not(target_os = "linux"))]
fn udmabuf(_: &Session, _: &str, _: &[String]) -> Result<(), String> {
    Err("udmabuf needs Linux".into())
}

const VERTEX_EXT: &str = "#version 100\nattribute vec2 p; varying vec2 uv;\nvoid main() { uv = vec2(p.x * 0.5 + 0.5, p.y * 0.5 + 0.5); gl_Position = vec4(p, 0.0, 1.0); }\n";
const FRAGMENT_EXT: &str = "#version 100\n#extension GL_OES_EGL_image_external : require\nprecision mediump float;\nvarying vec2 uv;\nuniform samplerExternalOES t;\nvoid main() { gl_FragColor = vec4(texture2D(t, uv).rgb, 1.0); }\n";

/// The driver's own conversion of one NV12 image of both planes (no un-swap), for comparison.
fn external(s: &Session, frame: &Frame) -> Result<Vec<u8>, String> {
    let gl = &s.gl;
    let f = &frame.info;
    let fourcc = if f.format == VFD_FORMAT_NV21 { DRM_FORMAT_NV21 } else { DRM_FORMAT_NV12 };
    let attribs = vec![
        EGL_WIDTH, f.width as i32, EGL_HEIGHT, f.height as i32, EGL_LINUX_DRM_FOURCC_EXT, fourcc as i32,
        EGL_DMA_BUF_PLANE0_FD_EXT, frame.y.as_raw_fd(), EGL_DMA_BUF_PLANE0_OFFSET_EXT, f.y_offset as i32, EGL_DMA_BUF_PLANE0_PITCH_EXT, f.y_pitch as i32,
        EGL_DMA_BUF_PLANE1_FD_EXT, frame.uv.as_raw_fd(), EGL_DMA_BUF_PLANE1_OFFSET_EXT, f.uv_offset as i32, EGL_DMA_BUF_PLANE1_PITCH_EXT, f.uv_pitch as i32,
        EGL_YUV_COLOR_SPACE_HINT_EXT, match f.matrix { 0 => EGL_ITU_REC601_EXT, 2 => EGL_ITU_REC2020_EXT, _ => EGL_ITU_REC709_EXT },
        EGL_SAMPLE_RANGE_HINT_EXT, if f.range == 1 { EGL_YUV_FULL_RANGE_EXT } else { EGL_YUV_NARROW_RANGE_EXT },
        EGL_NONE,
    ];
    let image = unsafe { (gl.create_image)(s.display, std::ptr::null_mut(), EGL_LINUX_DMA_BUF_EXT, std::ptr::null_mut(), attribs.as_ptr()) };
    if image.is_null() {
        return Err(format!("eglCreateImageKHR (NV12) failed ({:#x})", unsafe { (gl.get_error)() }));
    }
    let bind = gl.image_target_texture.ok_or("glEGLImageTargetTexture2DOES is not available")?;
    let program = gl.program(VERTEX_EXT, FRAGMENT_EXT)?;
    let (w, h) = (f.width as i32, f.height as i32);
    let mut out = vec![0u8; (w * h * 4) as usize];
    unsafe {
        let (mut tex, mut fbo, mut target) = (0u32, 0u32, 0u32);
        (gl.gen_textures)(1, &mut target);
        (gl.bind_texture)(GL_TEXTURE_2D, target);
        (gl.tex_image_2d)(GL_TEXTURE_2D, 0, GL_RGBA as i32, w, h, 0, GL_RGBA, GL_UNSIGNED_BYTE, std::ptr::null());
        (gl.gen_framebuffers)(1, &mut fbo);
        (gl.bind_framebuffer)(GL_FRAMEBUFFER, fbo);
        (gl.framebuffer_texture_2d)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, target, 0);
        (gl.gen_textures)(1, &mut tex);
        (gl.active_texture)(GL_TEXTURE0);
        (gl.bind_texture)(GL_TEXTURE_EXTERNAL_OES, tex);
        bind(GL_TEXTURE_EXTERNAL_OES, image);
        decode_set_sampling(gl, GL_TEXTURE_EXTERNAL_OES);
        (gl.viewport)(0, 0, w, h);
        (gl.use_program)(program);
        (gl.uniform1i)(gl.uniform(program, "t"), 0);
        let quad: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
        (gl.bind_buffer)(GL_ARRAY_BUFFER, 0);
        (gl.vertex_attrib_pointer)(0, 2, GL_FLOAT, 0, 0, quad.as_ptr() as *const _);
        (gl.enable_vertex_attrib_array)(0);
        (gl.draw_arrays)(GL_TRIANGLE_STRIP, 0, 4);
        (gl.read_pixels)(0, 0, w, h, GL_RGBA, GL_UNSIGNED_BYTE, out.as_mut_ptr() as *mut _);
        (gl.destroy_image)(s.display, image);
    }
    Ok(out)
}

fn decode_set_sampling(gl: &Gl, target: u32) {
    vframe_gl::decode::set_sampling(gl, target);
}

fn describe(f: &GetFrame) -> String {
    format!(
        "frame {}x{} of {}x{} pts {} format {} range {} matrix {} signal {} y {}+{} pitch {} uv {}+{} pitch {} endian {}/{} block {}/{} depth {}/{}",
        f.width, f.height, f.video_width, f.video_height, f.pts, f.format, f.range, f.matrix, f.signal, f.y_size, f.y_offset, f.y_pitch,
        f.uv_size, f.uv_offset, f.uv_pitch, f.y_endian, f.uv_endian, f.y_block_mode, f.uv_block_mode, f.y_bit_depth, f.uv_bit_depth
    )
}

fn adjust(frame: &mut Frame, args: &[String]) {
    if let Some(e) = arg(args, "--endian").and_then(|e| e.parse().ok()) {
        frame.info.y_endian = e;
        frame.info.uv_endian = e;
    }
    if args.iter().any(|a| a == "--swap-uv") {
        frame.info.format = if frame.info.format == VFD_FORMAT_NV21 { 1 } else { VFD_FORMAT_NV21 };
    }
}

fn grab(s: &Session, out: &str, args: &[String]) -> Result<(), String> {
    let dev = Device::open()?;
    let mut frame = dev.get(0, 500).map_err(|e| format!("VFD_IOC_GET_FRAME: {}", std::io::Error::from_raw_os_error(e)))?;
    adjust(&mut frame, args);
    println!("{}", describe(&frame.info));
    let started = Instant::now();
    let (rgba, w, h) = if arg(args, "--mode").as_deref() == Some("external") {
        (external(s, &frame)?, frame.info.width, frame.info.height)
    } else {
        let mut decoder = Decoder::new(&s.gl)?;
        decoder.tone_map = !args.iter().any(|a| a == "--raw");
        let d = decoder.decode(&s.gl, s.display, &frame)?;
        let rgba = decoder.read_back(&s.gl);
        (rgba, d.width, d.height)
    };
    println!("import, decode and read took {:.1} ms; GL error {:#x}", started.elapsed().as_secs_f64() * 1000.0, unsafe { (s.gl.get_error_gl)() });
    write_ppm(out, &rgba, w, h)
}

fn cpu_seconds() -> f64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    u.ru_utime.tv_sec as f64 + u.ru_utime.tv_usec as f64 / 1e6 + u.ru_stime.tv_sec as f64 + u.ru_stime.tv_usec as f64 / 1e6
}

fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/statm").ok().and_then(|t| t.split_whitespace().nth(1)?.parse::<u64>().ok()).map_or(0, |p| p * 4)
}

fn soak(s: &Session, seconds: u64, args: &[String]) -> Result<(), String> {
    let dev = Device::open()?;
    let mut decoder = Decoder::new(&s.gl)?;
    let (start, cpu0) = (Instant::now(), cpu_seconds());
    let (mut frames, mut errors, mut last_pts) = (0u64, std::collections::BTreeMap::<i32, u64>::new(), 0u64);
    let (mut decode_ms, mut decode_max) = (0.0f64, 0.0f64);
    let mut next_report = Duration::from_secs(5);
    let mut darkest = 255.0f64;
    while start.elapsed() < Duration::from_secs(seconds) {
        let mut frame = match dev.get(last_pts, 200) {
            Ok(f) => f,
            Err(e) => {
                *errors.entry(e).or_default() += 1;
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
        };
        adjust(&mut frame, args);
        last_pts = frame.info.pts;
        let t0 = Instant::now();
        let decoded = decoder.decode(&s.gl, s.display, &frame);
        drop(frame);
        if let Err(e) = decoded {
            eprintln!("decode: {e}");
            *errors.entry(-1).or_default() += 1;
            continue;
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        decode_ms += ms;
        decode_max = decode_max.max(ms);
        if frames % 24 == 0 {
            let rgba = decoder.read_back(&s.gl);
            let mean = rgba.chunks(4).map(|p| f64::from(p[0]) + f64::from(p[1]) + f64::from(p[2])).sum::<f64>() / (rgba.len() / 4) as f64 / 3.0;
            darkest = darkest.min(mean);
        }
        frames += 1;
        if start.elapsed() >= next_report {
            next_report += Duration::from_secs(5);
            println!("{:>4.0}s frames {frames} errors {errors:?} rss {} kB", start.elapsed().as_secs_f64(), rss_kb());
        }
    }
    let wall = start.elapsed().as_secs_f64();
    let n = frames.max(1) as f64;
    println!("soak {wall:.1}s: {frames} frames, {:.2} per second, errors {errors:?}", frames as f64 / wall);
    println!("import and decode {:.2} ms mean, {decode_max:.2} ms max", decode_ms / n);
    println!("cpu {:.1} % of one core, rss {} kB, darkest sampled mean {darkest:.1}", (cpu_seconds() - cpu0) / wall * 100.0, rss_kb());
    Ok(())
}

fn run(args: &[String]) -> Result<(), String> {
    let command = args.first().map(String::as_str).ok_or("usage: vframe-gl-test probe|fake|udmabuf|grab|soak ...")?;
    let platform = arg(args, "--platform").unwrap_or_else(|| "default".into());
    let session = start(&platform)?;
    match command {
        "probe" => {
            probe(&session);
            Ok(())
        }
        "fake" => fake(&session, args.get(1).ok_or("fake OUT.ppm")?, args),
        "neutral" => neutral(&session, args),
        "udmabuf" => udmabuf(&session, args.get(1).ok_or("udmabuf OUT.ppm")?, args),
        "grab" => grab(&session, args.get(1).ok_or("grab OUT.ppm")?, args),
        "soak" => soak(&session, args.get(1).ok_or("soak SECONDS")?.parse().map_err(|e| format!("seconds: {e}"))?, args),
        other => Err(format!("unknown command {other}")),
    }
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("vframe-gl-test: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
