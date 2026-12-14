//! The few functions of WPE WebKit 2.x (with its WPE Platform API), GObject and GLib that the shell calls, loaded at run
//! time. The signatures are written by hand after the headers of WPE WebKit 2.54 (`wpe/WebKitWebView.h`,
//! `wpe-platform/wpe/WPEDisplay.h`, `WPEView.h`, `WPEToplevel.h`, `drm/WPEDisplayDRM.h`) and GLib 2.8x.

use libloading::Library;
use std::ffi::{c_char, c_int, c_uint, c_void};

pub type GType = usize;
pub type Gboolean = c_int;

/// `WebKitColor`: four doubles from 0 to 1.
#[repr(C)]
pub struct WebKitColor {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub alpha: f64,
}

/// `GTypeQuery`.
#[repr(C)]
#[derive(Default)]
pub struct GTypeQuery {
    pub type_: GType,
    pub type_name: usize,
    pub class_size: c_uint,
    pub instance_size: c_uint,
}

/// `GLogField`.
#[repr(C)]
pub struct GLogField {
    pub key: *const c_char,
    pub value: *const c_void,
    pub length: isize,
}

/// `GError`: only the message is read.
#[repr(C)]
pub struct GError {
    pub domain: u32,
    pub code: c_int,
    pub message: *const c_char,
}

pub type GSourceFunc = unsafe extern "C" fn(data: *mut c_void) -> Gboolean;
pub type GLogWriterFunc = unsafe extern "C" fn(level: c_uint, fields: *const GLogField, n_fields: usize, data: *mut c_void) -> c_uint;
pub type GCallback = unsafe extern "C" fn();

pub const G_SOURCE_REMOVE: Gboolean = 0;
pub const G_SOURCE_CONTINUE: Gboolean = 1;

/// Loads one symbol as a function pointer of the type of the field it is stored in.
macro_rules! symbols {
    ($lib:expr, $($field:ident = $name:literal),* $(,)?) => {
        $( let $field = *$lib.get(concat!($name, "\0").as_bytes()).map_err(|e| format!("{}: {e}", $name))?; )*
    };
}

pub struct Api {
    // GLib
    pub g_main_loop_new: unsafe extern "C" fn(context: *mut c_void, running: Gboolean) -> *mut c_void,
    pub g_main_loop_run: unsafe extern "C" fn(main_loop: *mut c_void),
    pub g_main_loop_quit: unsafe extern "C" fn(main_loop: *mut c_void),
    pub g_timeout_add: unsafe extern "C" fn(interval_ms: c_uint, function: GSourceFunc, data: *mut c_void) -> c_uint,
    pub g_idle_add: unsafe extern "C" fn(function: GSourceFunc, data: *mut c_void) -> c_uint,
    pub g_unix_signal_add: unsafe extern "C" fn(signum: c_int, handler: GSourceFunc, data: *mut c_void) -> c_uint,
    pub g_log_set_writer_func: unsafe extern "C" fn(func: GLogWriterFunc, data: *mut c_void, destroy: *mut c_void),
    pub g_log_writer_standard_streams: GLogWriterFunc,
    // GObject
    pub g_object_new: unsafe extern "C" fn(object_type: GType, first_property: *const c_char, ...) -> *mut c_void,
    pub g_object_unref: unsafe extern "C" fn(object: *mut c_void),
    pub g_signal_connect_data: unsafe extern "C" fn(
        instance: *mut c_void,
        signal: *const c_char,
        handler: GCallback,
        data: *mut c_void,
        destroy: *mut c_void,
        flags: c_uint,
    ) -> u64,
    // WebKit
    pub webkit_web_view_get_type: unsafe extern "C" fn() -> GType,
    pub webkit_settings_new: unsafe extern "C" fn() -> *mut c_void,
    pub webkit_web_view_set_background_color: unsafe extern "C" fn(view: *mut c_void, color: *const WebKitColor),
    pub webkit_web_view_load_uri: unsafe extern "C" fn(view: *mut c_void, uri: *const c_char),
    pub webkit_web_view_reload: unsafe extern "C" fn(view: *mut c_void),
    pub webkit_web_view_get_wpe_view: unsafe extern "C" fn(view: *mut c_void) -> *mut c_void,
    // WPE Platform
    pub wpe_display_drm_new: unsafe extern "C" fn() -> *mut c_void,
    pub wpe_display_connect: unsafe extern "C" fn(display: *mut c_void, error: *mut *mut GError) -> Gboolean,
    pub wpe_view_get_toplevel: unsafe extern "C" fn(view: *mut c_void) -> *mut c_void,
    pub wpe_toplevel_fullscreen: unsafe extern "C" fn(toplevel: *mut c_void) -> Gboolean,
    pub wpe_view_get_width: unsafe extern "C" fn(view: *mut c_void) -> c_int,
    pub wpe_view_get_height: unsafe extern "C" fn(view: *mut c_void) -> c_int,
    /// Optional live DRM modeset + Amlogic DV switch (added by 0008-wpe-drm-live-modeset.patch).
    pub wpe_view_drm_set_mode: Option<unsafe extern "C" fn(view: *mut c_void, mode_name: *const c_char, dv_mode: *const c_char, hdr10_plus: Gboolean) -> Gboolean>,
    /// The functions of the glass protocol; None when this WebKit lacks one, and the shell then does not offer the glass.
    pub glass: Option<GlassFns>,
    /// The functions of the glass pass; None when this WebKit lacks one.
    pub compose: Option<ComposeFns>,
    _libraries: [Library; 3],
}

