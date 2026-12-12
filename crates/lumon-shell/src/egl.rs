//! EGL, GBM and OpenGL ES 3 loaded at run time (the box's Mali library provides all three entry point sets). The context has
//! no window surface: the shell renders into textures that are backed by dma-bufs, see `compose.rs`.

use libloading::os::unix::{Library, RTLD_NOW};
use std::ffi::{c_char, c_int, c_void, CStr, CString};

pub type Ptr = *mut c_void;
pub type Result<T> = std::result::Result<T, String>;
pub type EGLint = i32;
pub type GLuint = u32;
pub type GLint = i32;
pub type GLenum = u32;

pub const EGL_NONE: EGLint = 0x3038;
pub const EGL_WIDTH: EGLint = 0x3057;
pub const EGL_HEIGHT: EGLint = 0x3056;
pub const EGL_EXTENSIONS: EGLint = 0x3055;
const EGL_SURFACE_TYPE: EGLint = 0x3033;
const EGL_PBUFFER_BIT: EGLint = 0x0001;
const EGL_RENDERABLE_TYPE: EGLint = 0x3040;
const EGL_OPENGL_ES2_BIT: EGLint = 0x0004;
const EGL_OPENGL_ES3_BIT: EGLint = 0x0040;
const EGL_RED_SIZE: EGLint = 0x3024;
const EGL_GREEN_SIZE: EGLint = 0x3023;
const EGL_BLUE_SIZE: EGLint = 0x3022;
const EGL_ALPHA_SIZE: EGLint = 0x3021;
const EGL_OPENGL_ES_API: u32 = 0x30A0;
const EGL_CONTEXT_CLIENT_VERSION: EGLint = 0x3098;
const EGL_PLATFORM_GBM_KHR: u32 = 0x31D7;
const EGL_LINUX_DMA_BUF_EXT: u32 = 0x3270;
const EGL_LINUX_DRM_FOURCC_EXT: EGLint = 0x3271;
const EGL_DMA_BUF_PLANE0_FD_EXT: EGLint = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET_EXT: EGLint = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH_EXT: EGLint = 0x3274;
const EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT: EGLint = 0x3443;
const EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT: EGLint = 0x3444;

pub const GL_TEXTURE_2D: GLenum = 0x0DE1;
pub const GL_RGBA: GLenum = 0x1908;
pub const GL_UNSIGNED_BYTE: GLenum = 0x1401;
pub const GL_FLOAT: GLenum = 0x1406;
pub const GL_TRIANGLE_STRIP: GLenum = 0x0005;
pub const GL_FRAMEBUFFER: GLenum = 0x8D40;
pub const GL_COLOR_ATTACHMENT0: GLenum = 0x8CE0;
pub const GL_FRAMEBUFFER_COMPLETE: GLenum = 0x8CD5;
pub const GL_COLOR_BUFFER_BIT: GLenum = 0x4000;
pub const GL_BLEND: GLenum = 0x0BE2;
pub const GL_SCISSOR_TEST: GLenum = 0x0C11;
pub const GL_ONE: GLenum = 1;
pub const GL_ONE_MINUS_SRC_ALPHA: GLenum = 0x0303;
pub const GL_TEXTURE0: GLenum = 0x84C0;
pub const GL_TEXTURE_MIN_FILTER: GLenum = 0x2801;
pub const GL_TEXTURE_MAG_FILTER: GLenum = 0x2800;
pub const GL_TEXTURE_WRAP_S: GLenum = 0x2802;
pub const GL_TEXTURE_WRAP_T: GLenum = 0x2803;
pub const GL_LINEAR: GLint = 0x2601;
pub const GL_CLAMP_TO_EDGE: GLint = 0x812F;
pub const GL_VERTEX_SHADER: GLenum = 0x8B31;
pub const GL_FRAGMENT_SHADER: GLenum = 0x8B30;
pub const GL_COMPILE_STATUS: GLenum = 0x8B81;
pub const GL_LINK_STATUS: GLenum = 0x8B82;
pub const GL_RENDERER: GLenum = 0x1F01;
pub const GL_VERSION: GLenum = 0x1F02;
pub const GL_NO_ERROR: GLenum = 0;
pub const GL_RGBA8: GLint = 0x8058;

