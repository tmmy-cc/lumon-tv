//! The glass pass in the presentation path of the view: takes over `render_buffer` of the view class, composes the frames
//! while panels are visible, and recomposes with the held page buffer when a new video picture arrives while the page is still.
//!
//! The page buffer of the last composed frame is held (not released to the web process) until the next composed frame
//! replaces it, the way the display holds the buffer of the normal path until the next flip. The extra commit of a new
//! video picture draws that buffer again; its flip must not look like a frame of the page to WebKit, so the handlers of
//! `buffer-rendered` are blocked from the commit until the idle after its flip (`gate.rs` keeps page frames out meanwhile).

use crate::compose::{self, Compositor, SourceKind};
use crate::gate::{page_is_idle, Gate};
use crate::stats::Stats;
use crate::{api, glass, run_effects, CONTROL, GLASS_SOURCE, REMAKE_PENDING, VIEW};
use crate::wpe::{GError, Gboolean, G_SOURCE_CONTINUE, G_SOURCE_REMOVE};
use std::cell::{Cell, RefCell};
use std::ffi::{c_uint, c_void};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The `render_buffer` of the view class before the shell took it over (0 until then).
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

type RenderBuffer = unsafe extern "C" fn(view: *mut c_void, buffer: *mut c_void, damage: *const c_void, n_damage: c_uint, error: *mut *mut GError) -> Gboolean;

/// How often the shell looks for a new video picture while the pass runs.
const TICK_MS: c_uint = 6;
/// An extra commit whose flip is not seen within this time is taken as done.
const EXTRA_TIMEOUT: Duration = Duration::from_millis(250);
const SIGNAL_MATCH_ID: c_uint = 1;

thread_local! {
    static COMPOSER: RefCell<Option<Compositor>> = const { RefCell::new(None) };
    static GATE: RefCell<Gate> = RefCell::new(Gate::new());
    static FAILURE: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The view and the page buffer of the last composed frame.
    static HELD: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    static EXTRA_SINCE: Cell<Option<Instant>> = const { Cell::new(None) };
    static BLOCKED_SIGNAL: Cell<c_uint> = const { Cell::new(0) };
    /// The page buffer that went to the display last (as it is or under the glass): the source of a snapshot.
    static LAST_PAGE: Cell<usize> = const { Cell::new(0) };
    static ON_COMMIT: Cell<Option<Instant>> = const { Cell::new(None) };
    static DETECTED: Cell<Option<Instant>> = const { Cell::new(None) };
    static LAST_SAMPLE: Cell<Option<Instant>> = const { Cell::new(None) };
    static LAST_COMMIT: Cell<Option<Instant>> = const { Cell::new(None) };
    static STATS: RefCell<Stats> = RefCell::new(Stats::default());
    static TICKING: Cell<bool> = const { Cell::new(false) };
}

fn debug() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LUMEN_GLASS_DEBUG").is_some())
}

unsafe fn original() -> RenderBuffer {
    std::mem::transmute::<usize, RenderBuffer>(ORIGINAL.load(Ordering::SeqCst))
}

/// Sets the pass up, takes over `render_buffer` of the view class once and starts the look for video pictures.
pub unsafe fn start() -> Result<(), String> {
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
    let compositor = Compositor::new((fns.wpe_view_get_display)(wpe_view), crate::screen_size(), GLASS_SOURCE.get())?;
    let slot = render_buffer_slot(wpe_view)?;
    let hook = hooked_render_buffer as RenderBuffer as usize;
    if *slot != hook {
        if *slot == 0 {
            return Err("the view class has no render_buffer".into());
        }
        ORIGINAL.store(*slot, Ordering::SeqCst);
        *slot = hook;
    }
    GATE.with(|g| g.borrow_mut().reset());
    EXTRA_SINCE.set(None);
    COMPOSER.with(|c| *c.borrow_mut() = Some(compositor));
    if !TICKING.replace(true) {
        (api.g_timeout_add)(2000, log_stats, null_mut());
        if GLASS_SOURCE.get() != SourceKind::None {
            (api.g_timeout_add)(TICK_MS, video_tick, null_mut());
        }
    }
    Ok(())
}

