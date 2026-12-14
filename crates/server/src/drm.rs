//! Direct DRM CRTC property control via runtime-loaded `libdrm.so.2`, replacing `drm-set.py`.
//!
//! Used by the built-in `lumon-shell` supervisor to switch Amlogic Dolby Vision CRTC properties
//! (`dv_enable`, `dv_ll_policy`, `dv_policy`, `enable_hdr10plus`, `dv_debug`) while no browser
//! owns DRM master, and to wait for `dv_status == 0 && dv_video_on == 0` before releasing display.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::fs::OpenOptions;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

const DRM_MODE_OBJECT_CRTC: u32 = 0xCCCC_CCCC;

#[repr(C)]
struct DrmModeRes {
    count_fbs: c_int,
    fbs: *mut u32,
    count_crtcs: c_int,
    crtcs: *mut u32,
}

#[repr(C)]
struct DrmModeObjectProperties {
    count_props: u32,
    props: *mut u32,
    prop_values: *mut u64,
}

#[repr(C)]
struct DrmModePropertyRes {
    prop_id: u32,
    flags: u32,
    name: [c_char; 32],
}

type FnGetResources = unsafe extern "C" fn(c_int) -> *mut DrmModeRes;
type FnFreeResources = unsafe extern "C" fn(*mut DrmModeRes);
type FnObjGetProps = unsafe extern "C" fn(c_int, u32, u32) -> *mut DrmModeObjectProperties;
type FnFreeObjProps = unsafe extern "C" fn(*mut DrmModeObjectProperties);
type FnGetProp = unsafe extern "C" fn(c_int, u32) -> *mut DrmModePropertyRes;
type FnFreeProp = unsafe extern "C" fn(*mut DrmModePropertyRes);
type FnCreateBlob = unsafe extern "C" fn(c_int, *const c_void, usize, *mut u32) -> c_int;
type FnObjSetProp = unsafe extern "C" fn(c_int, u32, u32, u32, u64) -> c_int;

struct LibDrm {
    _lib: libloading::Library,
    get_resources: FnGetResources,
    free_resources: FnFreeResources,
    obj_get_props: FnObjGetProps,
    free_obj_props: FnFreeObjProps,
    get_prop: FnGetProp,
    free_prop: FnFreeProp,
    create_blob: FnCreateBlob,
    obj_set_prop: FnObjSetProp,
}

impl LibDrm {
    fn load() -> Result<Self, String> {
        let lib = unsafe { libloading::Library::new("libdrm.so.2") }.map_err(|e| format!("libdrm.so.2: {e}"))?;
        unsafe {
            let get_resources = *lib.get::<FnGetResources>(b"drmModeGetResources\0").map_err(|e| e.to_string())?;
            let free_resources = *lib.get::<FnFreeResources>(b"drmModeFreeResources\0").map_err(|e| e.to_string())?;
            let obj_get_props = *lib.get::<FnObjGetProps>(b"drmModeObjectGetProperties\0").map_err(|e| e.to_string())?;
            let free_obj_props = *lib.get::<FnFreeObjProps>(b"drmModeFreeObjectProperties\0").map_err(|e| e.to_string())?;
            let get_prop = *lib.get::<FnGetProp>(b"drmModeGetProperty\0").map_err(|e| e.to_string())?;
            let free_prop = *lib.get::<FnFreeProp>(b"drmModeFreeProperty\0").map_err(|e| e.to_string())?;
            let create_blob = *lib.get::<FnCreateBlob>(b"drmModeCreatePropertyBlob\0").map_err(|e| e.to_string())?;
            let obj_set_prop = *lib.get::<FnObjSetProp>(b"drmModeObjectSetProperty\0").map_err(|e| e.to_string())?;
            Ok(Self { _lib: lib, get_resources, free_resources, obj_get_props, free_obj_props, get_prop, free_prop, create_blob, obj_set_prop })
        }
    }
}

struct CrtcHandle {
    drm: LibDrm,
    file: std::fs::File,
    crtc_id: u32,
    prop_ids: HashMap<String, u32>,
}

impl CrtcHandle {
    fn open() -> Result<Self, String> {
        let drm = LibDrm::load()?;
        let file = OpenOptions::new().read(true).write(true).open("/dev/dri/card0").map_err(|e| format!("/dev/dri/card0: {e}"))?;
        let fd = file.as_raw_fd();
        let res = unsafe { (drm.get_resources)(fd) };
        if res.is_null() {
            return Err("drmModeGetResources failed".into());
        }
        let crtc_id = unsafe {
            let id = if (*res).count_crtcs > 0 && !(*res).crtcs.is_null() { Some(*(*res).crtcs) } else { None };
            (drm.free_resources)(res);
            id
        }
        .ok_or_else(|| "no DRM CRTC found".to_string())?;

        let mut prop_ids = HashMap::new();
        let obj = unsafe { (drm.obj_get_props)(fd, crtc_id, DRM_MODE_OBJECT_CRTC) };
        if !obj.is_null() {
            unsafe {
                let count = (*obj).count_props as usize;
                for i in 0..count {
                    let pid = *(*obj).props.add(i);
                    let p = (drm.get_prop)(fd, pid);
                    if !p.is_null() {
                        if let Ok(name) = CStr::from_ptr((*p).name.as_ptr()).to_str() {
                            prop_ids.insert(name.to_string(), (*p).prop_id);
                        }
                        (drm.free_prop)(p);
                    }
                }
                (drm.free_obj_props)(obj);
            }
        }
        Ok(Self { drm, file, crtc_id, prop_ids })
    }