pub const GBM_BO_USE_SCANOUT: u32 = 1;
pub const GBM_BO_USE_RENDERING: u32 = 4;
/// DRM fourcc "AR24" (ARGB8888), the format of the page buffers and of the plane.
pub const FORMAT_ARGB8888: u32 = 0x3432_5241;
pub const MODIFIER_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

/// A table of C functions looked up by name through `resolve`.
macro_rules! table {
    ($name:ident { $( $field:ident = $sym:literal ( $($arg:ty),* ) $(-> $ret:ty)? ; )* }) => {
        #[derive(Clone, Copy)]
        pub struct $name {
            $( pub $field: unsafe extern "C" fn($($arg),*) $(-> $ret)?, )*
        }
        impl $name {
            fn load(resolve: &dyn Fn(&str) -> Option<*const c_void>) -> Result<$name> {
                Ok($name {
                    $( $field: unsafe {
                        std::mem::transmute::<*const c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(
                            resolve($sym).ok_or_else(|| format!("{}: not found", $sym))?,
                        )
                    }, )*
                })
            }
        }
    };
}

table!(EglFns {
    get_proc_address = "eglGetProcAddress"(*const c_char) -> *const c_void;
    initialize = "eglInitialize"(Ptr, *mut EGLint, *mut EGLint) -> u32;
    bind_api = "eglBindAPI"(u32) -> u32;
    choose_config = "eglChooseConfig"(Ptr, *const EGLint, *mut Ptr, EGLint, *mut EGLint) -> u32;
    create_context = "eglCreateContext"(Ptr, Ptr, Ptr, *const EGLint) -> Ptr;
    create_pbuffer_surface = "eglCreatePbufferSurface"(Ptr, Ptr, *const EGLint) -> Ptr;
    make_current = "eglMakeCurrent"(Ptr, Ptr, Ptr, Ptr) -> u32;
    destroy_context = "eglDestroyContext"(Ptr, Ptr) -> u32;
    destroy_surface = "eglDestroySurface"(Ptr, Ptr) -> u32;
    query_string = "eglQueryString"(Ptr, EGLint) -> *const c_char;
    get_error = "eglGetError"() -> EGLint;
    get_current_display = "eglGetCurrentDisplay"() -> Ptr;
    get_current_context = "eglGetCurrentContext"() -> Ptr;
    get_current_surface = "eglGetCurrentSurface"(EGLint) -> Ptr;
});

table!(GbmFns {
    bo_create = "gbm_bo_create"(Ptr, u32, u32, u32, u32) -> Ptr;
    bo_destroy = "gbm_bo_destroy"(Ptr);
    bo_get_fd = "gbm_bo_get_fd"(Ptr) -> c_int;
    bo_get_stride = "gbm_bo_get_stride"(Ptr) -> u32;
});

