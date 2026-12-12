//! `lumon-shell`: shows one web page full screen on the display with WPE WebKit's WPE Platform API (WPE WebKit 2.54 or
//! newer, loaded at run time).
//!
//! lumon-shell --url <url> [--mode 1080p60hz | --mode 1920x1080@60] [--alpha] [--glass] [--card /dev/dri/card0]
//!
//! The buffers of the web process go to the primary plane as they are, without a copy. With `--alpha` the page background
//! is transparent, so a video plane below the page shows through it. The shell takes no input: the page gets its keys from
//! the server. SIGHUP reloads the page; SIGTERM and SIGINT end the shell, which leaves the mode as it is. When the display
//! refuses a frame (WebKit then stops presenting), the view is made again; after six refusals within a minute the shell
//! ends with status 3, so that its supervisor can start it again. Every two seconds of motion it writes a line with the
//! flips, the missed refreshes and the longest gap.
//!
//! With `--glass` (or `--glass-test`, which shows a procedural picture where the video would be) the page may report panels through the script message handler `glass`, see `glass.rs`; `control.rs`
//! decides what the shell does with them.

mod compose;
mod control;
mod egl;
mod engage;
mod flips;
mod glass;
mod mode;
mod options;
mod ring;
mod source;
mod wpe;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::{c_char, c_uint, c_void, CStr, CString};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
/// The `render_buffer` of the view class before the shell took it over (0 until then).
static ORIGINAL_RENDER: AtomicUsize = AtomicUsize::new(0);

type RenderBuffer = unsafe extern "C" fn(view: *mut c_void, buffer: *mut c_void, damage: *const c_void, n_damage: c_uint, error: *mut *mut wpe::GError) -> Gboolean;

thread_local! {
    /// The display, the view and the page, used by the callbacks of the main loop on the main thread.
    static DISPLAY: Cell<*mut c_void> = const { Cell::new(null_mut()) };
    static VIEW: Cell<*mut c_void> = const { Cell::new(null_mut()) };
    static URL: Cell<*const c_char> = const { Cell::new(std::ptr::null()) };
    static ALPHA: Cell<bool> = const { Cell::new(false) };
    static MAIN_LOOP: Cell<*mut c_void> = const { Cell::new(null_mut()) };
    static GLASS: Cell<bool> = const { Cell::new(false) };
    static GLASS_TEST: Cell<bool> = const { Cell::new(false) };
    static COMPOSER: RefCell<Option<compose::Compositor>> = const { RefCell::new(None) };
    static PASS_FAILURE: RefCell<Option<String>> = const { RefCell::new(None) };
    static CONTROL: RefCell<control::Controller> = RefCell::new(control::Controller::new());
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
    let content = if GLASS.get() { glass_content_manager() } else { null_mut() };
    let view = if content.is_null() {
        (api.g_object_new)(
            (api.webkit_web_view_get_type)(),
            c"display".as_ptr(),
            DISPLAY.get(),
            c"settings".as_ptr(),
            settings,
            std::ptr::null::<c_char>(),
        )
    } else {
        (api.g_object_new)(
            (api.webkit_web_view_get_type)(),
            c"display".as_ptr(),
            DISPLAY.get(),
            c"settings".as_ptr(),
            settings,
            c"user-content-manager".as_ptr(),
            content,
            std::ptr::null::<c_char>(),
        )
    };
    (api.g_object_unref)(settings);
    if !content.is_null() {
        (api.g_object_unref)(content);
    }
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
        if GLASS.get() && api.compose.is_some() {
            let released: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) = glass_buffer_released;
            (api.g_signal_connect_data)(
                wpe_view,
                c"buffer-released".as_ptr(),
                std::mem::transmute::<unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void), wpe::GCallback>(released),
                null_mut(),
                null_mut(),
                0,
            );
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
    if GLASS.get() {
        run_effects(CONTROL.with(|c| c.borrow_mut().page_reset(Instant::now())));
    }
}

