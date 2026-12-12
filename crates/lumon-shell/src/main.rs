//! `lumon-shell`: shows one web page full screen on the display with WPE WebKit's WPE Platform API (WPE WebKit 2.54 or
//! newer, loaded at run time).
//!
//! lumon-shell --url <url> [--mode 1080p60hz | --mode 1920x1080@60] [--alpha] [--card /dev/dri/card0]
//!
//! The buffers of the web process go to the primary plane as they are, without a copy. With `--alpha` the page background
//! is transparent, so a video plane below the page shows through it. The shell takes no input: the page gets its keys from
//! the server. SIGHUP reloads the page; SIGTERM and SIGINT end the shell, which leaves the mode as it is. When the display
//! refuses a frame (WebKit then stops presenting), the view is made again; after six refusals within a minute the shell
//! ends with status 3, so that its supervisor can start it again. Every two seconds of motion it writes a line with the
//! flips, the missed refreshes and the longest gap.

mod control;
mod engage;
mod flips;
mod glass;
mod mode;
mod options;
mod wpe;

use std::cell::Cell;
use std::ffi::{c_char, c_uint, c_void, CStr, CString};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use wpe::{Api, GLogField, Gboolean, G_SOURCE_CONTINUE, G_SOURCE_REMOVE};

static API: OnceLock<Api> = OnceLock::new();
/// The refusals of the last minute. The log writer runs on whichever thread logs, so this state is shared.
static REFUSALS: Mutex<Vec<Instant>> = Mutex::new(Vec::new());
static REMAKE_PENDING: AtomicBool = AtomicBool::new(false);
static FLIPS: Mutex<Option<flips::FlipLog>> = Mutex::new(None);
/// When the shell started, for the time to its first frame.
static STARTED: OnceLock<Instant> = OnceLock::new();
static FIRST_FRAME: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The display, the view and the page, used by the callbacks of the main loop on the main thread.
    static DISPLAY: Cell<*mut c_void> = const { Cell::new(null_mut()) };
    static VIEW: Cell<*mut c_void> = const { Cell::new(null_mut()) };
    static URL: Cell<*const c_char> = const { Cell::new(std::ptr::null()) };
    static ALPHA: Cell<bool> = const { Cell::new(false) };
    static MAIN_LOOP: Cell<*mut c_void> = const { Cell::new(null_mut()) };
}

fn api() -> &'static Api {
    API.get().expect("the WebKit functions are loaded first")
}

/// What WebKit logs when the display refuses a frame.
fn is_refusal(message: &str) -> bool {
    message.contains("Failed to render frame")
}

/// Whether a refusal at `now` makes six or more within a minute (with the ones before it).
fn too_many(refusals: &mut Vec<Instant>, now: Instant) -> bool {
    refusals.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
    refusals.push(now);
    refusals.len() > 5
}

unsafe fn make_view() {
    let api = api();
    let settings = (api.webkit_settings_new)();
    let view = (api.g_object_new)(
        (api.webkit_web_view_get_type)(),
        c"display".as_ptr(),
        DISPLAY.get(),
        c"settings".as_ptr(),
        settings,
        std::ptr::null::<c_char>(),
    );
    (api.g_object_unref)(settings);
    let alpha = if ALPHA.get() { 0.0 } else { 1.0 };
    (api.webkit_web_view_set_background_color)(view, &wpe::WebKitColor { red: 0.0, green: 0.0, blue: 0.0, alpha });
    let handler: unsafe extern "C" fn(*mut c_void, c_uint, *mut c_void) = web_process_ended;
    (api.g_signal_connect_data)(view, c"web-process-terminated".as_ptr(), std::mem::transmute::<unsafe extern "C" fn(*mut c_void, c_uint, *mut c_void), wpe::GCallback>(handler), null_mut(), null_mut(), 0);
    let wpe_view = (api.webkit_web_view_get_wpe_view)(view);
    if !wpe_view.is_null() {
        let toplevel = (api.wpe_view_get_toplevel)(wpe_view);
        if !toplevel.is_null() {
            (api.wpe_toplevel_fullscreen)(toplevel);
        }
        let rendered: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) = buffer_rendered;
        (api.g_signal_connect_data)(
            wpe_view,
            c"buffer-rendered".as_ptr(),
            std::mem::transmute::<unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void), wpe::GCallback>(rendered),
            null_mut(),
            null_mut(),
            0,
        );
    }
    (api.webkit_web_view_load_uri)(view, URL.get());
    VIEW.set(view);
}

/// `WPEView::buffer-rendered`: the display shows a new frame.
unsafe extern "C" fn buffer_rendered(_view: *mut c_void, _buffer: *mut c_void, _data: *mut c_void) {
    if !FIRST_FRAME.swap(true, Ordering::SeqCst) {
        let since = STARTED.get().map_or(Duration::ZERO, |t| t.elapsed());
        eprintln!("lumon-shell: first frame on the display {} ms after the start", since.as_millis());
    }
    if let Some(line) = FLIPS.lock().unwrap().as_mut().and_then(|log| log.flip(Instant::now())) {
        eprintln!("{line}");
    }
}

unsafe extern "C" fn quit(_data: *mut c_void) -> Gboolean {
    eprintln!("lumon-shell: stopping");
    (api().g_main_loop_quit)(MAIN_LOOP.get());
    G_SOURCE_REMOVE
}