/// The script message handler and the JavaScriptCore values it receives (`WebKitUserContentManager.h` of the WPE 2.0 API,
/// `JSCValue.h`).
pub struct GlassFns {
    pub g_free: unsafe extern "C" fn(memory: *mut c_void),
    pub webkit_user_content_manager_new: unsafe extern "C" fn() -> *mut c_void,
    pub webkit_user_content_manager_register_script_message_handler: unsafe extern "C" fn(manager: *mut c_void, name: *const c_char, world_name: *const c_char) -> Gboolean,
    pub webkit_web_view_evaluate_javascript: unsafe extern "C" fn(
        view: *mut c_void,
        script: *const c_char,
        length: isize,
        world_name: *const c_char,
        source_uri: *const c_char,
        cancellable: *mut c_void,
        callback: *mut c_void,
        user_data: *mut c_void,
    ),
    pub jsc_value_is_string: unsafe extern "C" fn(value: *mut c_void) -> Gboolean,
    pub jsc_value_to_string: unsafe extern "C" fn(value: *mut c_void) -> *mut c_char,
    pub jsc_value_to_json: unsafe extern "C" fn(value: *mut c_void, indent: c_uint) -> *mut c_char,
}

/// The buffer functions of the WPE Platform API (`WPEBuffer.h`, `WPEBufferDMABuf.h`, `WPEView.h`, `drm/WPEDisplayDRM.h`).
pub struct ComposeFns {
    pub g_idle_add: unsafe extern "C" fn(function: GSourceFunc, data: *mut c_void) -> c_uint,
    pub g_signal_lookup: unsafe extern "C" fn(name: *const c_char, itype: GType) -> c_uint,
    pub g_signal_handlers_block_matched: unsafe extern "C" fn(instance: *mut c_void, mask: c_uint, signal_id: c_uint, detail: u32, closure: *mut c_void, func: *mut c_void, data: *mut c_void) -> c_uint,
    pub g_signal_handlers_unblock_matched: unsafe extern "C" fn(instance: *mut c_void, mask: c_uint, signal_id: c_uint, detail: u32, closure: *mut c_void, func: *mut c_void, data: *mut c_void) -> c_uint,
    pub g_type_query: unsafe extern "C" fn(type_: GType, query: *mut GTypeQuery),
    pub g_type_parent: unsafe extern "C" fn(type_: GType) -> GType,
    pub g_object_ref: unsafe extern "C" fn(object: *mut c_void) -> *mut c_void,
    pub g_type_check_instance_is_a: unsafe extern "C" fn(instance: *mut c_void, iface_type: GType) -> Gboolean,
    pub webkit_get_minor_version: unsafe extern "C" fn() -> c_uint,
    pub wpe_view_get_display: unsafe extern "C" fn(view: *mut c_void) -> *mut c_void,
    pub wpe_view_buffer_released: unsafe extern "C" fn(view: *mut c_void, buffer: *mut c_void),
    pub wpe_display_drm_get_device: unsafe extern "C" fn(display: *mut c_void) -> *mut c_void,
    pub wpe_buffer_get_width: unsafe extern "C" fn(buffer: *mut c_void) -> c_int,
    pub wpe_buffer_get_height: unsafe extern "C" fn(buffer: *mut c_void) -> c_int,
    pub wpe_buffer_get_rendering_fence: unsafe extern "C" fn(buffer: *mut c_void) -> c_int,
    pub wpe_buffer_dma_buf_get_type: unsafe extern "C" fn() -> GType,
    pub wpe_buffer_dma_buf_new: unsafe extern "C" fn(
        display: *mut c_void,
        width: c_int,
        height: c_int,
        format: u32,
        n_planes: u32,
        fds: *mut c_int,
        offsets: *mut u32,
        strides: *mut u32,
        modifier: u64,
    ) -> *mut c_void,
    pub wpe_buffer_dma_buf_get_format: unsafe extern "C" fn(buffer: *mut c_void) -> u32,
    pub wpe_buffer_dma_buf_get_n_planes: unsafe extern "C" fn(buffer: *mut c_void) -> u32,
    pub wpe_buffer_dma_buf_get_fd: unsafe extern "C" fn(buffer: *mut c_void, plane: u32) -> c_int,
    pub wpe_buffer_dma_buf_get_offset: unsafe extern "C" fn(buffer: *mut c_void, plane: u32) -> u32,
    pub wpe_buffer_dma_buf_get_stride: unsafe extern "C" fn(buffer: *mut c_void, plane: u32) -> u32,
    pub wpe_buffer_dma_buf_get_modifier: unsafe extern "C" fn(buffer: *mut c_void) -> u64,
}

