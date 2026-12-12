//! vframe-gl-test: tests /dev/vframe_dmabuf with the GPU of the box.
//!
//!   vframe-gl-test probe  [--platform P]                        EGL and GL strings, the extensions that matter
//!   vframe-gl-test fake   OUT.ppm [--platform P]                renders synthetic planes through the same shader
//!   vframe-gl-test udmabuf OUT.ppm [--platform P] [--mode M]    the same planes through real dma-bufs made with /dev/udmabuf
//!   vframe-gl-test grab   OUT.ppm [--platform P] [--mode M]     imports the frame on the video layer, renders it, writes it
//!   vframe-gl-test soak   SECONDS [--platform P] [--mode M]     imports and renders every new frame and reports the costs
//!
//! P is `default`, `surfaceless` or `gbm:/dev/dri/renderD128`; M is `planes` (R8 and GR88 images, our own matrix) or
//! `external` (one NV12 image, samplerExternalOES). The picture is read back only to write the file.

mod egl;
mod frame;
mod render;

use egl::*;
use frame::*;
use render::{nv12_attribs, plane_attribs};
use render::*;
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd};
use std::time::{Duration, Instant};

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn write_ppm(path: &str, rgba: &[u8], w: i32, h: i32) -> Result<(), String> {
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
        ("GL_OES_EGL_image_external_essl3", &gl_ext),
        ("GL_EXT_texture_rg", &gl_ext),
    ] {
        println!("{:<42} {}", name, if haystack.split_whitespace().any(|e| e == name) { "yes" } else { "no" });
    }
}

/// Synthetic NV12 planes: a luma ramp and chroma that is blue on the left half and red on the right.
fn fake_planes(w: usize, h: usize) -> (Vec<u8>, Vec<u8>) {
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
            uv[row * w + col * 2] = u;
            uv[row * w + col * 2 + 1] = v;
        }
    }
    (y, uv)
}

fn fake(s: &Session, out: &str) -> Result<(), String> {
    let gl = &s.gl;
    let (w, h) = (64usize, 36usize);
    let (y, uv) = fake_planes(w, h);
    let renderer = Renderer::new(gl, Mode::Planes)?;
    let target = Target::new(gl, 64, 36)?;
    unsafe {
        let mut tex = [0u32; 2];
        (gl.gen_textures)(2, tex.as_mut_ptr());
        (gl.pixel_storei)(GL_UNPACK_ALIGNMENT, 1);
        (gl.active_texture)(GL_TEXTURE0);
        (gl.bind_texture)(GL_TEXTURE_2D, tex[0]);
        (gl.tex_image_2d)(GL_TEXTURE_2D, 0, GL_RED as i32, w as i32, h as i32, 0, GL_RED, GL_UNSIGNED_BYTE, y.as_ptr() as *const _);
        set_sampling(gl, GL_TEXTURE_2D);
        (gl.active_texture)(GL_TEXTURE0 + 1);
        (gl.bind_texture)(GL_TEXTURE_2D, tex[1]);
        (gl.tex_image_2d)(GL_TEXTURE_2D, 0, GL_RG as i32, (w / 2) as i32, (h / 2) as i32, 0, GL_RG, GL_UNSIGNED_BYTE, uv.as_ptr() as *const _);
        set_sampling(gl, GL_TEXTURE_2D);
    }
    renderer.draw(gl, &target, 1, false, false);
    let rgba = target.read(gl);
    write_ppm(out, &rgba, target.width, target.height)?;
    // the left half is blue-ish, the right half red-ish, brighter towards the bottom of the picture (the last rows)
    let px = |x: usize, row: usize| &rgba[(row * 64 + x) * 4..(row * 64 + x) * 4 + 3];
    let (left, right) = (px(8, 20), px(56, 20));
    println!("fake: left {left:?} right {right:?}");
    if left[2] > left[0] && right[0] > right[2] {
        println!("fake: OK");
        Ok(())
    } else {
        Err("fake: the colours of the halves are wrong".into())
    }
}

