//! Sets the display mode before WebKit opens the display: the DRM platform of WPE keeps the mode it finds on the CRTC.
//!
//! The mode is set with the legacy modeset call and a black dumb buffer, then the device gives up the DRM master so that
//! WebKit can take it. The device stays open, because the kernel switches the CRTC off when the buffer on it goes away;
//! WebKit's first frame replaces the buffer.

use libloading::Library;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::os::fd::OwnedFd;

/// `drmModeModeInfo`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ModeInfo {
    clock: u32,
    hdisplay: u16,
    hsync_start: u16,
    hsync_end: u16,
    htotal: u16,
    hskew: u16,
    vdisplay: u16,
    vsync_start: u16,
    vsync_end: u16,
    vtotal: u16,
    vscan: u16,
    vrefresh: u32,
    flags: u32,
    kind: u32,
    name: [c_char; 32],
}

impl ModeInfo {
    fn name(&self) -> String {
        unsafe { CStr::from_ptr(self.name.as_ptr()) }.to_string_lossy().into_owned()
    }
}

/// `drmModeRes`, up to the connectors.
#[repr(C)]
struct Resources {
    count_fbs: c_int,
    fbs: *mut u32,
    count_crtcs: c_int,
    crtcs: *mut u32,
    count_connectors: c_int,
    connectors: *mut u32,
}

/// `drmModeConnector`, up to the encoders.
#[repr(C)]
struct Connector {
    connector_id: u32,
    encoder_id: u32,
    connector_type: u32,
    connector_type_id: u32,
    connection: u32,
    mm_width: u32,
    mm_height: u32,
    subpixel: u32,
    count_modes: c_int,
    modes: *mut ModeInfo,
}

/// `drmModeEncoder`, up to the CRTC.
#[repr(C)]
struct Encoder {
    encoder_id: u32,
    encoder_type: u32,
    crtc_id: u32,
}

/// `struct drm_mode_create_dumb`.
#[repr(C)]
#[derive(Default)]
struct CreateDumb {
    height: u32,
    width: u32,
    bpp: u32,
    flags: u32,
    handle: u32,
    pitch: u32,
    size: u64,
}

/// `drmModeObjectProperties`.
#[repr(C)]
struct ObjectProperties {
    count_props: u32,
    props: *mut u32,
    prop_values: *mut u64,
}

/// `drmModePropertyRes` prefix up to `name`.
#[repr(C)]
struct PropertyRes {
    prop_id: u32,
    flags: u32,
    name: [c_char; 32],
}

const DRM_MODE_OBJECT_CONNECTOR: u32 = 0xC0C0_C0C0;
const DRM_MODE_CONNECTED: u32 = 1;

/// Whether the 1000/1001 fractional refresh-rate policy should be enabled for `vrefresh`.
/// Film modes (24 Hz -> 23.976 Hz) default to fractional unless `LUMON_FRAC_RATE=0`; other modes follow `LUMON_FRAC_RATE=1`.
pub fn want_frac_rate(vrefresh: u32, env_override: Option<&str>) -> bool {
    match env_override {
        Some("1") => matches!(vrefresh, 24 | 30 | 60),
        Some("0") => false,
        _ => vrefresh == 24,
    }
}

