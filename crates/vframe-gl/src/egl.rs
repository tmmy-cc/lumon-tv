//! EGL and GLES2 through dlopen: only what the decode pass and the test client need.

use libloading::{Library, Symbol};
use std::ffi::{c_char, c_void, CStr, CString};

pub type Display = *mut c_void;
pub type Context = *mut c_void;
pub type Config = *mut c_void;
pub type Surface = *mut c_void;
pub type Image = *mut c_void;

pub const EGL_NONE: i32 = 0x3038;
pub const EGL_WIDTH: i32 = 0x3057;
pub const EGL_HEIGHT: i32 = 0x3056;
pub const EGL_EXTENSIONS: i32 = 0x3055;
pub const EGL_VENDOR: i32 = 0x3053;
pub const EGL_RENDERABLE_TYPE: i32 = 0x3040;
pub const EGL_SURFACE_TYPE: i32 = 0x3033;
pub const EGL_PBUFFER_BIT: i32 = 0x0001;
pub const EGL_OPENGL_ES2_BIT: i32 = 0x0004;
pub const EGL_OPENGL_ES_API: u32 = 0x30A0;
pub const EGL_CONTEXT_CLIENT_VERSION: i32 = 0x3098;
pub const EGL_LINUX_DMA_BUF_EXT: u32 = 0x3270;
pub const EGL_LINUX_DRM_FOURCC_EXT: i32 = 0x3271;
pub const EGL_DMA_BUF_PLANE0_FD_EXT: i32 = 0x3272;
pub const EGL_DMA_BUF_PLANE0_OFFSET_EXT: i32 = 0x3273;
pub const EGL_DMA_BUF_PLANE0_PITCH_EXT: i32 = 0x3274;
pub const EGL_DMA_BUF_PLANE1_FD_EXT: i32 = 0x3275;
pub const EGL_DMA_BUF_PLANE1_OFFSET_EXT: i32 = 0x3276;
pub const EGL_DMA_BUF_PLANE1_PITCH_EXT: i32 = 0x3277;
pub const EGL_YUV_COLOR_SPACE_HINT_EXT: i32 = 0x327B;
pub const EGL_SAMPLE_RANGE_HINT_EXT: i32 = 0x327C;
pub const EGL_ITU_REC601_EXT: i32 = 0x327F;
pub const EGL_ITU_REC709_EXT: i32 = 0x3280;
pub const EGL_ITU_REC2020_EXT: i32 = 0x3281;
pub const EGL_YUV_FULL_RANGE_EXT: i32 = 0x3282;
pub const EGL_YUV_NARROW_RANGE_EXT: i32 = 0x3283;
pub const EGL_PLATFORM_GBM_KHR: u32 = 0x31D7;
pub const EGL_PLATFORM_SURFACELESS_MESA: u32 = 0x31DD;