table!(GlFns {
    get_error = "glGetError"() -> GLenum;
    get_string = "glGetString"(GLenum) -> *const u8;
    create_shader = "glCreateShader"(GLenum) -> GLuint;
    shader_source = "glShaderSource"(GLuint, GLint, *const *const c_char, *const GLint);
    compile_shader = "glCompileShader"(GLuint);
    get_shaderiv = "glGetShaderiv"(GLuint, GLenum, *mut GLint);
    get_shader_info_log = "glGetShaderInfoLog"(GLuint, GLint, *mut GLint, *mut c_char);
    delete_shader = "glDeleteShader"(GLuint);
    create_program = "glCreateProgram"() -> GLuint;
    attach_shader = "glAttachShader"(GLuint, GLuint);
    bind_attrib_location = "glBindAttribLocation"(GLuint, GLuint, *const c_char);
    link_program = "glLinkProgram"(GLuint);
    get_programiv = "glGetProgramiv"(GLuint, GLenum, *mut GLint);
    get_program_info_log = "glGetProgramInfoLog"(GLuint, GLint, *mut GLint, *mut c_char);
    delete_program = "glDeleteProgram"(GLuint);
    use_program = "glUseProgram"(GLuint);
    get_uniform_location = "glGetUniformLocation"(GLuint, *const c_char) -> GLint;
    uniform1i = "glUniform1i"(GLint, GLint);
    uniform1f = "glUniform1f"(GLint, f32);
    uniform2f = "glUniform2f"(GLint, f32, f32);
    uniform3f = "glUniform3f"(GLint, f32, f32, f32);
    uniform4f = "glUniform4f"(GLint, f32, f32, f32, f32);
    gen_textures = "glGenTextures"(GLint, *mut GLuint);
    delete_textures = "glDeleteTextures"(GLint, *const GLuint);
    bind_texture = "glBindTexture"(GLenum, GLuint);
    active_texture = "glActiveTexture"(GLenum);
    tex_parameteri = "glTexParameteri"(GLenum, GLenum, GLint);
    tex_image_2d = "glTexImage2D"(GLenum, GLint, GLint, GLint, GLint, GLint, GLenum, GLenum, *const c_void);
    gen_framebuffers = "glGenFramebuffers"(GLint, *mut GLuint);
    delete_framebuffers = "glDeleteFramebuffers"(GLint, *const GLuint);
    bind_framebuffer = "glBindFramebuffer"(GLenum, GLuint);
    framebuffer_texture_2d = "glFramebufferTexture2D"(GLenum, GLenum, GLenum, GLuint, GLint);
    check_framebuffer_status = "glCheckFramebufferStatus"(GLenum) -> GLenum;
    viewport = "glViewport"(GLint, GLint, GLint, GLint);
    scissor = "glScissor"(GLint, GLint, GLint, GLint);
    enable = "glEnable"(GLenum);
    disable = "glDisable"(GLenum);
    blend_func = "glBlendFunc"(GLenum, GLenum);
    clear_color = "glClearColor"(f32, f32, f32, f32);
    clear = "glClear"(u32);
    enable_vertex_attrib_array = "glEnableVertexAttribArray"(GLuint);
    vertex_attrib_pointer = "glVertexAttribPointer"(GLuint, GLint, GLenum, u8, GLint, *const c_void);
    draw_arrays = "glDrawArrays"(GLenum, GLint, GLint);
    finish = "glFinish"();
});

/// Optional functions of extensions.
pub struct ExtFns {
    create_image: Option<unsafe extern "C" fn(Ptr, Ptr, u32, Ptr, *const EGLint) -> Ptr>,
    destroy_image: Option<unsafe extern "C" fn(Ptr, Ptr) -> u32>,
    image_target_texture: Option<unsafe extern "C" fn(GLenum, Ptr)>,
}

/// The context that was current before `Egl::enter`.
pub struct Saved {
    display: Ptr,
    context: Ptr,
    draw: Ptr,
    read: Ptr,
}

/// An OpenGL ES 3 context on a GBM device, without a window. It is made current only around the shell's own drawing.
pub struct Egl {
    _egl_lib: Library,
    _gles_lib: Library,
    _gbm_lib: Library,
    pub egl: EglFns,
    pub gbm: GbmFns,
    pub gl: GlFns,
    ext: ExtFns,
    pub display: Ptr,
    context: Ptr,
    surface: Ptr,
    pub device: Ptr,
    pub renderer: String,
    pub has_modifiers: bool,
}

fn open(name: &str) -> Result<Library> {
    unsafe { Library::open(Some(name), RTLD_NOW) }.map_err(|e| format!("{name}: {e}"))
}