/// Sets the Amlogic `FRAC_RATE_POLICY` DRM connector property (with sysfs fallback) before modeset.
unsafe fn set_frac_rate_policy(drm: &Library, fd: c_int, connector_id: u32, enabled: bool) {
    let val = u64::from(enabled);
    let mut set_via_drm = false;
    if let (Ok(get_props), Ok(free_props), Ok(get_prop), Ok(free_prop), Ok(set_prop)) = (
        drm.get::<unsafe extern "C" fn(c_int, u32, u32) -> *mut ObjectProperties>(b"drmModeObjectGetProperties\0"),
        drm.get::<unsafe extern "C" fn(*mut ObjectProperties)>(b"drmModeFreeObjectProperties\0"),
        drm.get::<unsafe extern "C" fn(c_int, u32) -> *mut PropertyRes>(b"drmModeGetProperty\0"),
        drm.get::<unsafe extern "C" fn(*mut PropertyRes)>(b"drmModeFreeProperty\0"),
        drm.get::<unsafe extern "C" fn(c_int, u32, u32, u64) -> c_int>(b"drmModeConnectorSetProperty\0"),
    ) {
        let props = get_props(fd, connector_id, DRM_MODE_OBJECT_CONNECTOR);
        if !props.is_null() {
            for i in 0..(*props).count_props as usize {
                let prop_id = *(*props).props.add(i);
                let prop = get_prop(fd, prop_id);
                if !prop.is_null() {
                    let name = CStr::from_ptr((*prop).name.as_ptr()).to_string_lossy();
                    if name == "FRAC_RATE_POLICY" {
                        set_via_drm = set_prop(fd, connector_id, prop_id, val) == 0;
                    }
                    free_prop(prop);
                    if set_via_drm {
                        break;
                    }
                }
            }
            free_props(props);
        }
    }
    if !set_via_drm {
        let _ = std::fs::write("/sys/class/amhdmitx/amhdmitx0/frac_rate_policy", if enabled { "1" } else { "0" });
    }
}
/// `DRM_IOCTL_MODE_CREATE_DUMB` = `_IOWR('d', 0xB2, struct drm_mode_create_dumb)`.
const IOCTL_CREATE_DUMB: u64 = (3 << 30) | ((std::mem::size_of::<CreateDumb>() as u64) << 16) | (0x64 << 8) | 0xB2;

/// The mode the argument names: Amlogic's own names (`1080p60hz`) or `WIDTHxHEIGHT[@HZ]`.
pub fn matches(mode: &ModeInfo, wanted: &str) -> bool {
    if mode.name() == wanted {
        return true;
    }
    let (size, hz) = wanted.split_once('@').map_or((wanted, None), |(s, h)| (s, h.parse::<u32>().ok()));
    let Some((w, h)) = size.split_once('x') else { return false };
    let (Ok(w), Ok(h)) = (w.parse::<u16>(), h.parse::<u16>()) else { return false };
    mode.hdisplay == w && mode.vdisplay == h && hz.is_none_or(|hz| mode.vrefresh == hz)
}

