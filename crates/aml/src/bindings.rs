//! The kernel structures and constants of the `/dev/amstream_*` and `/dev/amvideo` interface (`vformat_t`, the
//! `AMSTREAM_IOC_*` status structs and `dec_sysinfo_t`), as bindgen wrote them from the vendor header.

pub const vformat_t_VFORMAT_UNKNOWN: vformat_t = -1;
pub const vformat_t_VFORMAT_MPEG12: vformat_t = 0;
pub const vformat_t_VFORMAT_MPEG4: vformat_t = 1;
pub const vformat_t_VFORMAT_H264: vformat_t = 2;
pub const vformat_t_VFORMAT_MJPEG: vformat_t = 3;
pub const vformat_t_VFORMAT_REAL: vformat_t = 4;
pub const vformat_t_VFORMAT_JPEG: vformat_t = 5;
pub const vformat_t_VFORMAT_VC1: vformat_t = 6;
pub const vformat_t_VFORMAT_AVS: vformat_t = 7;
pub const vformat_t_VFORMAT_SW: vformat_t = 8;
pub const vformat_t_VFORMAT_H264MVC: vformat_t = 9;
pub const vformat_t_VFORMAT_H264_4K2K: vformat_t = 10;
pub const vformat_t_VFORMAT_HEVC: vformat_t = 11;
pub const vformat_t_VFORMAT_H264_ENC: vformat_t = 12;
pub const vformat_t_VFORMAT_JPEG_ENC: vformat_t = 13;
pub const vformat_t_VFORMAT_VP9: vformat_t = 14;
pub const vformat_t_VFORMAT_AVS2: vformat_t = 15;
pub const vformat_t_VFORMAT_AV1: vformat_t = 16;
pub const vformat_t_VFORMAT_AVS3: vformat_t = 17;
pub const vformat_t_VFORMAT_H266: vformat_t = 18;
pub const vformat_t_VFORMAT_UNSUPPORT: vformat_t = 19;
pub const vformat_t_VFORMAT_MAX: vformat_t = 20;
pub type vformat_t = ::std::os::raw::c_int;
pub const FRAME_BASE_VIDEO_PATH_FRAME_BASE_PATH_IONVIDEO: FRAME_BASE_VIDEO_PATH = 0;
pub const FRAME_BASE_VIDEO_PATH_FRAME_BASE_PATH_AMLVIDEO_AMVIDEO: FRAME_BASE_VIDEO_PATH = 1;
pub const FRAME_BASE_VIDEO_PATH_FRAME_BASE_PATH_AMLVIDEO1_AMVIDEO2: FRAME_BASE_VIDEO_PATH = 2;
pub const FRAME_BASE_VIDEO_PATH_FRAME_BASE_PATH_DI_AMVIDEO: FRAME_BASE_VIDEO_PATH = 3;
pub const FRAME_BASE_VIDEO_PATH_FRAME_BASE_PATH_AMVIDEO: FRAME_BASE_VIDEO_PATH = 4;
pub const FRAME_BASE_VIDEO_PATH_FRAME_BASE_PATH_AMVIDEO2: FRAME_BASE_VIDEO_PATH = 5;
pub const FRAME_BASE_VIDEO_PATH_FRAME_BASE_PATH_AMLVIDEO_VIDEOPRODUCER: FRAME_BASE_VIDEO_PATH = 6;
pub const FRAME_BASE_VIDEO_PATH_FRAME_BASE_PATH_TUNNEL_MODE: FRAME_BASE_VIDEO_PATH = 7;
pub const FRAME_BASE_VIDEO_PATH_FRAME_BASE_PATH_V4L_OSD: FRAME_BASE_VIDEO_PATH = 8;
pub const FRAME_BASE_VIDEO_PATH_FRAME_BASE_PATH_DI_V4LVIDEO: FRAME_BASE_VIDEO_PATH = 9;
pub const FRAME_BASE_VIDEO_PATH_FRAME_BASE_PATH_PIP_TUNNEL_MODE: FRAME_BASE_VIDEO_PATH = 10;
pub const FRAME_BASE_VIDEO_PATH_FRAME_BASE_PATH_MAX: FRAME_BASE_VIDEO_PATH = 11;
pub type FRAME_BASE_VIDEO_PATH = ::std::os::raw::c_uint;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct buf_status {
    pub size: ::std::os::raw::c_int,
    pub data_len: ::std::os::raw::c_int,
    pub free_len: ::std::os::raw::c_int,
    pub read_pointer: ::std::os::raw::c_uint,
    pub write_pointer: ::std::os::raw::c_uint,
}
#[allow(clippy::unnecessary_operation, clippy::identity_op)]
const _: () = {
    ["Size of buf_status"][::std::mem::size_of::<buf_status>() - 20usize];
    ["Alignment of buf_status"][::std::mem::align_of::<buf_status>() - 4usize];
    ["Offset of field: buf_status::size"][::std::mem::offset_of!(buf_status, size) - 0usize];
    ["Offset of field: buf_status::data_len"]
        [::std::mem::offset_of!(buf_status, data_len) - 4usize];
    ["Offset of field: buf_status::free_len"]
        [::std::mem::offset_of!(buf_status, free_len) - 8usize];
    ["Offset of field: buf_status::read_pointer"]
        [::std::mem::offset_of!(buf_status, read_pointer) - 12usize];
    ["Offset of field: buf_status::write_pointer"]
        [::std::mem::offset_of!(buf_status, write_pointer) - 16usize];
};
pub const E_ASPECT_RATIO_ASPECT_RATIO_4_3: E_ASPECT_RATIO = 0;
pub const E_ASPECT_RATIO_ASPECT_RATIO_16_9: E_ASPECT_RATIO = 1;
pub const E_ASPECT_RATIO_ASPECT_UNDEFINED: E_ASPECT_RATIO = 255;
pub type E_ASPECT_RATIO = ::std::os::raw::c_uint;
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct aspect_ratio_info {
    pub sar_width: ::std::os::raw::c_int,
    pub sar_height: ::std::os::raw::c_int,
    pub dar_width: ::std::os::raw::c_int,
    pub dar_height: ::std::os::raw::c_int,
}
#[allow(clippy::unnecessary_operation, clippy::identity_op)]
const _: () = {
    ["Size of aspect_ratio_info"][::std::mem::size_of::<aspect_ratio_info>() - 16usize];
    ["Alignment of aspect_ratio_info"][::std::mem::align_of::<aspect_ratio_info>() - 4usize];
    ["Offset of field: aspect_ratio_info::sar_width"]
        [::std::mem::offset_of!(aspect_ratio_info, sar_width) - 0usize];
    ["Offset of field: aspect_ratio_info::sar_height"]
        [::std::mem::offset_of!(aspect_ratio_info, sar_height) - 4usize];
    ["Offset of field: aspect_ratio_info::dar_width"]
        [::std::mem::offset_of!(aspect_ratio_info, dar_width) - 8usize];
    ["Offset of field: aspect_ratio_info::dar_height"]
        [::std::mem::offset_of!(aspect_ratio_info, dar_height) - 12usize];
};
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct vdec_status {
    pub width: ::std::os::raw::c_uint,
    pub height: ::std::os::raw::c_uint,
    pub fps: ::std::os::raw::c_uint,
    pub error_count: ::std::os::raw::c_uint,
    pub status: ::std::os::raw::c_uint,
    pub euAspectRatio: E_ASPECT_RATIO,
    pub aspect_ratio: aspect_ratio_info,
    pub arg: ::std::os::raw::c_ulonglong,
    pub size: ::std::os::raw::c_uint,
    pub reserved: [::std::os::raw::c_char; 60usize],
}
#[allow(clippy::unnecessary_operation, clippy::identity_op)]
const _: () = {
    ["Size of vdec_status"][::std::mem::size_of::<vdec_status>() - 112usize];
    ["Alignment of vdec_status"][::std::mem::align_of::<vdec_status>() - 8usize];
    ["Offset of field: vdec_status::width"][::std::mem::offset_of!(vdec_status, width) - 0usize];
    ["Offset of field: vdec_status::height"][::std::mem::offset_of!(vdec_status, height) - 4usize];
    ["Offset of field: vdec_status::fps"][::std::mem::offset_of!(vdec_status, fps) - 8usize];
    ["Offset of field: vdec_status::error_count"]
        [::std::mem::offset_of!(vdec_status, error_count) - 12usize];
    ["Offset of field: vdec_status::status"][::std::mem::offset_of!(vdec_status, status) - 16usize];
    ["Offset of field: vdec_status::euAspectRatio"]
        [::std::mem::offset_of!(vdec_status, euAspectRatio) - 20usize];
    ["Offset of field: vdec_status::aspect_ratio"]
        [::std::mem::offset_of!(vdec_status, aspect_ratio) - 24usize];
    ["Offset of field: vdec_status::arg"][::std::mem::offset_of!(vdec_status, arg) - 40usize];
    ["Offset of field: vdec_status::size"][::std::mem::offset_of!(vdec_status, size) - 48usize];
    ["Offset of field: vdec_status::reserved"]
        [::std::mem::offset_of!(vdec_status, reserved) - 52usize];
};
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct vdec_info {
    pub vdec_name: [::std::os::raw::c_char; 16usize],
    pub ver: ::std::os::raw::c_uint,
    pub frame_width: ::std::os::raw::c_uint,
    pub frame_height: ::std::os::raw::c_uint,
    pub frame_rate: ::std::os::raw::c_uint,
    pub bit_rate: ::std::os::raw::c_uint,
    pub frame_dur: ::std::os::raw::c_uint,
    pub frame_data: ::std::os::raw::c_uint,
    pub error_count: ::std::os::raw::c_uint,
    pub status: ::std::os::raw::c_uint,
    pub frame_count: ::std::os::raw::c_uint,
    pub error_frame_count: ::std::os::raw::c_uint,
    pub drop_frame_count: ::std::os::raw::c_uint,
    pub total_data: ::std::os::raw::c_ulonglong,
    pub samp_cnt: ::std::os::raw::c_uint,
    pub offset: ::std::os::raw::c_uint,
    pub ratio_control: ::std::os::raw::c_uint,
    pub reserved: [::std::os::raw::c_char; 32usize],
}
#[allow(clippy::unnecessary_operation, clippy::identity_op)]
const _: () = {
    ["Size of vdec_info"][::std::mem::size_of::<vdec_info>() - 120usize];
    ["Alignment of vdec_info"][::std::mem::align_of::<vdec_info>() - 8usize];
    ["Offset of field: vdec_info::vdec_name"]
        [::std::mem::offset_of!(vdec_info, vdec_name) - 0usize];
    ["Offset of field: vdec_info::ver"][::std::mem::offset_of!(vdec_info, ver) - 16usize];
    ["Offset of field: vdec_info::frame_width"]
        [::std::mem::offset_of!(vdec_info, frame_width) - 20usize];
    ["Offset of field: vdec_info::frame_height"]
        [::std::mem::offset_of!(vdec_info, frame_height) - 24usize];
    ["Offset of field: vdec_info::frame_rate"]
        [::std::mem::offset_of!(vdec_info, frame_rate) - 28usize];
    ["Offset of field: vdec_info::bit_rate"][::std::mem::offset_of!(vdec_info, bit_rate) - 32usize];
    ["Offset of field: vdec_info::frame_dur"]
        [::std::mem::offset_of!(vdec_info, frame_dur) - 36usize];
    ["Offset of field: vdec_info::frame_data"]
        [::std::mem::offset_of!(vdec_info, frame_data) - 40usize];
    ["Offset of field: vdec_info::error_count"]
        [::std::mem::offset_of!(vdec_info, error_count) - 44usize];
    ["Offset of field: vdec_info::status"][::std::mem::offset_of!(vdec_info, status) - 48usize];
    ["Offset of field: vdec_info::frame_count"]
        [::std::mem::offset_of!(vdec_info, frame_count) - 52usize];
    ["Offset of field: vdec_info::error_frame_count"]
        [::std::mem::offset_of!(vdec_info, error_frame_count) - 56usize];
    ["Offset of field: vdec_info::drop_frame_count"]
        [::std::mem::offset_of!(vdec_info, drop_frame_count) - 60usize];
    ["Offset of field: vdec_info::total_data"]
        [::std::mem::offset_of!(vdec_info, total_data) - 64usize];
    ["Offset of field: vdec_info::samp_cnt"][::std::mem::offset_of!(vdec_info, samp_cnt) - 72usize];
    ["Offset of field: vdec_info::offset"][::std::mem::offset_of!(vdec_info, offset) - 76usize];
    ["Offset of field: vdec_info::ratio_control"]
        [::std::mem::offset_of!(vdec_info, ratio_control) - 80usize];
    ["Offset of field: vdec_info::reserved"][::std::mem::offset_of!(vdec_info, reserved) - 84usize];
};
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct hdr10p_data {
    pub pointer: *mut ::std::os::raw::c_void,
    pub len: ::std::os::raw::c_uint,
}
#[allow(clippy::unnecessary_operation, clippy::identity_op)]
const _: () = {
    ["Size of hdr10p_data"][::std::mem::size_of::<hdr10p_data>() - 16usize];
    ["Alignment of hdr10p_data"][::std::mem::align_of::<hdr10p_data>() - 8usize];
    ["Offset of field: hdr10p_data::pointer"]
        [::std::mem::offset_of!(hdr10p_data, pointer) - 0usize];
    ["Offset of field: hdr10p_data::len"][::std::mem::offset_of!(hdr10p_data, len) - 8usize];
};
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct dec_sysinfo_t {
    pub format: ::std::os::raw::c_uint,
    pub width: ::std::os::raw::c_uint,
    pub height: ::std::os::raw::c_uint,
    pub rate: ::std::os::raw::c_uint,
    pub extra: ::std::os::raw::c_uint,
    pub status: ::std::os::raw::c_uint,
    pub ratio: ::std::os::raw::c_uint,
    pub param: *mut ::std::os::raw::c_void,
    pub ratio64: ::std::os::raw::c_ulonglong,
}
#[allow(clippy::unnecessary_operation, clippy::identity_op)]
const _: () = {
    ["Size of dec_sysinfo_t"][::std::mem::size_of::<dec_sysinfo_t>() - 48usize];
    ["Alignment of dec_sysinfo_t"][::std::mem::align_of::<dec_sysinfo_t>() - 8usize];
    ["Offset of field: dec_sysinfo_t::format"]
        [::std::mem::offset_of!(dec_sysinfo_t, format) - 0usize];
    ["Offset of field: dec_sysinfo_t::width"]
        [::std::mem::offset_of!(dec_sysinfo_t, width) - 4usize];
    ["Offset of field: dec_sysinfo_t::height"]
        [::std::mem::offset_of!(dec_sysinfo_t, height) - 8usize];
    ["Offset of field: dec_sysinfo_t::rate"][::std::mem::offset_of!(dec_sysinfo_t, rate) - 12usize];
    ["Offset of field: dec_sysinfo_t::extra"]
        [::std::mem::offset_of!(dec_sysinfo_t, extra) - 16usize];
    ["Offset of field: dec_sysinfo_t::status"]
        [::std::mem::offset_of!(dec_sysinfo_t, status) - 20usize];
    ["Offset of field: dec_sysinfo_t::ratio"]
        [::std::mem::offset_of!(dec_sysinfo_t, ratio) - 24usize];
    ["Offset of field: dec_sysinfo_t::param"]
        [::std::mem::offset_of!(dec_sysinfo_t, param) - 32usize];
    ["Offset of field: dec_sysinfo_t::ratio64"]
        [::std::mem::offset_of!(dec_sysinfo_t, ratio64) - 40usize];
};