/// The synthetic planes in two dma-bufs of /dev/udmabuf, imported and rendered like a frame of the kernel module.
#[cfg(target_os = "linux")]
fn udmabuf(s: &Session, out: &str, mode: Mode) -> Result<(), String> {
    let (w, h) = (64usize, 36usize);
    let (y, uv) = fake_planes(w, h);
    unsafe {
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
        let create = |offset: u64| -> Result<i32, String> {
            let arg: [u64; 3] = [memfd as u64, offset, 4096];
            let r = libc::ioctl(dev.as_raw_fd(), 0x4018_7542, &arg);
            if r < 0 { Err(format!("UDMABUF_CREATE: {}", std::io::Error::last_os_error())) } else { Ok(r) }
        };
        let (y_fd, uv_fd) = (create(0)?, create(4096)?);
        libc::close(memfd);
        let f = GetFrame { width: w as u32, height: h as u32, format: 1, matrix: 1, y_fd, y_pitch: w as u32, uv_fd, uv_pitch: w as u32, ..Default::default() };
        let renderer = Renderer::new(&s.gl, mode)?;
        let target = Target::new(&s.gl, w as i32, h as i32)?;
        let imported = import(s, &f, mode);
        close_planes(&f);
        let imported = imported?;
        renderer.draw(&s.gl, &target, f.matrix, false, false);
        let rgba = target.read(&s.gl);
        release(s, imported);
        write_ppm(out, &rgba, target.width, target.height)?;
        let px = |x: usize, row: usize| &rgba[(row * w + x) * 4..(row * w + x) * 4 + 3];
        let (left, right) = (px(8, 20), px(56, 20));
        println!("udmabuf {mode:?}: left {left:?} right {right:?}");
        if left[2] > left[0] && right[0] > right[2] { println!("udmabuf {mode:?}: OK"); Ok(()) } else { Err("the colours of the halves are wrong".into()) }
    }
}

#[cfg(not(target_os = "linux"))]
fn udmabuf(_: &Session, _: &str, _: Mode) -> Result<(), String> {
    Err("udmabuf needs Linux".into())
}

struct Imported {
    images: Vec<Image>,
    textures: Vec<u32>,
}

fn import(s: &Session, f: &GetFrame, mode: Mode) -> Result<Imported, String> {
    let gl = &s.gl;
    let bind = gl.image_target_texture.ok_or("glEGLImageTargetTexture2DOES is not available")?;
    let make = |attribs: &[i32]| -> Result<Image, String> {
        let image = unsafe { (gl.create_image)(s.display, std::ptr::null_mut(), EGL_LINUX_DMA_BUF_EXT, std::ptr::null_mut(), attribs.as_ptr()) };
        if image.is_null() {
            Err(format!("eglCreateImageKHR failed ({:#x})", unsafe { (gl.get_error)() }))
        } else {
            Ok(image)
        }
    };
    let mut imported = Imported { images: vec![], textures: vec![] };
    let result = (|| -> Result<(), String> {
        match mode {
            Mode::Planes => {
                let y = make(&plane_attribs(f.width, f.height, DRM_FORMAT_R8, f.y_fd, f.y_offset, f.y_pitch))?;
                imported.images.push(y);
                let uv = make(&plane_attribs(f.width / 2, f.height / 2, DRM_FORMAT_GR88, f.uv_fd, f.uv_offset, f.uv_pitch))?;
                imported.images.push(uv);
                let mut tex = [0u32; 2];
                unsafe { (gl.gen_textures)(2, tex.as_mut_ptr()) };
                imported.textures.extend(tex);
                for (unit, (t, image)) in tex.iter().zip(&imported.images).enumerate() {
                    unsafe {
                        (gl.active_texture)(GL_TEXTURE0 + unit as u32);
                        (gl.bind_texture)(GL_TEXTURE_2D, *t);
                        bind(GL_TEXTURE_2D, *image);
                    }
                    set_sampling(gl, GL_TEXTURE_2D);
                }
            }
            Mode::External => {
                let image = make(&nv12_attribs(f))?;
                imported.images.push(image);
                let mut t = 0u32;
                unsafe {
                    (gl.gen_textures)(1, &mut t);
                    (gl.active_texture)(GL_TEXTURE0);
                    (gl.bind_texture)(GL_TEXTURE_EXTERNAL_OES, t);
                    bind(GL_TEXTURE_EXTERNAL_OES, image);
                }
                imported.textures.push(t);
                set_sampling(gl, GL_TEXTURE_EXTERNAL_OES);
            }
        }
        Ok(())
    })();
    if let Err(e) = result {
        release(s, imported);
        return Err(e);
    }
    Ok(imported)
}