/// Sets `wanted` on the first connected connector. Returns the open device, which must stay open while the shell runs, and
/// the refresh rate of the mode.
pub fn set(card: &str, wanted: &str) -> Result<(OwnedFd, u32), String> {
    unsafe {
        let drm = Library::new("libdrm.so.2").map_err(|e| format!("libdrm.so.2: {e}"))?;
        let get_resources: libloading::Symbol<unsafe extern "C" fn(c_int) -> *mut Resources> = drm.get(b"drmModeGetResources\0").map_err(|e| e.to_string())?;
        let free_resources: libloading::Symbol<unsafe extern "C" fn(*mut Resources)> = drm.get(b"drmModeFreeResources\0").map_err(|e| e.to_string())?;
        let get_connector: libloading::Symbol<unsafe extern "C" fn(c_int, u32) -> *mut Connector> = drm.get(b"drmModeGetConnector\0").map_err(|e| e.to_string())?;
        let free_connector: libloading::Symbol<unsafe extern "C" fn(*mut Connector)> = drm.get(b"drmModeFreeConnector\0").map_err(|e| e.to_string())?;
        let get_encoder: libloading::Symbol<unsafe extern "C" fn(c_int, u32) -> *mut Encoder> = drm.get(b"drmModeGetEncoder\0").map_err(|e| e.to_string())?;
        let free_encoder: libloading::Symbol<unsafe extern "C" fn(*mut Encoder)> = drm.get(b"drmModeFreeEncoder\0").map_err(|e| e.to_string())?;
        let add_fb: libloading::Symbol<unsafe extern "C" fn(c_int, u32, u32, u8, u8, u32, u32, *mut u32) -> c_int> = drm.get(b"drmModeAddFB\0").map_err(|e| e.to_string())?;
        let set_crtc: libloading::Symbol<unsafe extern "C" fn(c_int, u32, u32, u32, u32, *const u32, c_int, *const ModeInfo) -> c_int> =
            drm.get(b"drmModeSetCrtc\0").map_err(|e| e.to_string())?;
        let ioctl: libloading::Symbol<unsafe extern "C" fn(c_int, u64, *mut c_void) -> c_int> = drm.get(b"drmIoctl\0").map_err(|e| e.to_string())?;
        let drop_master: libloading::Symbol<unsafe extern "C" fn(c_int) -> c_int> = drm.get(b"drmDropMaster\0").map_err(|e| e.to_string())?;

        let file = std::fs::OpenOptions::new().read(true).write(true).open(card).map_err(|e| format!("{card}: {e}"))?;
        let fd: OwnedFd = file.into();
        let raw = std::os::fd::AsRawFd::as_raw_fd(&fd);
        let resources = get_resources(raw);
        if resources.is_null() {
            return Err(format!("{card} has no mode resources"));
        }
        let mut offered = Vec::new();
        let mut result = Err(String::new());
        let mut refresh = 60;
        for i in 0..(*resources).count_connectors as usize {
            let connector = get_connector(raw, *(*resources).connectors.add(i));
            if connector.is_null() {
                continue;
            }
            if (*connector).connection == DRM_MODE_CONNECTED && (*connector).encoder_id != 0 && result.is_err() {
                let modes = std::slice::from_raw_parts((*connector).modes, (*connector).count_modes.max(0) as usize);
                offered.extend(modes.iter().map(ModeInfo::name));
                if let Some(mode) = modes.iter().find(|m| matches(m, wanted)) {
                    let encoder = get_encoder(raw, (*connector).encoder_id);
                    if !encoder.is_null() {
                        let mut dumb = CreateDumb { width: mode.hdisplay as u32, height: mode.vdisplay as u32, bpp: 32, ..Default::default() };
                        let mut fb = 0u32;
                        let id = (*connector).connector_id;
                        let frac_env = std::env::var("LUMON_FRAC_RATE").ok();
                        set_frac_rate_policy(&drm, raw, id, want_frac_rate(mode.vrefresh, frac_env.as_deref()));
                        result = if ioctl(raw, IOCTL_CREATE_DUMB, &mut dumb as *mut CreateDumb as *mut c_void) != 0 {
                            Err("cannot create a buffer for the mode".to_string())
                        } else if add_fb(raw, dumb.width, dumb.height, 24, 32, dumb.pitch, dumb.handle, &mut fb) != 0 {
                            Err("cannot add the buffer for the mode".to_string())
                        } else if set_crtc(raw, (*encoder).crtc_id, fb, 0, 0, &id, 1, mode) != 0 {
                            Err(format!("the display refused the mode {}", mode.name()))
                        } else {
                            refresh = mode.vrefresh;
                            Ok(())
                        };
                        free_encoder(encoder);
                    }
                }
            }
            free_connector(connector);
        }
        free_resources(resources);
        match result {
            Ok(()) => {
                drop_master(raw);
                Ok((fd, refresh))
            }
            Err(e) if e.is_empty() => {
                drop(fd);
                Err(format!("the display has no mode {wanted}; it offers {}", offered.join(", ")))
            }
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(name: &str, w: u16, h: u16, hz: u32) -> ModeInfo {
        let mut n = [0 as c_char; 32];
        for (i, b) in name.bytes().enumerate() {
            n[i] = b as c_char;
        }
        ModeInfo { clock: 0, hdisplay: w, hsync_start: 0, hsync_end: 0, htotal: 0, hskew: 0, vdisplay: h, vsync_start: 0, vsync_end: 0, vtotal: 0, vscan: 0, vrefresh: hz, flags: 0, kind: 0, name: n }
    }

    #[test]
    fn a_mode_is_found_by_its_name_or_its_size_and_rate() {
        let m = mode("1080p60hz", 1920, 1080, 60);
        assert!(matches(&m, "1080p60hz"));
        assert!(matches(&m, "1920x1080"));
        assert!(matches(&m, "1920x1080@60"));
        assert!(!matches(&m, "1920x1080@50"));
        assert!(!matches(&m, "2160p60hz"));
        assert!(!matches(&m, "nonsense"));
    }

    #[test]
    fn the_structs_and_the_ioctl_have_the_kernel_layout() {
        assert_eq!(std::mem::size_of::<ModeInfo>(), 68);
        assert_eq!(std::mem::size_of::<CreateDumb>(), 32);
        assert_eq!(IOCTL_CREATE_DUMB, 0xC02064B2);
    }

    #[test]
    fn frac_rate_policy_defaults_on_for_24hz_and_honors_override() {
        assert!(want_frac_rate(24, None));
        assert!(!want_frac_rate(60, None));
        assert!(!want_frac_rate(24, Some("0")));
        assert!(want_frac_rate(60, Some("1")));
        assert!(!want_frac_rate(50, Some("1")));
    }
}