/// The address of `render_buffer` in the class of the view. The offset follows from the size of `GObjectClass` and is checked
/// against the size of `WPEViewClass` that GLib reports, so a different layout is refused.
unsafe fn render_buffer_slot(wpe_view: *mut c_void) -> Result<*mut usize, String> {
    let fns = api().compose.as_ref().expect("checked by the caller");
    let size_of = |type_: usize| {
        let mut q = crate::wpe::GTypeQuery::default();
        (fns.g_type_query)(type_, &mut q);
        q.class_size as usize
    };
    let class = *(wpe_view as *const *mut u8);
    let view_type = *(class as *const usize);
    let object_class = size_of(80); // G_TYPE_OBJECT, the fundamental type 20 << 2
    let wpe_view_type = (fns.g_type_parent)(view_type);
    let offset = compose::render_buffer_offset(object_class);
    let expected = compose::view_class_size(offset);
    if object_class == 0 || wpe_view_type == 0 || size_of(wpe_view_type) != expected {
        return Err(format!("the layout of WPEViewClass is not the known one (GObjectClass {object_class} bytes, WPEViewClass {} bytes, expected {expected})", size_of(wpe_view_type)));
    }
    Ok(class.add(offset) as *mut usize)
}

/// Takes the pass down: the held page buffer goes back to the web process and frames reach the display as they come.
pub unsafe fn stop() {
    unblock();
    EXTRA_SINCE.set(None);
    GATE.with(|g| g.borrow_mut().reset());
    release_held();
    COMPOSER.with(|c| *c.borrow_mut() = None);
}

/// The view is going away: its held buffer is not released into it.
pub fn forget_held() {
    LAST_PAGE.set(0);
    HELD.set((0, 0));
}

unsafe fn release_held() {
    let (view, buffer) = HELD.replace((0, 0));
    if view != 0 {
        if let Some(fns) = api().compose.as_ref() {
            (fns.wpe_view_buffer_released)(view as *mut c_void, buffer as *mut c_void);
        }
    }
}

/// The page buffer of a composed frame is held and the one before it is given back.
unsafe fn hold(view: *mut c_void, buffer: *mut c_void) {
    let (old_view, old) = HELD.replace((view as usize, buffer as usize));
    if old != 0 && old != buffer as usize {
        if let Some(fns) = api().compose.as_ref() {
            (fns.wpe_view_buffer_released)(old_view as *mut c_void, old as *mut c_void);
        }
    }
}

fn commit_made_extra() {
    if let Some(t) = DETECTED.take() {
        ON_COMMIT.set(Some(t));
    }
    LAST_COMMIT.set(Some(Instant::now()));
}

fn commit_made() {
    if let Some(t) = DETECTED.take() {
        ON_COMMIT.set(Some(t));
    }
    GATE.with(|g| g.borrow_mut().committed());
    LAST_COMMIT.set(Some(Instant::now()));
}

/// `WPEView::buffer-rendered` (not blocked): the display flipped to the commit of the page.
pub unsafe fn flipped() {
    if let Some(t) = ON_COMMIT.take() {
        STATS.with(|s| s.borrow_mut().picture_to_flip(t.elapsed()));
    }
    if debug() {
        eprintln!("lumon-shell: debug: rendered (unblocked)");
    }
    GATE.with(|g| g.borrow_mut().flipped());
}

/// `WPEView::buffer-released`: the display lets go of a buffer. An output buffer of the pass is free again, and while an extra
/// commit runs this is its flip (WPE emits the release before the rendered signal), which ends in an idle call.
pub unsafe extern "C" fn released(_view: *mut c_void, buffer: *mut c_void, _data: *mut c_void) {
    if debug() {
        eprintln!("lumon-shell: debug: released {:p} extra_running={}", buffer, GATE.with(|g| g.borrow().extra_running()));
    }
    compose::buffer_released(buffer as usize);
    if GATE.with(|g| g.borrow().extra_running()) {
        if let Some(fns) = api().compose.as_ref() {
            (fns.g_idle_add)(finish_extra, null_mut());
        }
    }
}

unsafe fn rendered_signal(view: *mut c_void) -> c_uint {
    let fns = api().compose.as_ref().expect("the pass runs with the buffer functions");
    let view_type = **(view as *const *const usize);
    (fns.g_signal_lookup)(c"buffer-rendered".as_ptr(), view_type)
}

unsafe fn block(view: *mut c_void) {
    let fns = api().compose.as_ref().expect("the pass runs with the buffer functions");
    let id = rendered_signal(view);
    (fns.g_signal_handlers_block_matched)(view, SIGNAL_MATCH_ID, id, 0, null_mut(), null_mut(), null_mut());
    BLOCKED_SIGNAL.set(id);
}