pub const GL_TEXTURE_2D: u32 = 0x0DE1;
pub const GL_TEXTURE_EXTERNAL_OES: u32 = 0x8D65;
pub const GL_TEXTURE0: u32 = 0x84C0;
pub const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
pub const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
pub const GL_TEXTURE_WRAP_S: u32 = 0x2802;
pub const GL_TEXTURE_WRAP_T: u32 = 0x2803;
pub const GL_LINEAR: i32 = 0x2601;
pub const GL_CLAMP_TO_EDGE: i32 = 0x812F;
pub const GL_FRAMEBUFFER: u32 = 0x8D40;
pub const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
pub const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
pub const GL_RGBA: u32 = 0x1908;
pub const GL_RED: u32 = 0x1903;
pub const GL_UNSIGNED_BYTE: u32 = 0x1401;
pub const GL_TRIANGLE_STRIP: u32 = 5;
pub const GL_VERTEX_SHADER: u32 = 0x8B31;
pub const GL_FRAGMENT_SHADER: u32 = 0x8B30;
pub const GL_COMPILE_STATUS: u32 = 0x8B81;
pub const GL_LINK_STATUS: u32 = 0x8B82;
pub const GL_VENDOR: u32 = 0x1F00;
pub const GL_RENDERER: u32 = 0x1F01;
pub const GL_VERSION: u32 = 0x1F02;
pub const GL_EXTENSIONS: u32 = 0x1F03;
pub const GL_UNPACK_ALIGNMENT: u32 = 0x0CF5;
pub const GL_RG: u32 = 0x8227;
pub const GL_ARRAY_BUFFER: u32 = 0x8892;
pub const GL_STATIC_DRAW: u32 = 0x88E4;
pub const GL_FRAMEBUFFER_BINDING: u32 = 0x8CA6;
pub const GL_VIEWPORT: u32 = 0x0BA2;
pub const GL_CURRENT_PROGRAM: u32 = 0x8B8D;
pub const GL_ACTIVE_TEXTURE: u32 = 0x84E0;
pub const GL_TEXTURE_BINDING_2D: u32 = 0x8069;
pub const GL_ARRAY_BUFFER_BINDING: u32 = 0x8894;
pub const GL_VERTEX_ATTRIB_ARRAY_ENABLED: u32 = 0x8622;
pub const GL_BLEND: u32 = 0x0BE2;
pub const GL_SCISSOR_TEST: u32 = 0x0C11;
pub const GL_DEPTH_TEST: u32 = 0x0B71;
pub const GL_STENCIL_TEST: u32 = 0x0B90;
pub const GL_CULL_FACE: u32 = 0x0B44;
pub const GL_DITHER: u32 = 0x0BD0;
pub const EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT: i32 = 0x3443;
pub const EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT: i32 = 0x3444;
pub const GL_FLOAT: u32 = 0x1406;

macro_rules! api {
    ($lib:expr, $name:literal, $ty:ty) => {{
        let s: Symbol<$ty> = unsafe { $lib.get(concat!($name, "\0").as_bytes()) }.map_err(|e| format!("{}: {e}", $name))?;
        *s
    }};
}

