//! End-to-end demuxer tests against real ffmpeg-generated clips across every supported container and codec.

use aml::{Codec, Demuxer, DvHandling, Source};
use std::io::Cursor;
use std::path::PathBuf;
use std::process::Command;

fn ffmpeg_clip(name: &str, args: &[&str]) -> Option<Vec<u8>> {
    let dir = std::env::temp_dir().join("lumon-aml-container-tests");
    let _ = std::fs::create_dir_all(&dir);
    let out = dir.join(name);
    let status = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=duration=1.2:size=160x120:rate=24", "-f", "lavfi", "-i", "sine=frequency=440:duration=1.2:sample_rate=48000"])
        .args(args)
        .arg(&out)
        .status()
        .ok()?;
    if !status.success() {
        return None;
    }
    std::fs::read(&out).ok()
}

fn verify_demux(bytes: Vec<u8>, expected_codec: Codec, expect_audio: bool) {
    let (mut d, info) = Demuxer::open(Cursor::new(bytes), DvHandling::Drop).expect("Demuxer::open");
    assert_eq!(info.codec, expected_codec, "unexpected codec");
    if expect_audio {
        assert!(!info.audio.is_empty(), "expected at least one audio track");
        d.select_audio(Some(info.audio[0].track));
    }
    let mut frames = 0usize;
    let mut audio_pkts = 0usize;
    while let Some(au) = d.next_access_unit().expect("next_access_unit") {
        assert!(!au.data.is_empty());
        if expected_codec == Codec::Vp9 || expected_codec == Codec::Av1 {
            assert_eq!(&au.data[8..16], &[0, 0, 0, 1, b'A', b'M', b'L', b'V']);
        }
        frames += 1;
        audio_pkts += d.take_audio().len();
    }
    assert!(frames >= 10, "expected >= 10 frames, got {frames}");
    if expect_audio {
        assert!(audio_pkts >= 1, "expected audio packets, got 0");
    }
    let sought = d.seek(500_000).expect("seek");
    assert!(sought.is_some(), "seek returned None");
    let after = d.next_access_unit().expect("au after seek");
    assert!(after.is_some(), "no frame after seek");
}

#[test]
fn webm_vp9() {
    let Some(bytes) = ffmpeg_clip("test.webm", &["-c:v", "libvpx-vp9", "-g", "12", "-an", "-f", "webm"]) else { return };
    verify_demux(bytes, Codec::Vp9, false);
}

#[test]
fn mkv_av1() {
    let Some(bytes) = ffmpeg_clip("test_av1.mkv", &["-c:v", "libsvtav1", "-g", "12", "-an", "-f", "matroska"])
        .or_else(|| ffmpeg_clip("test_av1.mkv", &["-c:v", "libaom-av1", "-cpu-used", "8", "-g", "12", "-an", "-f", "matroska"]))
    else { return };
    verify_demux(bytes, Codec::Av1, false);
}

#[test]
fn mp4_vp9_and_mpeg4() {
    if let Some(bytes) = ffmpeg_clip("test_vp9.mp4", &["-c:v", "libvpx-vp9", "-g", "12", "-c:a", "ac3", "-f", "mp4"]) {
        verify_demux(bytes, Codec::Vp9, true);
    }
    if let Some(bytes) = ffmpeg_clip("test_mp4v.mp4", &["-c:v", "mpeg4", "-g", "12", "-c:a", "ac3", "-f", "mp4"]) {
        verify_demux(bytes, Codec::Mpeg4, true);
    }
}

#[test]
fn avi_mpeg4_ac3() {
    let Some(bytes) = ffmpeg_clip("test.avi", &["-c:v", "mpeg4", "-vtag", "XVID", "-g", "12", "-c:a", "ac3", "-f", "avi"]) else { return };
    verify_demux(bytes, Codec::Mpeg4, true);
}

#[test]
fn mpegts_h264_ac3() {
    let Some(bytes) = ffmpeg_clip("test.ts", &["-c:v", "libx264", "-g", "12", "-c:a", "ac3", "-f", "mpegts"]) else { return };
    verify_demux(bytes, Codec::H264, true);
}

#[test]
fn bluray_m2ts_hevc_ac3() {
    let Some(bytes) = ffmpeg_clip("test.m2ts", &["-c:v", "libx265", "-x265-params", "log-level=error:keyint=12", "-c:a", "ac3", "-mpegts_m2ts_mode", "1", "-f", "mpegts"]) else { return };
    verify_demux(bytes, Codec::Hevc, true);
}

#[test]
fn mpegps_vob_mpeg2_ac3() {
    let Some(bytes) = ffmpeg_clip("test.vob", &["-c:v", "mpeg2video", "-g", "12", "-c:a", "ac3", "-f", "vob"]) else { return };
    verify_demux(bytes, Codec::Mpeg12, true);
}

#[test]
fn flv_h264_aac() {
    let Some(bytes) = ffmpeg_clip("test.flv", &["-c:v", "libx264", "-g", "12", "-c:a", "aac", "-f", "flv"]) else { return };
    verify_demux(bytes, Codec::H264, true);
}

#[test]
fn asf_wmv_mpeg4() {
    let Some(bytes) = ffmpeg_clip("test.asf", &["-c:v", "mpeg4", "-g", "12", "-c:a", "ac3", "-f", "asf"]) else { return };
    verify_demux(bytes, Codec::Mpeg4, true);
}

#[test]
fn bluray_bdmv_folder_resolves_largest_m2ts() {
    let Some(bytes) = ffmpeg_clip("bdmv_main.m2ts", &["-c:v", "libx264", "-g", "12", "-an", "-mpegts_m2ts_mode", "1", "-f", "mpegts"]) else { return };
    let root: PathBuf = std::env::temp_dir().join("lumon-aml-bdmv-test");
    let stream_dir = root.join("BDMV/STREAM");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&stream_dir).unwrap();
    std::fs::write(stream_dir.join("00001.m2ts"), b"small").unwrap();
    std::fs::write(stream_dir.join("00002.m2ts"), &bytes).unwrap();
    let reader = Source::File(root.clone()).open().expect("open BDMV folder");
    let (_, info) = Demuxer::open(reader, DvHandling::Drop).expect("demux BDMV main m2ts");
    assert_eq!(info.codec, Codec::H264);
    let _ = std::fs::remove_dir_all(&root);
}
