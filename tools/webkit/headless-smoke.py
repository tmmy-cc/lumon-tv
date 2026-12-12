#!/usr/bin/env python3
"""Loads a page in the patched WPE WebKit on its headless platform and writes the last frame as raw BGRA to a file. Used for the smoke test of
the lumon-glass filter where there is no display: in the Nix container with Mesa's software GL (tools/webkit/smoke-in-container.sh).
Usage: headless-smoke.py <url> <seconds> <out.raw> [width height]
Needs LD_LIBRARY_PATH to hold the libraries of the closure (libWPEWebKit-2.0.so.1, glib, gobject)."""
import ctypes as C
import sys

url, seconds, out = sys.argv[1], int(sys.argv[2]), sys.argv[3]
width, height = (int(sys.argv[4]), int(sys.argv[5])) if len(sys.argv) > 5 else (1920, 1080)

glib = C.CDLL("libglib-2.0.so.0")
gobject = C.CDLL("libgobject-2.0.so.0")
wk = C.CDLL("libWPEWebKit-2.0.so.1")
vp = C.c_void_p

for fn, restype in [(wk.wpe_display_headless_new, vp), (wk.webkit_settings_new, vp), (wk.webkit_web_view_get_type, C.c_size_t),
                    (wk.webkit_web_view_get_wpe_view, vp), (wk.wpe_view_get_toplevel, vp), (wk.wpe_buffer_import_to_pixels, vp),
                    (gobject.g_object_new, vp), (glib.g_main_loop_new, vp), (glib.g_bytes_get_data, vp), (wk.wpe_buffer_get_width, C.c_int),
                    (wk.wpe_buffer_get_height, C.c_int)]:
    fn.restype = restype

display = wk.wpe_display_headless_new()
error = vp()
if not wk.wpe_display_connect(vp(display), C.byref(error)):
    sys.exit("cannot connect the headless display")
settings = wk.webkit_settings_new()
view = gobject.g_object_new(C.c_size_t(wk.webkit_web_view_get_type()), b"display", vp(display), b"settings", vp(settings), None)
wpe_view = wk.webkit_web_view_get_wpe_view(vp(view))
toplevel = wk.wpe_view_get_toplevel(vp(wpe_view))
wk.wpe_toplevel_resize(vp(toplevel), width, height)
wk.wpe_view_set_visible(vp(wpe_view), 1)
wk.wpe_view_map(vp(wpe_view))

frames = [0]
last = {}


@C.CFUNCTYPE(None, vp, vp, vp)
def buffer_rendered(_view, buffer, _data):
    frames[0] += 1
    w, h = wk.wpe_buffer_get_width(vp(buffer)), wk.wpe_buffer_get_height(vp(buffer))
    if (w, h) != (width, height):
        return
    err = vp()
    pixels = wk.wpe_buffer_import_to_pixels(vp(buffer), C.byref(err))
    if pixels:
        size = C.c_size_t()
        data = glib.g_bytes_get_data(vp(pixels), C.byref(size))
        last["bytes"] = C.string_at(data, size.value)
        last["size"] = (w, h)


gobject.g_signal_connect_data(vp(wpe_view), b"buffer-rendered", buffer_rendered, None, None, 0)
wk.webkit_web_view_load_uri(vp(view), url.encode())

@C.CFUNCTYPE(None, vp, C.c_int, vp)
def terminated(_view, reason, _data):
    print("web process terminated, reason", reason, flush=True)


gobject.g_signal_connect_data(vp(view), b"web-process-terminated", terminated, None, None, 0)

loop = glib.g_main_loop_new(None, 0)


@C.CFUNCTYPE(C.c_int, vp)
def stop(_data):
    glib.g_main_loop_quit(vp(loop))
    return 0


glib.g_timeout_add(seconds * 1000, stop, None)
glib.g_main_loop_run(vp(loop))
print(f"frames {frames[0]}, last {last.get('size')}, view {wk.wpe_view_get_width(vp(wpe_view))}x{wk.wpe_view_get_height(vp(wpe_view))}, loading {wk.webkit_web_view_is_loading(vp(view))}")
if "bytes" not in last:
    sys.exit("no frame of the wanted size")
open(out, "wb").write(last["bytes"])