pub struct Gl {
    _egl: Library,
    _gles: Library,
    pub get_display: unsafe extern "C" fn(*mut c_void) -> Display,
    pub initialize: unsafe extern "C" fn(Display, *mut i32, *mut i32) -> u32,
    pub query_string: unsafe extern "C" fn(Display, i32) -> *const c_char,
    pub bind_api: unsafe extern "C" fn(u32) -> u32,
    pub choose_config: unsafe extern "C" fn(Display, *const i32, *mut Config, i32, *mut i32) -> u32,
    pub create_context: unsafe extern "C" fn(Display, Config, Context, *const i32) -> Context,
    pub create_pbuffer: unsafe extern "C" fn(Display, Config, *const i32) -> Surface,
    pub make_current: unsafe extern "C" fn(Display, Surface, Surface, Context) -> u32,
    pub get_error: unsafe extern "C" fn() -> i32,
    pub create_image: unsafe extern "C" fn(Display, Context, u32, *mut c_void, *const i32) -> Image,
    pub destroy_image: unsafe extern "C" fn(Display, Image) -> u32,
    pub get_platform_display: Option<unsafe extern "C" fn(u32, *mut c_void, *const i32) -> Display>,
    pub image_target_texture: Option<unsafe extern "C" fn(u32, Image)>,
    pub gen_textures: unsafe extern "C" fn(i32, *mut u32),
    pub delete_textures: unsafe extern "C" fn(i32, *const u32),
    pub bind_texture: unsafe extern "C" fn(u32, u32),
    pub active_texture: unsafe extern "C" fn(u32),
    pub tex_parameteri: unsafe extern "C" fn(u32, u32, i32),
    pub tex_image_2d: unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void),
    pub pixel_storei: unsafe extern "C" fn(u32, i32),
    pub gen_framebuffers: unsafe extern "C" fn(i32, *mut u32),
    pub bind_framebuffer: unsafe extern "C" fn(u32, u32),
    pub framebuffer_texture_2d: unsafe extern "C" fn(u32, u32, u32, u32, i32),
    pub check_framebuffer_status: unsafe extern "C" fn(u32) -> u32,
    pub create_shader: unsafe extern "C" fn(u32) -> u32,
    pub shader_source: unsafe extern "C" fn(u32, i32, *const *const c_char, *const i32),
    pub compile_shader: unsafe extern "C" fn(u32),
    pub get_shaderiv: unsafe extern "C" fn(u32, u32, *mut i32),
    pub get_shader_info_log: unsafe extern "C" fn(u32, i32, *mut i32, *mut c_char),
    pub create_program: unsafe extern "C" fn() -> u32,
    pub attach_shader: unsafe extern "C" fn(u32, u32),
    pub link_program: unsafe extern "C" fn(u32),
    pub get_programiv: unsafe extern "C" fn(u32, u32, *mut i32),
    pub get_program_info_log: unsafe extern "C" fn(u32, i32, *mut i32, *mut c_char),
    pub use_program: unsafe extern "C" fn(u32),
    pub get_uniform_location: unsafe extern "C" fn(u32, *const c_char) -> i32,
    pub uniform1i: unsafe extern "C" fn(i32, i32),
    pub uniform1f: unsafe extern "C" fn(i32, f32),
    pub uniform4f: unsafe extern "C" fn(i32, f32, f32, f32, f32),
    pub viewport: unsafe extern "C" fn(i32, i32, i32, i32),
    pub draw_arrays: unsafe extern "C" fn(u32, i32, i32),
    pub finish: unsafe extern "C" fn(),
    pub get_error_gl: unsafe extern "C" fn() -> u32,
    pub read_pixels: unsafe extern "C" fn(i32, i32, i32, i32, u32, u32, *mut c_void),
    pub get_string: unsafe extern "C" fn(u32) -> *const u8,
    pub get_integerv: unsafe extern "C" fn(u32, *mut i32),
    pub get_vertex_attribiv: unsafe extern "C" fn(u32, u32, *mut i32),
    pub is_enabled: unsafe extern "C" fn(u32) -> u8,
    pub enable: unsafe extern "C" fn(u32),
    pub disable: unsafe extern "C" fn(u32),
    pub bind_buffer: unsafe extern "C" fn(u32, u32),
    pub gen_buffers: unsafe extern "C" fn(i32, *mut u32),
    pub buffer_data: unsafe extern "C" fn(u32, isize, *const c_void, u32),
    pub delete_buffers: unsafe extern "C" fn(i32, *const u32),
    pub delete_framebuffers: unsafe extern "C" fn(i32, *const u32),
    pub delete_program: unsafe extern "C" fn(u32),
    pub disable_vertex_attrib_array: unsafe extern "C" fn(u32),
    pub bind_attrib_location: unsafe extern "C" fn(u32, u32, *const c_char),
    pub vertex_attrib_pointer: unsafe extern "C" fn(u32, i32, u32, u8, i32, *const c_void),
    pub enable_vertex_attrib_array: unsafe extern "C" fn(u32),
}

fn text(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}