unsafe extern "C" fn web_process_ended(view: *mut c_void, reason: c_uint, _data: *mut c_void) {
    eprintln!("lumon-shell: the web process ended ({reason}), loading the page again");
    (api().webkit_web_view_load_uri)(view, URL.get());
}

unsafe extern "C" fn remake(_data: *mut c_void) -> Gboolean {
    REMAKE_PENDING.store(false, Ordering::SeqCst);
    eprintln!("lumon-shell: making the view again");
    let old = VIEW.replace(null_mut());
    if !old.is_null() {
        (api().g_object_unref)(old);
    }
    make_view();
    G_SOURCE_REMOVE
}

unsafe extern "C" fn reload(_data: *mut c_void) -> Gboolean {
    let view = VIEW.get();
    if !view.is_null() {
        (api().webkit_web_view_reload)(view);
    }
    G_SOURCE_CONTINUE
}

unsafe extern "C" fn log_writer(level: c_uint, fields: *const GLogField, n_fields: usize, data: *mut c_void) -> c_uint {
    let refused = std::slice::from_raw_parts(fields, n_fields).iter().any(|field| {
        !field.value.is_null()
            && CStr::from_ptr(field.key).to_bytes() == b"MESSAGE"
            && is_refusal(&CStr::from_ptr(field.value as *const c_char).to_string_lossy())
    });
    if refused {
        let mut refusals = REFUSALS.lock().unwrap();
        if too_many(&mut refusals, Instant::now()) {
            eprintln!("lumon-shell: the display refused six frames within a minute");
            std::process::exit(3);
        }
        eprintln!("lumon-shell: the display refused a frame ({} within a minute)", refusals.len());
        // the view is made again from the main loop (g_timeout_add may be called from any thread)
        if !REMAKE_PENDING.swap(true, Ordering::SeqCst) {
            (api().g_timeout_add)(200, remake, null_mut());
        }
    }
    (api().g_log_writer_standard_streams)(level, fields, n_fields, data)
}

fn main() {
    let _ = STARTED.set(Instant::now());
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = match options::parse(&args) {
        Ok(options) => options,
        Err(e) => {
            eprintln!("lumon-shell: {e}\n{}", options::USAGE);
            std::process::exit(2);
        }
    };
    // the device that set the mode stays open for the whole run, see mode.rs
    let mut refresh = 60;
    let _mode_device = options.mode.as_deref().and_then(|wanted| match mode::set(&options.card, wanted) {
        Ok((fd, hz)) => {
            refresh = hz;
            Some(fd)
        }
        Err(e) => {
            eprintln!("lumon-shell: {e}; keeping the current mode");
            None
        }
    });
    *FLIPS.lock().unwrap() = Some(flips::FlipLog::new(refresh));
    let loaded = match Api::load() {
        Ok(loaded) => loaded,
        Err(e) => {
            eprintln!("lumon-shell: {e}");
            std::process::exit(1);
        }
    };
    let _ = API.set(loaded);
    let url = CString::new(options.url.as_str()).expect("the url has no NUL byte");
    unsafe {
        let api = api();
        let display = (api.wpe_display_drm_new)();
        let mut error: *mut wpe::GError = null_mut();
        if (api.wpe_display_connect)(display, &mut error) == 0 {
            let message = if error.is_null() { "unknown error".into() } else { CStr::from_ptr((*error).message).to_string_lossy() };
            eprintln!("lumon-shell: cannot open the display: {message}");
            std::process::exit(1);
        }
        DISPLAY.set(display);
        URL.set(url.as_ptr());
        ALPHA.set(options.alpha);
        (api.g_log_set_writer_func)(log_writer, null_mut(), null_mut());
        (api.g_unix_signal_add)(libc::SIGHUP, reload, null_mut());
        let main_loop = (api.g_main_loop_new)(null_mut(), 0);
        MAIN_LOOP.set(main_loop);
        (api.g_unix_signal_add)(libc::SIGTERM, quit, null_mut());
        (api.g_unix_signal_add)(libc::SIGINT, quit, null_mut());
        make_view();
        (api.g_main_loop_run)(main_loop);
        // the view ends its web process. The display is left to the end of the process, which gives the screen back: its
        // teardown calls eglReleaseThread through libepoxy, which aborts with the Mali library (an EGL older than 1.2 to it)
        let view = VIEW.replace(null_mut());
        if !view.is_null() {
            (api.g_object_unref)(view);
        }
    }
    eprintln!("lumon-shell: ended");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_refusal_of_a_frame_is_recognised_in_the_log() {
        assert!(is_refusal("Failed to render frame: Failed to render buffer: failed to commit properties: Invalid argument"));
        assert!(!is_refusal("Failed to load resource"));
    }

    #[test]
    fn six_refusals_within_a_minute_are_too_many_and_old_ones_expire() {
        let start = Instant::now();
        let mut refusals = Vec::new();
        for i in 0..5 {
            assert!(!too_many(&mut refusals, start + Duration::from_secs(i)));
        }
        assert!(too_many(&mut refusals, start + Duration::from_secs(5)));
        let mut refusals = Vec::new();
        for i in 0..10 {
            assert!(!too_many(&mut refusals, start + Duration::from_secs(i * 20)));
        }
    }
}