fn text(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

/// Whether the space separated list has the word.
pub fn has_word(list: &str, word: &str) -> bool {
    list.split_whitespace().any(|w| w == word)
}

impl Egl {
    /// A context on the GBM device `device` (the one of WPE's display, whose EGL display it shares). It is current on this
    /// thread when this returns; `with_current` makes it current again around each use.
    pub fn open(device: Ptr) -> Result<Egl> {
        let egl_lib = open(&std::env::var("LUMON_EGL_LIB").unwrap_or_else(|_| "libEGL.so.1".into()))?;
        let gles_lib = open(&std::env::var("LUMON_GLES_LIB").unwrap_or_else(|_| "libGLESv2.so.2".into()))?;
        let gbm_lib = open(&std::env::var("LUMON_GBM_LIB").unwrap_or_else(|_| "libgbm.so.1".into()))?;
        let sym = |lib: &Library, name: &str| -> Option<*const c_void> { unsafe { lib.get::<*mut c_void>(format!("{name}\0").as_bytes()).ok().map(|s| *s as *const c_void) } };
        let egl = EglFns::load(&|n| sym(&egl_lib, n))?;
        let gbm = GbmFns::load(&|n| sym(&gbm_lib, n))?;
        let get_proc = |name: &str| -> Option<*const c_void> {
            let name = CString::new(name).ok()?;
            let p = unsafe { (egl.get_proc_address)(name.as_ptr()) };
            (!p.is_null()).then_some(p)
        };
        let gl = GlFns::load(&|n| sym(&gles_lib, n).or_else(|| get_proc(n)))?;
        unsafe {
            if device.is_null() {
                return Err("no GBM device".into());
            }
            let platform = get_proc("eglGetPlatformDisplayEXT").or_else(|| get_proc("eglGetPlatformDisplay")).ok_or("EGL has no eglGetPlatformDisplay")?;
            let platform: unsafe extern "C" fn(u32, Ptr, *const EGLint) -> Ptr = std::mem::transmute(platform);
            let display = platform(EGL_PLATFORM_GBM_KHR, device, std::ptr::null());
            if display.is_null() {
                return Err(format!("no EGL display on the GBM device: 0x{:x}", (egl.get_error)()));
            }
            let (mut major, mut minor) = (0, 0);
            if (egl.initialize)(display, &mut major, &mut minor) == 0 {
                return Err(format!("eglInitialize failed: 0x{:x}", (egl.get_error)()));
            }
            if (egl.bind_api)(EGL_OPENGL_ES_API) == 0 {
                return Err("EGL has no OpenGL ES".into());
            }
            let extensions = text((egl.query_string)(display, EGL_EXTENSIONS));
            for needed in ["EGL_EXT_image_dma_buf_import", "EGL_KHR_image_base"] {
                if !has_word(&extensions, needed) {
                    return Err(format!("EGL lacks {needed}"));
                }
            }
            let mut config: Ptr = std::ptr::null_mut();
            let mut count = 0;
            for renderable in [EGL_OPENGL_ES3_BIT, EGL_OPENGL_ES2_BIT] {
                let attributes = [EGL_SURFACE_TYPE, EGL_PBUFFER_BIT, EGL_RENDERABLE_TYPE, renderable, EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8, EGL_NONE];
                if (egl.choose_config)(display, attributes.as_ptr(), &mut config, 1, &mut count) != 0 && count > 0 {
                    break;
                }
                count = 0;
            }
            if count == 0 {
                return Err("EGL has no RGBA8 configuration".into());
            }
            let attributes = [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE];
            let context = (egl.create_context)(display, config, std::ptr::null_mut(), attributes.as_ptr());
            if context.is_null() {
                return Err(format!("eglCreateContext failed: 0x{:x}", (egl.get_error)()));
            }
            // without a window the context needs no surface; a 1 x 1 pbuffer serves a driver that insists on one
            let mut surface: Ptr = std::ptr::null_mut();
            if !has_word(&extensions, "EGL_KHR_surfaceless_context") {
                let attributes = [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE];
                surface = (egl.create_pbuffer_surface)(display, config, attributes.as_ptr());
            }
            if (egl.make_current)(display, surface, surface, context) == 0 {
                return Err(format!("eglMakeCurrent failed: 0x{:x}", (egl.get_error)()));
            }
            let ext = ExtFns {
                create_image: get_proc("eglCreateImageKHR").or_else(|| get_proc("eglCreateImage")).map(|p| std::mem::transmute(p)),
                destroy_image: get_proc("eglDestroyImageKHR").or_else(|| get_proc("eglDestroyImage")).map(|p| std::mem::transmute(p)),
                image_target_texture: get_proc("glEGLImageTargetTexture2DOES").map(|p| std::mem::transmute(p)),
            };
            if ext.create_image.is_none() || ext.destroy_image.is_none() || ext.image_target_texture.is_none() {
                return Err("EGL or GL lacks the image functions (eglCreateImageKHR, glEGLImageTargetTexture2DOES)".into());
            }
            let renderer = format!("{} {}", text((gl.get_string)(GL_RENDERER) as *const c_char), text((gl.get_string)(GL_VERSION) as *const c_char));
            let has_modifiers = has_word(&extensions, "EGL_EXT_image_dma_buf_import_modifiers");
            Ok(Egl {
                _egl_lib: egl_lib,
                _gles_lib: gles_lib,
                _gbm_lib: gbm_lib,
                egl,
                gbm,
                gl,
                ext,
                display,
                context,
                surface,
                device,
                renderer,
                has_modifiers,
            })
        }
    }

    pub fn make_current(&self) -> Result<()> {
        if unsafe { (self.egl.make_current)(self.display, self.surface, self.surface, self.context) } == 0 {
            return Err(format!("eglMakeCurrent failed: 0x{:x}", unsafe { (self.egl.get_error)() }));
        }
        Ok(())
    }

    /// Makes this context current and returns what was current on the thread before (WebKit's own context may be); `leave`
    /// puts it back.
    pub fn enter(&self) -> Result<Saved> {
        unsafe {
            let saved = Saved {
                display: (self.egl.get_current_display)(),
                context: (self.egl.get_current_context)(),
                draw: (self.egl.get_current_surface)(0x3059),
                read: (self.egl.get_current_surface)(0x305A),
            };
            self.make_current()?;
            Ok(saved)
        }
    }

    pub fn leave(&self, saved: Saved) {
        unsafe {
            if saved.context.is_null() {
                (self.egl.make_current)(self.display, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            } else {
                (self.egl.make_current)(saved.display, saved.draw, saved.read, saved.context);
            }
        }
    }

    /// Runs `f` with this context current.
    pub fn with_current<T>(&self, f: impl FnOnce() -> T) -> Result<T> {
        let saved = self.enter()?;
        let result = f();
        self.leave(saved);
        Ok(result)
    }

    /// An EGLImage of the first plane of a dma-buf. The image keeps its own reference to the buffer.
    pub fn image_from_dmabuf(&self, width: i32, height: i32, fourcc: u32, fd: c_int, offset: u32, pitch: u32, modifier: u64) -> Result<Ptr> {
        let mut attributes = vec![
            EGL_WIDTH, width, EGL_HEIGHT, height, EGL_LINUX_DRM_FOURCC_EXT, fourcc as EGLint,
            EGL_DMA_BUF_PLANE0_FD_EXT, fd, EGL_DMA_BUF_PLANE0_OFFSET_EXT, offset as EGLint, EGL_DMA_BUF_PLANE0_PITCH_EXT, pitch as EGLint,
        ];
        if self.has_modifiers && modifier != MODIFIER_INVALID {
            attributes.extend_from_slice(&[EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT, modifier as u32 as EGLint, EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT, (modifier >> 32) as u32 as EGLint]);
        }
        attributes.push(EGL_NONE);
        let image = unsafe { (self.ext.create_image.expect("checked at open"))(self.display, std::ptr::null_mut(), EGL_LINUX_DMA_BUF_EXT, std::ptr::null_mut(), attributes.as_ptr()) };
        if image.is_null() {
            return Err(format!("eglCreateImage of a {width}x{height} dma-buf failed: 0x{:x}", unsafe { (self.egl.get_error)() }));
        }
        Ok(image)
    }

    pub fn destroy_image(&self, image: Ptr) {
        unsafe { (self.ext.destroy_image.expect("checked at open"))(self.display, image) };
    }

    /// Makes the texture bound to `GL_TEXTURE_2D` a view of the image.
    pub fn bind_image(&self, image: Ptr) {
        unsafe { (self.ext.image_target_texture.expect("checked at open"))(GL_TEXTURE_2D, image) };
    }

    pub fn error_text(&self) -> String {
        format!("GL error 0x{:x}, EGL error 0x{:x}", unsafe { (self.gl.get_error)() }, unsafe { (self.egl.get_error)() })
    }
}

impl Drop for Egl {
    fn drop(&mut self) {
        unsafe {
            (self.egl.make_current)(self.display, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            if !self.surface.is_null() {
                (self.egl.destroy_surface)(self.display, self.surface);
            }
            (self.egl.destroy_context)(self.display, self.context);
            // the display and the GBM device belong to WPE and stay
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_lists_are_matched_by_whole_words() {
        let list = "EGL_KHR_image_base EGL_EXT_image_dma_buf_import_modifiers";
        assert!(has_word(list, "EGL_KHR_image_base"));
        assert!(has_word(list, "EGL_EXT_image_dma_buf_import_modifiers"));
        assert!(!has_word(list, "EGL_EXT_image_dma_buf_import"));
    }

    #[test]
    fn the_fourcc_of_argb8888_is_ar24() {
        assert_eq!(FORMAT_ARGB8888.to_le_bytes(), *b"AR24");
    }
}