fn release(s: &Session, imported: Imported) {
    unsafe {
        for image in imported.images {
            (s.gl.destroy_image)(s.display, image);
        }
        if !imported.textures.is_empty() {
            (s.gl.delete_textures)(imported.textures.len() as i32, imported.textures.as_ptr());
        }
    }
}

struct Device(File);

impl Device {
    fn open() -> Result<Device, String> {
        File::options().read(true).write(true).open("/dev/vframe_dmabuf").map(Device).map_err(|e| format!("/dev/vframe_dmabuf: {e}"))
    }

    /// Waits up to `timeout_ms` for a frame other than `last_pts`. The file descriptors of the result are owned by the caller.
    fn get(&self, last_pts: u64, timeout_ms: u32) -> Result<GetFrame, i32> {
        let mut f = GetFrame { size: std::mem::size_of::<GetFrame>() as u32, timeout_ms, last_pts, ..Default::default() };
        let r = unsafe { libc::ioctl(self.0.as_raw_fd(), VFD_IOC_GET_FRAME, &mut f) };
        if r < 0 { Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)) } else { Ok(f) }
    }
}

fn close_planes(f: &GetFrame) {
    // dropping a File closes the descriptor
    drop(unsafe { File::from_raw_fd(f.y_fd) });
    drop(unsafe { File::from_raw_fd(f.uv_fd) });
}

fn mode_of(args: &[String]) -> Result<Mode, String> {
    match arg(args, "--mode").as_deref() {
        None | Some("planes") => Ok(Mode::Planes),
        Some("external") => Ok(Mode::External),
        Some(m) => Err(format!("unknown mode {m}")),
    }
}

fn grab(s: &Session, out: &str, mode: Mode) -> Result<(), String> {
    let dev = Device::open()?;
    let f = dev.get(0, 500).map_err(|e| format!("VFD_IOC_GET_FRAME: {}", std::io::Error::from_raw_os_error(e)))?;
    println!("frame {}x{} of {}x{} pts {} format {} range {} matrix {} signal {} y {}+{} pitch {} uv {}+{} pitch {}",
        f.width, f.height, f.video_width, f.video_height, f.pts, f.format, f.range, f.matrix, f.signal, f.y_size, f.y_offset, f.y_pitch, f.uv_size, f.uv_offset, f.uv_pitch);
    let renderer = Renderer::new(&s.gl, mode)?;
    let target = Target::new(&s.gl, f.width as i32, f.height as i32)?;
    let started = Instant::now();
    let imported = import(s, &f, mode);
    close_planes(&f);
    let imported = imported?;
    renderer.draw(&s.gl, &target, f.matrix, f.range == 1, f.format == VFD_FORMAT_NV21);
    let rgba = target.read(&s.gl);
    println!("import, draw and read took {:.1} ms; GL error {:#x}", started.elapsed().as_secs_f64() * 1000.0, unsafe { (s.gl.get_error_gl)() });
    release(s, imported);
    write_ppm(out, &rgba, target.width, target.height)
}

fn cpu_seconds() -> f64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    u.ru_utime.tv_sec as f64 + u.ru_utime.tv_usec as f64 / 1e6 + u.ru_stime.tv_sec as f64 + u.ru_stime.tv_usec as f64 / 1e6
}

fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/statm").ok().and_then(|t| t.split_whitespace().nth(1)?.parse::<u64>().ok()).map_or(0, |p| p * 4)
}

fn soak(s: &Session, seconds: u64, mode: Mode) -> Result<(), String> {
    let dev = Device::open()?;
    let renderer = Renderer::new(&s.gl, mode)?;
    let target = Target::new(&s.gl, 480, 270)?;
    let (start, cpu0) = (Instant::now(), cpu_seconds());
    let (mut frames, mut errors, mut last_pts) = (0u64, std::collections::BTreeMap::<i32, u64>::new(), 0u64);
    let (mut import_ms, mut import_max, mut draw_ms, mut draw_max) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let mut next_report = Duration::from_secs(5);
    let mut mean_luma_min = 255.0f64;
    while start.elapsed() < Duration::from_secs(seconds) {
        let f = match dev.get(last_pts, 200) {
            Ok(f) => f,
            Err(e) => {
                *errors.entry(e).or_default() += 1;
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
        };
        last_pts = f.pts;
        let t0 = Instant::now();
        let imported = import(s, &f, mode);
        close_planes(&f);
        let imported = match imported {
            Ok(i) => i,
            Err(e) => {
                eprintln!("import: {e}");
                *errors.entry(-1).or_default() += 1;
                continue;
            }
        };
        let t1 = Instant::now();
        renderer.draw(&s.gl, &target, f.matrix, f.range == 1, f.format == VFD_FORMAT_NV21);
        unsafe { (s.gl.finish)() };
        let t2 = Instant::now();
        if frames % 24 == 0 {
            let rgba = target.read(&s.gl);
            let mean = rgba.chunks(4).map(|p| f64::from(p[0]) + f64::from(p[1]) + f64::from(p[2])).sum::<f64>() / (rgba.len() / 4) as f64 / 3.0;
            mean_luma_min = mean_luma_min.min(mean);
        }
        release(s, imported);
        let (a, b) = ((t1 - t0).as_secs_f64() * 1000.0, (t2 - t1).as_secs_f64() * 1000.0);
        import_ms += a;
        draw_ms += b;
        import_max = import_max.max(a);
        draw_max = draw_max.max(b);
        frames += 1;
        if start.elapsed() >= next_report {
            next_report += Duration::from_secs(5);
            println!("{:>4.0}s frames {frames} errors {errors:?} rss {} kB", start.elapsed().as_secs_f64(), rss_kb());
        }
    }
    let wall = start.elapsed().as_secs_f64();
    let n = frames.max(1) as f64;
    println!("soak {wall:.1}s: {frames} frames, {:.2} per second, errors {errors:?}", frames as f64 / wall);
    println!("import {:.2} ms mean, {:.2} ms max; draw and finish {:.2} ms mean, {:.2} ms max", import_ms / n, import_max, draw_ms / n, draw_max);
    println!("cpu {:.1} % of one core, rss {} kB, darkest sampled mean {mean_luma_min:.1}", (cpu_seconds() - cpu0) / wall * 100.0, rss_kb());
    Ok(())
}

fn run(args: &[String]) -> Result<(), String> {
    let command = args.first().map(String::as_str).ok_or("usage: vframe-gl-test probe|fake|grab|soak ...")?;
    let platform = arg(args, "--platform").unwrap_or_else(|| "default".into());
    let session = start(&platform)?;
    match command {
        "probe" => {
            probe(&session);
            Ok(())
        }
        "fake" => fake(&session, args.get(1).ok_or("fake OUT.ppm")?),
        "udmabuf" => udmabuf(&session, args.get(1).ok_or("udmabuf OUT.ppm")?, mode_of(args)?),
        "grab" => grab(&session, args.get(1).ok_or("grab OUT.ppm")?, mode_of(args)?),
        "soak" => soak(&session, args.get(1).ok_or("soak SECONDS")?.parse().map_err(|e| format!("seconds: {e}"))?, mode_of(args)?),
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