impl ComposeFns {
    unsafe fn load(glib: &Library, gobject: &Library, webkit: &Library) -> Result<ComposeFns, String> {
        symbols!(glib, g_idle_add = "g_idle_add");
        symbols!(gobject,
            g_signal_lookup = "g_signal_lookup",
            g_signal_handlers_block_matched = "g_signal_handlers_block_matched",
            g_signal_handlers_unblock_matched = "g_signal_handlers_unblock_matched",
            g_type_query = "g_type_query",
            g_type_parent = "g_type_parent",
            g_object_ref = "g_object_ref",
            g_type_check_instance_is_a = "g_type_check_instance_is_a",
        );
        symbols!(webkit,
            webkit_get_minor_version = "webkit_get_minor_version",
            wpe_view_get_display = "wpe_view_get_display",
            wpe_view_buffer_released = "wpe_view_buffer_released",
            wpe_display_drm_get_device = "wpe_display_drm_get_device",
            wpe_buffer_get_width = "wpe_buffer_get_width",
            wpe_buffer_get_height = "wpe_buffer_get_height",
            wpe_buffer_get_rendering_fence = "wpe_buffer_get_rendering_fence",
            wpe_buffer_dma_buf_get_type = "wpe_buffer_dma_buf_get_type",
            wpe_buffer_dma_buf_new = "wpe_buffer_dma_buf_new",
            wpe_buffer_dma_buf_get_format = "wpe_buffer_dma_buf_get_format",
            wpe_buffer_dma_buf_get_n_planes = "wpe_buffer_dma_buf_get_n_planes",
            wpe_buffer_dma_buf_get_fd = "wpe_buffer_dma_buf_get_fd",
            wpe_buffer_dma_buf_get_offset = "wpe_buffer_dma_buf_get_offset",
            wpe_buffer_dma_buf_get_stride = "wpe_buffer_dma_buf_get_stride",
            wpe_buffer_dma_buf_get_modifier = "wpe_buffer_dma_buf_get_modifier",
        );
        Ok(ComposeFns {
            g_idle_add,
            g_signal_lookup,
            g_signal_handlers_block_matched,
            g_signal_handlers_unblock_matched,
            g_type_query,
            g_type_parent,
            g_object_ref,
            g_type_check_instance_is_a,
            webkit_get_minor_version,
            wpe_view_get_display,
            wpe_view_buffer_released,
            wpe_display_drm_get_device,
            wpe_buffer_get_width,
            wpe_buffer_get_height,
            wpe_buffer_get_rendering_fence,
            wpe_buffer_dma_buf_get_type,
            wpe_buffer_dma_buf_new,
            wpe_buffer_dma_buf_get_format,
            wpe_buffer_dma_buf_get_n_planes,
            wpe_buffer_dma_buf_get_fd,
            wpe_buffer_dma_buf_get_offset,
            wpe_buffer_dma_buf_get_stride,
            wpe_buffer_dma_buf_get_modifier,
        })
    }
}