/// The content manager of a view that offers the glass: it has the script message handler `glass`. None when WebKit refuses it.
unsafe fn glass_content_manager() -> *mut c_void {
    let api = api();
    let Some(glass) = api.glass.as_ref() else { return null_mut() };
    let manager = (glass.webkit_user_content_manager_new)();
    if (glass.webkit_user_content_manager_register_script_message_handler)(manager, c"glass".as_ptr(), std::ptr::null()) == 0 {
        eprintln!("lumon-shell: WebKit refused the script message handler glass");
        (api.g_object_unref)(manager);
        return null_mut();
    }
    let handler: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) = glass_message;
    (api.g_signal_connect_data)(
        manager,
        c"script-message-received::glass".as_ptr(),
        std::mem::transmute::<unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void), wpe::GCallback>(handler),
        null_mut(),
        null_mut(),
        0,
    );
    manager
}

/// The size of the display in px, as the view has it.
unsafe fn screen_size() -> (i32, i32) {
    let api = api();
    let view = VIEW.get();
    if !view.is_null() {
        let wpe_view = (api.webkit_web_view_get_wpe_view)(view);
        if !wpe_view.is_null() {
            let size = ((api.wpe_view_get_width)(wpe_view), (api.wpe_view_get_height)(wpe_view));
            if size.0 > 0 && size.1 > 0 {
                return size;
            }
        }
    }
    (1920, 1080)
}

/// `script-message-received::glass`: the page reports its panels.
unsafe extern "C" fn glass_message(_manager: *mut c_void, value: *mut c_void, _data: *mut c_void) {
    let Some(glass) = api().glass.as_ref() else { return };
    let text = if (glass.jsc_value_is_string)(value) != 0 { (glass.jsc_value_to_string)(value) } else { (glass.jsc_value_to_json)(value, 0) };
    if text.is_null() {
        return;
    }
    let message = CStr::from_ptr(text).to_string_lossy().into_owned();
    (glass.g_free)(text as *mut c_void);
    let effects = CONTROL.with(|c| c.borrow_mut().message(&message, screen_size(), Instant::now()));
    run_effects(effects);
}

unsafe extern "C" fn glass_tick(_data: *mut c_void) -> Gboolean {
    run_effects(CONTROL.with(|c| c.borrow_mut().tick(Instant::now())));
    G_SOURCE_CONTINUE
}

/// Does what the controller asks. The results of setting the pass up go back to it, which may ask for more.
unsafe fn run_effects(effects: Vec<control::Effect>) {
    let mut queue: VecDeque<control::Effect> = effects.into();
    while let Some(effect) = queue.pop_front() {
        match effect {
            control::Effect::Engage => {
                let result = start_pass();
                if let Err(e) = &result {
                    eprintln!("lumon-shell: the glass pass did not start: {e}");
                }
                queue.extend(CONTROL.with(|c| c.borrow_mut().engage_result(result, Instant::now())));
            }
            control::Effect::Disengage => stop_pass(),
            control::Effect::Script(script) => run_script(&script),
        }
    }
}

/// `WPEView::buffer-released`: the display lets go of a buffer; one of the output buffers of the glass pass is free again.
unsafe extern "C" fn glass_buffer_released(_view: *mut c_void, buffer: *mut c_void, _data: *mut c_void) {
    compose::buffer_released(buffer as usize);
}

/// Sets the glass pass up: the compositor, and the view class's `render_buffer` taken over once (it passes every frame to the
/// original while no pass runs).
unsafe fn start_pass() -> Result<(), String> {
    let api = api();
    let fns = api.compose.as_ref().ok_or("this WebKit lacks the buffer functions")?;
    if (fns.webkit_get_minor_version)() < 54 {
        return Err("the glass pass needs WPE WebKit 2.54".into());
    }
    let view = VIEW.get();
    let wpe_view = if view.is_null() { null_mut() } else { (api.webkit_web_view_get_wpe_view)(view) };
    if wpe_view.is_null() {
        return Err("the view has no WPE view yet".into());
    }
    let size = screen_size();
    let compositor = compose::Compositor::new((fns.wpe_view_get_display)(wpe_view), size, GLASS_TEST.get())?;
    let slot = (*(wpe_view as *const *mut u8)).add(compose::RENDER_BUFFER_OFFSET) as *mut usize;
    let hook = hooked_render_buffer as RenderBuffer as usize;
    if *slot != hook {
        if *slot == 0 {
            return Err("the view class has no render_buffer".into());
        }
        ORIGINAL_RENDER.store(*slot, Ordering::SeqCst);
        *slot = hook;
    }
    COMPOSER.with(|c| *c.borrow_mut() = Some(compositor));
    Ok(())
}