unsafe fn unblock() {
    let id = BLOCKED_SIGNAL.replace(0);
    let view = VIEW.get();
    if id != 0 && !view.is_null() {
        let wpe_view = (api().webkit_web_view_get_wpe_view)(view);
        if !wpe_view.is_null() {
            let fns = api().compose.as_ref().expect("the pass runs with the buffer functions");
            (fns.g_signal_handlers_unblock_matched)(wpe_view, SIGNAL_MATCH_ID, id, 0, null_mut(), null_mut(), null_mut());
        }
    }
}

/// The idle after the flip of an extra commit: the rendered signal has gone by, the handlers listen again, and a page frame
/// that arrived meanwhile is presented.
unsafe extern "C" fn finish_extra(_data: *mut c_void) -> Gboolean {
    if !GATE.with(|g| g.borrow().extra_running()) {
        EXTRA_SINCE.set(None);
        return G_SOURCE_REMOVE;
    }
    unblock();
    EXTRA_SINCE.set(None);
    if debug() {
        eprintln!("lumon-shell: debug: extra commit finished");
    }
    if let Some(t) = ON_COMMIT.take() {
        STATS.with(|s| s.borrow_mut().picture_to_flip(t.elapsed()));
    }
    if let Some(buffer) = GATE.with(|g| g.borrow_mut().extra_done()) {
        let wpe_view = (api().webkit_web_view_get_wpe_view)(VIEW.get());
        if !wpe_view.is_null() && present(wpe_view, buffer as *mut c_void, std::ptr::null(), 0, null_mut()) == 0 {
            // WebKit was told this frame went to the display and waits for its flip: the view is made again
            eprintln!("lumon-shell: a deferred page frame was refused");
            if !REMAKE_PENDING.swap(true, Ordering::SeqCst) {
                (api().g_timeout_add)(200, crate::remake, null_mut());
            }
        }
    }
    G_SOURCE_REMOVE
}

/// The frame of the glass pass for a page buffer; None while no pass runs or no panel is on the scene.
unsafe fn compose_frame(buffer: *mut c_void) -> Option<Result<(usize, *mut c_void), String>> {
    let message = CONTROL.with(|c| c.borrow().scene().cloned())?;
    COMPOSER.with(|c| {
        let mut guard = c.try_borrow_mut().ok()?;
        let compositor = guard.as_mut()?;
        let panels = glass::to_display(&message, compositor.size(), Instant::now());
        if panels.is_empty() && glass::osd_alpha(&message, Instant::now()) <= 0.004 {
            // the pass is up but nothing is on the glass: the page buffer goes to the display as it is
            return None;
        }
        if debug() {
            thread_local!(static LAST: Cell<usize> = const { Cell::new(usize::MAX) });
            if LAST.replace(panels.len()) != panels.len() {
                let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
                eprintln!("lumon-shell: debug: composing a page frame with {} panels (backdrop {:?}) at {t:.3}", panels.len(), backdrop_of(&message));
            }
        }
        if debug() {
            if let Some(f) = panels.first() {
                let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
                eprintln!("lumon-shell: debug: frame t={t:.3} n={} y={} h={} a={:.2}", panels.len(), f.rect.y, f.rect.h, f.alpha);
            }
        }
        compositor.osd = if message.source == glass::Source::Video { glass::osd_alpha(&message, Instant::now()) } else { 0.0 };
        let frame = compositor.frame(buffer, &panels, backdrop_of(&message));
        let parts = compositor.parts;
        STATS.with(|s| s.borrow_mut().parts(None, parts.layer, Some(parts.blit)));
        Some(frame)
    })
}

/// What the glass of a message shows: the snapshot of the page only once the page was told that the shell holds it.
fn backdrop_of(message: &glass::Message) -> compose::Backdrop {
    match message.source {
        glass::Source::None => compose::Backdrop::None,
        glass::Source::Video => compose::Backdrop::Video,
        glass::Source::Page if CONTROL.with(|c| c.borrow().snapshot_ready()) => compose::Backdrop::Page(message.scrim),
        glass::Source::Page => compose::Backdrop::None,
    }
}