impl Gl {
    pub fn load() -> Result<Gl, String> {
        let egl = open(&["libEGL.so.1", "libEGL.so"])?;
        let gles = open(&["libGLESv2.so.2", "libGLESv2.so"])?;
        let get_proc_address = api!(egl, "eglGetProcAddress", unsafe extern "C" fn(*const c_char) -> *mut c_void);
        let ext = |name: &str| {
            let c = CString::new(name).unwrap();
            unsafe { get_proc_address(c.as_ptr()) }
        };
        let platform = ext("eglGetPlatformDisplayEXT");
        let target = ext("glEGLImageTargetTexture2DOES");
        Ok(Gl {
            get_display: api!(egl, "eglGetDisplay", unsafe extern "C" fn(*mut c_void) -> Display),
            initialize: api!(egl, "eglInitialize", unsafe extern "C" fn(Display, *mut i32, *mut i32) -> u32),
            query_string: api!(egl, "eglQueryString", unsafe extern "C" fn(Display, i32) -> *const c_char),
            bind_api: api!(egl, "eglBindAPI", unsafe extern "C" fn(u32) -> u32),
            choose_config: api!(egl, "eglChooseConfig", unsafe extern "C" fn(Display, *const i32, *mut Config, i32, *mut i32) -> u32),
            create_context: api!(egl, "eglCreateContext", unsafe extern "C" fn(Display, Config, Context, *const i32) -> Context),
            create_pbuffer: api!(egl, "eglCreatePbufferSurface", unsafe extern "C" fn(Display, Config, *const i32) -> Surface),
            make_current: api!(egl, "eglMakeCurrent", unsafe extern "C" fn(Display, Surface, Surface, Context) -> u32),
            get_error: api!(egl, "eglGetError", unsafe extern "C" fn() -> i32),
            create_image: {
                let p = ext("eglCreateImageKHR");
                if p.is_null() {
                    return Err("eglCreateImageKHR is not available".into());
                }
                unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Display, Context, u32, *mut c_void, *const i32) -> Image>(p) }
            },
            destroy_image: {
                let p = ext("eglDestroyImageKHR");
                if p.is_null() {
                    return Err("eglDestroyImageKHR is not available".into());
                }
                unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Display, Image) -> u32>(p) }
            },
            get_platform_display: (!platform.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn(u32, *mut c_void, *const i32) -> Display>(platform) }),
            image_target_texture: (!target.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn(u32, Image)>(target) }),
            gen_textures: api!(gles, "glGenTextures", unsafe extern "C" fn(i32, *mut u32)),
            delete_textures: api!(gles, "glDeleteTextures", unsafe extern "C" fn(i32, *const u32)),
            bind_texture: api!(gles, "glBindTexture", unsafe extern "C" fn(u32, u32)),
            active_texture: api!(gles, "glActiveTexture", unsafe extern "C" fn(u32)),
            tex_parameteri: api!(gles, "glTexParameteri", unsafe extern "C" fn(u32, u32, i32)),
            tex_image_2d: api!(gles, "glTexImage2D", unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void)),
            pixel_storei: api!(gles, "glPixelStorei", unsafe extern "C" fn(u32, i32)),
            gen_framebuffers: api!(gles, "glGenFramebuffers", unsafe extern "C" fn(i32, *mut u32)),
            bind_framebuffer: api!(gles, "glBindFramebuffer", unsafe extern "C" fn(u32, u32)),
            framebuffer_texture_2d: api!(gles, "glFramebufferTexture2D", unsafe extern "C" fn(u32, u32, u32, u32, i32)),
            check_framebuffer_status: api!(gles, "glCheckFramebufferStatus", unsafe extern "C" fn(u32) -> u32),
            create_shader: api!(gles, "glCreateShader", unsafe extern "C" fn(u32) -> u32),
            shader_source: api!(gles, "glShaderSource", unsafe extern "C" fn(u32, i32, *const *const c_char, *const i32)),
            compile_shader: api!(gles, "glCompileShader", unsafe extern "C" fn(u32)),
            get_shaderiv: api!(gles, "glGetShaderiv", unsafe extern "C" fn(u32, u32, *mut i32)),
            get_shader_info_log: api!(gles, "glGetShaderInfoLog", unsafe extern "C" fn(u32, i32, *mut i32, *mut c_char)),
            create_program: api!(gles, "glCreateProgram", unsafe extern "C" fn() -> u32),
            attach_shader: api!(gles, "glAttachShader", unsafe extern "C" fn(u32, u32)),
            link_program: api!(gles, "glLinkProgram", unsafe extern "C" fn(u32)),
            get_programiv: api!(gles, "glGetProgramiv", unsafe extern "C" fn(u32, u32, *mut i32)),
            get_program_info_log: api!(gles, "glGetProgramInfoLog", unsafe extern "C" fn(u32, i32, *mut i32, *mut c_char)),
            use_program: api!(gles, "glUseProgram", unsafe extern "C" fn(u32)),
            get_uniform_location: api!(gles, "glGetUniformLocation", unsafe extern "C" fn(u32, *const c_char) -> i32),
            uniform1i: api!(gles, "glUniform1i", unsafe extern "C" fn(i32, i32)),
            uniform1f: api!(gles, "glUniform1f", unsafe extern "C" fn(i32, f32)),
            uniform4f: api!(gles, "glUniform4f", unsafe extern "C" fn(i32, f32, f32, f32, f32)),
            viewport: api!(gles, "glViewport", unsafe extern "C" fn(i32, i32, i32, i32)),
            draw_arrays: api!(gles, "glDrawArrays", unsafe extern "C" fn(u32, i32, i32)),
            finish: api!(gles, "glFinish", unsafe extern "C" fn()),
            get_error_gl: api!(gles, "glGetError", unsafe extern "C" fn() -> u32),
            read_pixels: api!(gles, "glReadPixels", unsafe extern "C" fn(i32, i32, i32, i32, u32, u32, *mut c_void)),
            get_string: api!(gles, "glGetString", unsafe extern "C" fn(u32) -> *const u8),
            get_integerv: api!(gles, "glGetIntegerv", unsafe extern "C" fn(u32, *mut i32)),
            get_vertex_attribiv: api!(gles, "glGetVertexAttribiv", unsafe extern "C" fn(u32, u32, *mut i32)),
            is_enabled: api!(gles, "glIsEnabled", unsafe extern "C" fn(u32) -> u8),
            enable: api!(gles, "glEnable", unsafe extern "C" fn(u32)),
            disable: api!(gles, "glDisable", unsafe extern "C" fn(u32)),
            bind_buffer: api!(gles, "glBindBuffer", unsafe extern "C" fn(u32, u32)),
            gen_buffers: api!(gles, "glGenBuffers", unsafe extern "C" fn(i32, *mut u32)),
            buffer_data: api!(gles, "glBufferData", unsafe extern "C" fn(u32, isize, *const c_void, u32)),
            delete_buffers: api!(gles, "glDeleteBuffers", unsafe extern "C" fn(i32, *const u32)),
            delete_framebuffers: api!(gles, "glDeleteFramebuffers", unsafe extern "C" fn(i32, *const u32)),
            delete_program: api!(gles, "glDeleteProgram", unsafe extern "C" fn(u32)),
            disable_vertex_attrib_array: api!(gles, "glDisableVertexAttribArray", unsafe extern "C" fn(u32)),
            bind_attrib_location: api!(gles, "glBindAttribLocation", unsafe extern "C" fn(u32, u32, *const c_char)),
            vertex_attrib_pointer: api!(gles, "glVertexAttribPointer", unsafe extern "C" fn(u32, i32, u32, u8, i32, *const c_void)),
            enable_vertex_attrib_array: api!(gles, "glEnableVertexAttribArray", unsafe extern "C" fn(u32)),
            _egl: egl,
            _gles: gles,
        })
    }

    pub fn egl_string(&self, display: Display, name: i32) -> String {
        text(unsafe { (self.query_string)(display, name) })
    }

    pub fn gl_string(&self, name: u32) -> String {
        let p = unsafe { (self.get_string)(name) };
        text(p as *const c_char)
    }

    /// A display of the platform named: "default", "surfaceless" or "gbm:/dev/dri/renderD128".
    pub fn display(&self, platform: &str) -> Result<Display, String> {
        let d = if let Some(path) = platform.strip_prefix("gbm:") {
            let gbm = open(&["libgbm.so.1", "libgbm.so"])?;
            let create = api!(gbm, "gbm_create_device", unsafe extern "C" fn(i32) -> *mut c_void);
            let fd = std::fs::OpenOptions::new().read(true).write(true).open(path).map_err(|e| format!("{path}: {e}"))?;
            let device = unsafe { create(std::os::fd::IntoRawFd::into_raw_fd(fd)) };
            if device.is_null() {
                return Err("gbm_create_device failed".into());
            }
            std::mem::forget(gbm);
            let f = self.get_platform_display.ok_or("eglGetPlatformDisplayEXT is not available")?;
            unsafe { f(EGL_PLATFORM_GBM_KHR, device, std::ptr::null()) }
        } else if platform == "surfaceless" {
            let f = self.get_platform_display.ok_or("eglGetPlatformDisplayEXT is not available")?;
            unsafe { f(EGL_PLATFORM_SURFACELESS_MESA, std::ptr::null_mut(), std::ptr::null()) }
        } else {
            unsafe { (self.get_display)(std::ptr::null_mut()) }
        };
        if d.is_null() {
            return Err(format!("no EGL display for {platform} (error {:#x})", unsafe { (self.get_error)() }));
        }
        Ok(d)
    }

    /// Initializes the display and makes an ES 2 context current on a 16x16 pbuffer.
    pub fn context(&self, display: Display) -> Result<Context, String> {
        let (mut major, mut minor) = (0, 0);
        if unsafe { (self.initialize)(display, &mut major, &mut minor) } == 0 {
            return Err(format!("eglInitialize failed ({:#x})", unsafe { (self.get_error)() }));
        }
        unsafe { (self.bind_api)(EGL_OPENGL_ES_API) };
        // a pbuffer when the platform has them, else the surfaceless context (EGL_KHR_surfaceless_context)
        let mut last = String::new();
        for pbuffer in [true, false] {
            let attribs: Vec<i32> = if pbuffer {
                vec![EGL_SURFACE_TYPE, EGL_PBUFFER_BIT, EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT, EGL_NONE]
            } else {
                vec![EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT, EGL_NONE]
            };
            let mut config: Config = std::ptr::null_mut();
            let mut n = 0;
            if unsafe { (self.choose_config)(display, attribs.as_ptr(), &mut config, 1, &mut n) } == 0 || n == 0 {
                last = format!("no EGL config (pbuffer {pbuffer}, error {:#x})", unsafe { (self.get_error)() });
                continue;
            }
            let ctx_attribs = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
            let context = unsafe { (self.create_context)(display, config, std::ptr::null_mut(), ctx_attribs.as_ptr()) };
            if context.is_null() {
                last = format!("eglCreateContext failed ({:#x})", unsafe { (self.get_error)() });
                continue;
            }
            let surface = if pbuffer {
                let pb = [EGL_WIDTH, 16, EGL_HEIGHT, 16, EGL_NONE];
                unsafe { (self.create_pbuffer)(display, config, pb.as_ptr()) }
            } else {
                std::ptr::null_mut()
            };
            if pbuffer && surface.is_null() {
                last = format!("eglCreatePbufferSurface failed ({:#x})", unsafe { (self.get_error)() });
                continue;
            }
            if unsafe { (self.make_current)(display, surface, surface, context) } != 0 {
                return Ok(context);
            }
            last = format!("eglMakeCurrent failed (pbuffer {pbuffer}, error {:#x})", unsafe { (self.get_error)() });
        }
        Err(last)
    }

    pub fn compile(&self, kind: u32, source: &str) -> Result<u32, String> {
        unsafe {
            let shader = (self.create_shader)(kind);
            let c = CString::new(source).unwrap();
            let ptr = c.as_ptr();
            (self.shader_source)(shader, 1, &ptr, std::ptr::null());
            (self.compile_shader)(shader);
            let mut ok = 0;
            (self.get_shaderiv)(shader, GL_COMPILE_STATUS, &mut ok);
            if ok == 0 {
                let mut log = vec![0u8; 2048];
                (self.get_shader_info_log)(shader, 2048, std::ptr::null_mut(), log.as_mut_ptr() as *mut c_char);
                return Err(format!("shader: {}", text(log.as_ptr() as *const c_char)));
            }
            Ok(shader)
        }
    }

    pub fn program(&self, vertex: &str, fragment: &str) -> Result<u32, String> {
        let (v, f) = (self.compile(GL_VERTEX_SHADER, vertex)?, self.compile(GL_FRAGMENT_SHADER, fragment)?);
        unsafe {
            let p = (self.create_program)();
            (self.attach_shader)(p, v);
            (self.attach_shader)(p, f);
            (self.bind_attrib_location)(p, 0, c"p".as_ptr());
            (self.link_program)(p);
            let mut ok = 0;
            (self.get_programiv)(p, GL_LINK_STATUS, &mut ok);
            if ok == 0 {
                let mut log = vec![0u8; 2048];
                (self.get_program_info_log)(p, 2048, std::ptr::null_mut(), log.as_mut_ptr() as *mut c_char);
                return Err(format!("link: {}", text(log.as_ptr() as *const c_char)));
            }
            Ok(p)
        }
    }

    pub fn uniform(&self, program: u32, name: &str) -> i32 {
        let c = CString::new(name).unwrap();
        unsafe { (self.get_uniform_location)(program, c.as_ptr()) }
    }
}

fn open(names: &[&str]) -> Result<Library, String> {
    let mut last = String::new();
    for n in names {
        match unsafe { Library::new(n) } {
            Ok(l) => return Ok(l),
            Err(e) => last = format!("{n}: {e}"),
        }
    }
    Err(last)
}