    fn get_value(&self, prop_id: u32) -> Option<u64> {
        let obj = unsafe { (self.drm.obj_get_props)(self.file.as_raw_fd(), self.crtc_id, DRM_MODE_OBJECT_CRTC) };
        if obj.is_null() {
            return None;
        }
        let mut found = None;
        unsafe {
            let count = (*obj).count_props as usize;
            for i in 0..count {
                if *(*obj).props.add(i) == prop_id {
                    found = Some(*(*obj).prop_values.add(i));
                    break;
                }
            }
            (self.drm.free_obj_props)(obj);
        }
        found
    }

    fn set_prop(&self, name: &str, value: PropVal<'_>) {
        let Some(&prop_id) = self.prop_ids.get(name) else {
            return;
        };
        let fd = self.file.as_raw_fd();
        let raw_val = match value {
            PropVal::U64(n) => n,
            PropVal::Blob(s) => {
                let mut blob_id: u32 = 0;
                let ret = unsafe { (self.drm.create_blob)(fd, s.as_ptr() as *const c_void, s.len(), &mut blob_id) };
                if ret != 0 {
                    eprintln!("drm: {name}={s}: blob failed ({})", std::io::Error::last_os_error());
                    return;
                }
                blob_id as u64
            }
        };
        let ret = unsafe { (self.drm.obj_set_prop)(fd, self.crtc_id, DRM_MODE_OBJECT_CRTC, prop_id, raw_val) };
        if ret != 0 {
            eprintln!("drm: {name}: set failed ({})", std::io::Error::last_os_error());
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropVal<'a> {
    U64(u64),
    Blob(&'a str),
}

/// Property sequence for each Dolby Vision mode (`""`, `"rpu"`, `"layered"`).
pub fn dv_properties(dv: &str, hdr10_plus: bool) -> Vec<(&'static str, PropVal<'static>)> {
    match dv {
        "rpu" => vec![
            ("dv_enable", PropVal::U64(1)),
            ("dv_ll_policy", PropVal::U64(0)),
            ("enable_hdr10plus", PropVal::U64(0)),
        ],
        "layered" => vec![
            ("dv_enable", PropVal::U64(1)),
            ("dv_ll_policy", PropVal::U64(0)),
            ("enable_hdr10plus", PropVal::U64(0)),
            ("dv_debug", PropVal::Blob("enable_fel 1")),
            ("dv_debug", PropVal::Blob("enable_mel 1")),
        ],
        _ => vec![
            ("dv_policy", PropVal::U64(1)),
            ("enable_hdr10plus", PropVal::U64(hdr10_plus as u64)),
            ("dv_enable", PropVal::U64(0)),
            ("dv_debug", PropVal::Blob("enable_fel 0")),
            ("dv_debug", PropVal::Blob("enable_mel 0")),
            ("dv_debug", PropVal::Blob("force_unmap")),
        ],
    }
}

/// Applies the Amlogic Dolby Vision CRTC properties while no process holds DRM master.
pub fn apply_dv(dv: &str, hdr10_plus: bool) {
    let Ok(crtc) = CrtcHandle::open() else {
        return;
    };
    for (name, val) in dv_properties(dv, hdr10_plus) {
        crtc.set_prop(name, val);
    }
    eprintln!("drm: dolby vision {}", if dv.is_empty() { "off" } else { dv });
}

/// Waits up to `timeout` for `dv_status == 0` and `dv_video_on == 0` while the shell still drives the display.
pub fn wait_dv_off(timeout: Duration) {
    let Ok(crtc) = CrtcHandle::open() else {
        return;
    };
    let (Some(&status_id), Some(&video_id)) = (crtc.prop_ids.get("dv_status"), crtc.prop_ids.get("dv_video_on")) else {
        return;
    };
    let deadline = Instant::now() + timeout;
    loop {
        let s = crtc.get_value(status_id);
        let v = crtc.get_value(video_id);
        if s == Some(0) && v == Some(0) {
            return;
        }
        if Instant::now() >= deadline {
            eprintln!("drm: wait_dv_off timeout (dv_status={s:?}, dv_video_on={v:?})");
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::{dv_properties, PropVal};

    #[test]
    fn dv_property_sequences_match_amlogic_expectations() {
        let off = dv_properties("", true);
        assert_eq!(off[0], ("dv_policy", PropVal::U64(1)));
        assert_eq!(off[1], ("enable_hdr10plus", PropVal::U64(1)));
        assert_eq!(off[2], ("dv_enable", PropVal::U64(0)));
        assert_eq!(off[5], ("dv_debug", PropVal::Blob("force_unmap")));

        let rpu = dv_properties("rpu", true);
        assert_eq!(rpu, vec![("dv_enable", PropVal::U64(1)), ("dv_ll_policy", PropVal::U64(0)), ("enable_hdr10plus", PropVal::U64(0))]);

        let fel = dv_properties("layered", false);
        assert_eq!(fel.len(), 5);
        assert_eq!(fel[3], ("dv_debug", PropVal::Blob("enable_fel 1")));
        assert_eq!(fel[4], ("dv_debug", PropVal::Blob("enable_mel 1")));
    }
}