/// Presents one page buffer: composed when the pass runs, as it is otherwise or when the pass fails.
unsafe fn present(view: *mut c_void, buffer: *mut c_void, damage: *const c_void, n_damage: c_uint, error: *mut *mut GError) -> Gboolean {
    let original = original();
    let began = Instant::now();
    // a snapshot that the page waits for is taken from the first page frame that comes: no commit has to be outstanding for that
    if let Some(id) = CONTROL.with(|c| c.borrow().snapshot_wanted()) {
        take_snapshot(buffer, id);
    }
    let result = compose_frame(buffer);
    match result {
        Some(Ok((slot, out))) => {
            let shown = original(view, out, std::ptr::null(), 0, error);
            if shown != 0 {
                commit_made();
                LAST_PAGE.set(buffer as usize);
                hold(view, buffer);
                STATS.with(|s| s.borrow_mut().page(began.elapsed()));
                refresh_layer();
            } else {
                STATS.with(|s| s.borrow_mut().refused());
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
            FAILURE.with(|f| *f.borrow_mut() = Some(reason));
            (api().g_timeout_add)(0, pass_failed, null_mut());
            let shown = original(view, buffer, damage, n_damage, error);
            if shown != 0 {
                commit_made();
                LAST_PAGE.set(buffer as usize);
            }
            shown
        }
        None => {
            let shown = original(view, buffer, damage, n_damage, error);
            if shown != 0 {
                commit_made();
                LAST_PAGE.set(buffer as usize);
                // the page buffer of the last composed frame is not needed any more
                release_held();
            }
            shown
        }
    }
}

/// `render_buffer` of the view while the shell has taken it over.
unsafe extern "C" fn hooked_render_buffer(view: *mut c_void, buffer: *mut c_void, damage: *const c_void, n_damage: c_uint, error: *mut *mut GError) -> Gboolean {
    if !GATE.with(|g| g.borrow_mut().page_frame(buffer as usize)) {
        if debug() {
            eprintln!("lumon-shell: debug: page frame {:p} deferred", buffer);
        }
        STATS.with(|s| s.borrow_mut().deferred());
        return 1;
    }
    present(view, buffer, damage, n_damage, error)
}

unsafe extern "C" fn pass_failed(_data: *mut c_void) -> Gboolean {
    if let Some(reason) = FAILURE.with(|f| f.borrow_mut().take()) {
        run_effects(CONTROL.with(|c| c.borrow_mut().pass_failed(&reason, Instant::now())));
    }
    G_SOURCE_REMOVE
}

/// Polls the video and draws the glass again when something changed, so that the next frame of the page finds the layer ready.
/// Called after a commit, while the display waits for its flip.
unsafe fn refresh_layer() -> Option<Result<bool, String>> {
    let message = CONTROL.with(|c| c.borrow().scene().cloned())?;
    COMPOSER.with(|c| {
        let mut guard = c.try_borrow_mut().ok()?;
        let compositor = guard.as_mut()?;
        let panels = glass::to_display(&message, compositor.size(), Instant::now());
        let result = compositor.refresh(&panels, backdrop_of(&message));
        let parts = compositor.refresh_parts;
        if parts.video.is_some() {
            DETECTED.set(Some(Instant::now()));
        }
        STATS.with(|s| s.borrow_mut().parts(parts.video, parts.layer, None));
        Some(result)
    })
}

/// Copies the last page buffer into the snapshot when the page asked for one and the display has flipped to that buffer (the GPU is
/// done with it). A snapshot that waits too long is given up.
unsafe fn serve_snapshot() {
    let now = Instant::now();
    let Some(id) = CONTROL.with(|c| c.borrow().snapshot_wanted()) else { return };
    let page = LAST_PAGE.get();
    if page != 0 && GATE.with(|g| g.borrow().idle()) {
        take_snapshot(page as *mut c_void, id);
        return;
    }
    let effects = CONTROL.with(|c| c.borrow_mut().snapshot_expire(now));
    if !effects.is_empty() {
        run_effects(effects);
    }
}

/// Copies a page buffer into the snapshot and tells the page.
unsafe fn take_snapshot(page: *mut c_void, id: u64) {
    let began = Instant::now();
    let result = COMPOSER.with(|c| c.try_borrow_mut().ok().and_then(|mut c| c.as_mut().map(|c| c.snapshot(page))));
    if debug() {
        eprintln!("lumon-shell: glass snapshot copy took {:.1} ms", began.elapsed().as_secs_f64() * 1000.0);
    }
    let effects = match result {
        Some(Ok(())) => CONTROL.with(|c| c.borrow_mut().snapshot_taken(id)),
        Some(Err(e)) => {
            eprintln!("lumon-shell: the snapshot of the page failed: {e}");
            CONTROL.with(|c| c.borrow_mut().snapshot_failed(&e))
        }
        None => return,
    };
    run_effects(effects);
}

/// Every 50 ms while a scene is up: how far the picture of the glass is behind the video layer.
fn sample_lag() {
    if HELD.get().1 == 0 || LAST_SAMPLE.get().is_some_and(|t| t.elapsed() < Duration::from_millis(50)) || CONTROL.with(|c| c.borrow().scene().is_none()) {
        return;
    }
    LAST_SAMPLE.set(Some(Instant::now()));
    if let Some(us) = COMPOSER.with(|c| c.try_borrow().ok().and_then(|c| c.as_ref().and_then(|c| c.behind_us()))) {
        STATS.with(|s| s.borrow_mut().behind(us));
    }
}

/// Every two seconds while the pass runs: the counters of the pass.
unsafe extern "C" fn log_stats(_data: *mut c_void) -> Gboolean {
    if COMPOSER.with(|c| c.try_borrow().map_or(false, |c| c.is_none())) {
        return G_SOURCE_REMOVE;
    }
    if let Some(line) = STATS.with(|s| s.borrow_mut().take_line()) {
        eprintln!("{line}");
    }
    G_SOURCE_CONTINUE
}

/// Every few milliseconds: a new video picture while the page is still gets a commit of its own.
unsafe extern "C" fn video_tick(_data: *mut c_void) -> Gboolean {
    if COMPOSER.with(|c| c.try_borrow().map_or(true, |c| c.is_none())) {
        TICKING.set(false);
        return G_SOURCE_REMOVE;
    }
    sample_lag();
    serve_snapshot();
    if let Some(since) = EXTRA_SINCE.get() {
        if since.elapsed() > EXTRA_TIMEOUT {
            eprintln!("lumon-shell: the flip of an extra glass commit was not seen; going on");
            finish_extra(null_mut());
        }
        return G_SOURCE_CONTINUE;
    }
    let (view, held) = HELD.get();
    if held == 0 || !GATE.with(|g| g.borrow().can_extra()) {
        return G_SOURCE_CONTINUE;
    }
    if CONTROL.with(|c| c.borrow().scene().is_none()) || !page_is_idle(LAST_COMMIT.get(), Instant::now()) {
        return G_SOURCE_CONTINUE;
    }
    let pending = COMPOSER.with(|c| c.try_borrow().ok().and_then(|c| c.as_ref().map(|c| c.layer_pending()))).unwrap_or(false);
    if !pending {
        match refresh_layer() {
            Some(Ok(true)) => STATS.with(|s| s.borrow_mut().new_picture()),
            Some(Err(e)) => {
                eprintln!("lumon-shell: polling the video failed: {e}");
                return G_SOURCE_CONTINUE;
            }
            _ => return G_SOURCE_CONTINUE,
        }
    }
    let began = Instant::now();
    match compose_frame(held as *mut c_void) {
        Some(Ok((slot, out))) => {
            block(view as *mut c_void);
            GATE.with(|g| g.borrow_mut().begin_extra());
            commit_made_extra();
            EXTRA_SINCE.set(Some(Instant::now()));
            let shown = original()(view as *mut c_void, out, std::ptr::null(), 0, null_mut());
            if debug() {
                eprintln!("lumon-shell: debug: extra commit {:p} -> {shown}", out);
            }
            if shown != 0 {
                STATS.with(|s| s.borrow_mut().video(began.elapsed()));
            }
            if shown == 0 {
                STATS.with(|s| s.borrow_mut().refused());
                unblock();
                GATE.with(|g| g.borrow_mut().reset());
                EXTRA_SINCE.set(None);
                COMPOSER.with(|c| {
                    if let Ok(c) = c.try_borrow() {
                        if let Some(c) = c.as_ref() {
                            c.abandon(slot);
                        }
                    }
                });
                eprintln!("lumon-shell: the display refused an extra glass commit");
            }
        }
        Some(Err(reason)) => {
            eprintln!("lumon-shell: the glass frame failed: {reason}");
            FAILURE.with(|f| *f.borrow_mut() = Some(reason));
            (api().g_timeout_add)(0, pass_failed, null_mut());
        }
        None => {}
    }
    G_SOURCE_CONTINUE
}