/// Takes the glass pass down; frames go to the display as they come.
unsafe fn stop_pass() {
    COMPOSER.with(|c| *c.borrow_mut() = None);
}

/// The frame of the glass pass for a page buffer; None while no pass runs.
unsafe fn compose_frame(buffer: *mut c_void) -> Option<Result<(usize, *mut c_void), String>> {
    let message = CONTROL.with(|c| c.borrow().scene().cloned())?;
    COMPOSER.with(|c| {
        let mut guard = c.try_borrow_mut().ok()?;
        let compositor = guard.as_mut()?;
        let panels = glass::to_display(&message, compositor.size());
        Some(compositor.frame(buffer, &panels, message.source == glass::Source::Video))
    })
}

/// `render_buffer` of the view while the shell has taken it over. Each frame of the page goes to the original as it is, unless
/// the glass pass runs: then the glass and the page are drawn into one of the pass's buffers and that goes to the display.
unsafe extern "C" fn hooked_render_buffer(view: *mut c_void, buffer: *mut c_void, damage: *const c_void, n_damage: c_uint, error: *mut *mut wpe::GError) -> Gboolean {
    let original: RenderBuffer = std::mem::transmute::<usize, RenderBuffer>(ORIGINAL_RENDER.load(Ordering::SeqCst));
    match compose_frame(buffer) {
        Some(Ok((slot, out))) => {
            let shown = original(view, out, std::ptr::null(), 0, error);
            if shown != 0 {
                // the page buffer has been read to the end (the pass waits for the GPU), so the web process may draw into it again
                if let Some(fns) = api().compose.as_ref() {
                    (fns.wpe_view_buffer_released)(view, buffer);
                }
            } else {
                COMPOSER.with(|c| {
                    if let Ok(c) = c.try_borrow() {
                        if let Some(c) = c.as_ref() {
                            c.abandon(slot);
                        }
                    }
                });
            }
            shown
        }
        Some(Err(reason)) => {
            eprintln!("lumon-shell: the glass frame failed: {reason}; the page goes to the display as it is");
            PASS_FAILURE.with(|f| *f.borrow_mut() = Some(reason));
            (api().g_timeout_add)(0, pass_failed, null_mut());
            original(view, buffer, damage, n_damage, error)
        }
        None => original(view, buffer, damage, n_damage, error),
    }
}

unsafe extern "C" fn pass_failed(_data: *mut c_void) -> Gboolean {
    if let Some(reason) = PASS_FAILURE.with(|f| f.borrow_mut().take()) {
        run_effects(CONTROL.with(|c| c.borrow_mut().pass_failed(&reason, Instant::now())));
    }
    G_SOURCE_REMOVE
}

unsafe fn run_script(script: &str) {
    let (Some(glass), Ok(script)) = (api().glass.as_ref(), CString::new(script)) else { return };
    let view = VIEW.get();
    if !view.is_null() {
        (glass.webkit_web_view_evaluate_javascript)(view, script.as_ptr(), -1, std::ptr::null(), std::ptr::null(), null_mut(), null_mut(), null_mut());
    }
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
    if GLASS.get() {
        run_effects(CONTROL.with(|c| c.borrow_mut().page_reset(Instant::now())));
    }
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
        GLASS_TEST.set(options.glass_test);
        if options.glass {
            if api.glass.is_some() {
                GLASS.set(true);
                (api.g_timeout_add)(250, glass_tick, null_mut());
            } else {
                eprintln!("lumon-shell: --glass given, but this WebKit lacks the functions of the protocol");
            }
        }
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