impl GlassFns {
    unsafe fn load(glib: &Library, webkit: &Library) -> Result<GlassFns, String> {
        symbols!(glib, g_free = "g_free");
        // the JavaScriptCore library is a dependency of the WebKit library, so its symbols are found through the same handle
        symbols!(webkit,
            webkit_user_content_manager_new = "webkit_user_content_manager_new",
            webkit_user_content_manager_register_script_message_handler = "webkit_user_content_manager_register_script_message_handler",
            webkit_web_view_evaluate_javascript = "webkit_web_view_evaluate_javascript",
            jsc_value_is_string = "jsc_value_is_string",
            jsc_value_to_string = "jsc_value_to_string",
            jsc_value_to_json = "jsc_value_to_json",
        );
        Ok(GlassFns {
            g_free,
            webkit_user_content_manager_new,
            webkit_user_content_manager_register_script_message_handler,
            webkit_web_view_evaluate_javascript,
            jsc_value_is_string,
            jsc_value_to_string,
            jsc_value_to_json,
        })
    }
}

impl Api {
    pub fn load() -> Result<Api, String> {
        let open = |name: &str| unsafe { Library::new(name).map_err(|e| format!("{name}: {e}")) };
        let glib = open("libglib-2.0.so.0")?;
        let gobject = open("libgobject-2.0.so.0")?;
        let webkit = open("libWPEWebKit-2.0.so.1")?;
        unsafe {
            symbols!(glib,
                g_main_loop_new = "g_main_loop_new",
                g_main_loop_run = "g_main_loop_run",
                g_main_loop_quit = "g_main_loop_quit",
                g_timeout_add = "g_timeout_add",
                g_idle_add = "g_idle_add",
                g_unix_signal_add = "g_unix_signal_add",
                g_log_set_writer_func = "g_log_set_writer_func",
                g_log_writer_standard_streams = "g_log_writer_standard_streams",
            );
            symbols!(gobject,
                g_object_new = "g_object_new",
                g_object_unref = "g_object_unref",
                g_signal_connect_data = "g_signal_connect_data",
            );
            symbols!(webkit,
                webkit_web_view_get_type = "webkit_web_view_get_type",
                webkit_settings_new = "webkit_settings_new",
                webkit_web_view_set_background_color = "webkit_web_view_set_background_color",
                webkit_web_view_load_uri = "webkit_web_view_load_uri",
                webkit_web_view_reload = "webkit_web_view_reload",
                webkit_web_view_get_wpe_view = "webkit_web_view_get_wpe_view",
                wpe_display_drm_new = "wpe_display_drm_new",
                wpe_display_connect = "wpe_display_connect",
                wpe_view_get_toplevel = "wpe_view_get_toplevel",
                wpe_toplevel_fullscreen = "wpe_toplevel_fullscreen",
                wpe_view_get_width = "wpe_view_get_width",
                wpe_view_get_height = "wpe_view_get_height",
            );
            let wpe_view_drm_set_mode = webkit
                .get::<unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, Gboolean) -> Gboolean>(b"wpe_view_drm_set_mode\0")
                .ok()
                .map(|s| *s);
            let glass = match GlassFns::load(&glib, &webkit) {
                Ok(fns) => Some(fns),
                Err(e) => {
                    eprintln!("lumon-shell: no glass protocol: {e}");
                    None
                }
            };
            let compose = match ComposeFns::load(&glib, &gobject, &webkit) {
                Ok(fns) => Some(fns),
                Err(e) => {
                    eprintln!("lumon-shell: no glass pass: {e}");
                    None
                }
            };
            Ok(Api {
                g_main_loop_new,
                g_main_loop_run,
                g_main_loop_quit,
                g_timeout_add,
                g_idle_add,
                g_unix_signal_add,
                g_log_set_writer_func,
                g_log_writer_standard_streams,
                g_object_new,
                g_object_unref,
                g_signal_connect_data,
                webkit_web_view_get_type,
                webkit_settings_new,
                webkit_web_view_set_background_color,
                webkit_web_view_load_uri,
                webkit_web_view_reload,
                webkit_web_view_get_wpe_view,
                wpe_display_drm_new,
                wpe_display_connect,
                wpe_view_get_toplevel,
                wpe_toplevel_fullscreen,
                wpe_view_get_width,
                wpe_view_get_height,
                wpe_view_drm_set_mode,
                glass,
                compose,
                _libraries: [glib, gobject, webkit],
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structs_have_the_layout_of_the_c_ones() {
        assert_eq!(std::mem::size_of::<WebKitColor>(), 32);
        assert_eq!(std::mem::size_of::<GLogField>(), 3 * std::mem::size_of::<usize>());
        assert_eq!(std::mem::offset_of!(GError, message), 8);
    }
}
