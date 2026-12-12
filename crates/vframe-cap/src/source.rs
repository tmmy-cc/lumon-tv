//! Finds the frame on the video layer without a kernel module: `cur_dispbuf[0]` of the video sink holds a pointer
//! to the `vframe_s` on the layer; /proc/kcore reads kernel memory, /dev/mem the planes the decoder wrote.

use crate::convert::{Frame, Matrix, Plane};
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;

/// Field offsets of `struct vframe_s` and `struct canvas_config_s` of the kernel built from linux-amlogic
/// 072f8e99 and common_drivers 41bce58 with the CoreELEC configuration (CoreELEC 22.0-Piers_rc2).
mod off {
    pub const TYPE: usize = 12;
    pub const PTS_US64: usize = 48;
    pub const CANVAS0_ADDR: usize = 132;
    pub const PLANE_NUM: usize = 160;
    pub const CANVAS0_CONFIG: usize = 168;
    pub const CONFIG_SIZE: usize = 32;
    pub const WIDTH: usize = 364;
    pub const HEIGHT: usize = 368;
    pub const BITDEPTH: usize = 384;
    pub const SIGNAL_TYPE: usize = 388;
    pub const SIZE: usize = 392;
}

const VIDTYPE_COMPRESS: u32 = 0x10_0000;
const VIDTYPE_VIU_422: u32 = 0x800;
const VIDTYPE_VIU_444: u32 = 0x4000;
const VIDTYPE_VIU_NV21: u32 = 0x8000;

/// The part of /proc/kcore that maps kernel virtual addresses to file offsets.
pub struct Kcore {
    file: File,
    /// (virtual address, file offset, size)
    segments: Vec<(u64, u64, u64)>,
}

impl Kcore {
    pub fn open(path: &str) -> io::Result<Kcore> {
        let file = File::open(path)?;
        let mut eh = [0u8; 64];
        file.read_exact_at(&mut eh, 0)?;
        if &eh[..4] != b"\x7fELF" || eh[4] != 2 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a 64-bit ELF file"));
        }
        let phoff = u64::from_le_bytes(eh[32..40].try_into().unwrap());
        let phentsize = u64::from(u16::from_le_bytes(eh[54..56].try_into().unwrap()));
        let phnum = u64::from(u16::from_le_bytes(eh[56..58].try_into().unwrap()));
        let mut segments = Vec::new();
        for i in 0..phnum {
            let mut ph = [0u8; 56];
            file.read_exact_at(&mut ph, phoff + i * phentsize)?;
            let kind = u32::from_le_bytes(ph[0..4].try_into().unwrap());
            if kind == 1 {
                let u = |a: usize| u64::from_le_bytes(ph[a..a + 8].try_into().unwrap());
                segments.push((u(16), u(8), u(32)));
            }
        }
        Ok(Kcore { file, segments })
    }

    pub fn read(&self, vaddr: u64, buf: &mut [u8]) -> io::Result<()> {
        let end = vaddr + buf.len() as u64;
        match self.segments.iter().find(|&&(v, _, size)| vaddr >= v && end <= v + size) {
            Some(&(v, off, _)) => self.file.read_exact_at(buf, off + (vaddr - v)),
            None => Err(io::Error::new(io::ErrorKind::NotFound, format!("{vaddr:#x} is not in a kcore segment"))),
        }
    }

    pub fn read_u64(&self, vaddr: u64) -> io::Result<u64> {
        let mut b = [0u8; 8];
        self.read(vaddr, &mut b)?;
        Ok(u64::from_le_bytes(b))
    }
}

/// The address of a kernel symbol from /proc/kallsyms.
pub fn symbol_address(kallsyms: &str, name: &str) -> Option<u64> {
    kallsyms.lines().find_map(|line| {
        let mut f = line.split_whitespace();
        let (addr, _kind, sym) = (f.next()?, f.next()?, f.next()?);
        (sym == name).then(|| u64::from_str_radix(addr, 16).ok()).flatten().filter(|&a| a != 0)
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaneConfig {
    pub phys: u64,
    pub width: u32,
    pub height: u32,
    pub block_mode: u32,
    pub bit_depth: u32,
}

/// The fields of the frame that the conversion needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub vf: u64,
    pub vtype: u32,
    pub pts_us64: u64,
    pub canvas0_addr: u32,
    pub plane_num: u32,
    pub planes: [PlaneConfig; 2],
    pub width: u32,
    pub height: u32,
    pub bitdepth: u32,
    pub signal_type: u32,
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

impl Snapshot {
    pub fn parse(vf: u64, b: &[u8]) -> Snapshot {
        let plane = |i: usize| {
            let o = off::CANVAS0_CONFIG + i * off::CONFIG_SIZE;
            PlaneConfig {
                phys: u64_at(b, o),
                width: u32_at(b, o + 8),
                height: u32_at(b, o + 12),
                block_mode: u32_at(b, o + 16),
                bit_depth: u32_at(b, o + 24),
            }
        };
        Snapshot {
            vf,
            vtype: u32_at(b, off::TYPE),
            pts_us64: u64_at(b, off::PTS_US64),
            canvas0_addr: u32_at(b, off::CANVAS0_ADDR),
            plane_num: u32_at(b, off::PLANE_NUM),
            planes: [plane(0), plane(1)],
            width: u32_at(b, off::WIDTH),
            height: u32_at(b, off::HEIGHT),
            bitdepth: u32_at(b, off::BITDEPTH),
            signal_type: u32_at(b, off::SIGNAL_TYPE),
        }
    }

    /// Checks that the offsets describe a frame and that its planes can be read.
    pub fn check(&self) -> Result<(), String> {
        if self.width == 0 || self.height == 0 || self.width > 8192 || self.height > 8192 {
            return Err(format!("the frame fields read {}x{}: the offsets do not match this kernel", self.width, self.height));
        }
        if self.vtype & (VIDTYPE_VIU_422 | VIDTYPE_VIU_444) != 0 {
            return Err("a 4:2:2 or 4:4:4 frame".into());
        }
        if self.canvas0_addr != u32::MAX {
            return Err(format!("the frame names canvases ({:#x}), not plane addresses", self.canvas0_addr));
        }
        if self.plane_num < 2 || self.planes[0].phys == 0 || self.planes[1].phys == 0 {
            let how = if self.vtype & VIDTYPE_COMPRESS != 0 { "compressed (AFBC) and has no linear copy: start the decoder with double_write_mode 3" } else { "has no planes" };
            return Err(format!("the frame {how} (type {:#x})", self.vtype));
        }
        Ok(())
    }

    pub fn matrix(&self) -> Matrix {
        match self.signal_type & 0xff {
            9 | 10 => Matrix::Bt2020,
            1 => Matrix::Bt709,
            3 | 5 | 6 => Matrix::Bt601,
            _ if self.height >= 720 => Matrix::Bt709,
            _ => Matrix::Bt601,
        }
    }
}

/// Reads `cur_dispbuf[0]` and the frame it points to; repeats the read when the layer changed frame meanwhile.
pub fn snapshot(kcore: &Kcore, cur_dispbuf: u64) -> Result<Snapshot, String> {
    for _ in 0..4 {
        let vf = kcore.read_u64(cur_dispbuf).map_err(|e| format!("cur_dispbuf: {e}"))?;
        if vf == 0 {
            return Err("no frame on the video layer".into());
        }
        let mut b = [0u8; off::SIZE];
        kcore.read(vf, &mut b).map_err(|e| format!("vframe at {vf:#x}: {e}"))?;
        let after = kcore.read_u64(cur_dispbuf).map_err(|e| format!("cur_dispbuf: {e}"))?;
        if after == vf {
            return Ok(Snapshot::parse(vf, &b));
        }
    }
    Err("the frame on the layer keeps changing".into())
}

/// Bytes of physical memory. A plain read works for mapped memory; memory the kernel does not map is read through
/// a mapping of /dev/mem with single-byte loads.
pub fn read_phys(mem: &File, phys: u64, len: usize) -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; len];
    match mem.read_exact_at(&mut buf, phys) {
        Ok(()) => return Ok(buf),
        Err(e) if e.raw_os_error() == Some(libc::EFAULT) || e.raw_os_error() == Some(libc::EPERM) => {}
        Err(e) => return Err(e),
    }
    use std::os::fd::AsRawFd;
    let page = 4096u64;
    let start = phys & !(page - 1);
    let delta = (phys - start) as usize;
    let map_len = delta + len;
    // SAFETY: a read-only shared mapping of the file, unmapped before returning.
    unsafe {
        let p = libc::mmap(std::ptr::null_mut(), map_len, libc::PROT_READ, libc::MAP_SHARED, mem.as_raw_fd(), start as libc::off_t);
        if p == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let base = (p as *const u8).add(delta);
        for (i, b) in buf.iter_mut().enumerate() {
            *b = std::ptr::read_volatile(base.add(i));
        }
        libc::munmap(p, map_len);
    }
    Ok(buf)
}

/// The converted picture of a snapshot at `dw` x `dh`, blue first.
pub fn render(mem: &File, s: &Snapshot, dw: usize, dh: usize) -> Result<Vec<u8>, String> {
    s.check()?;
    let p010 = s.planes[0].bit_depth != 0;
    let mut stride = s.planes[0].width as usize;
    if p010 && stride < s.width as usize * 2 {
        stride *= 2;
    }
    let blk = s.planes[0].block_mode;
    if blk > 2 {
        return Err(format!("block mode {blk}"));
    }
    let lines = |h: usize| if blk == 0 { h } else { h.next_multiple_of(32) };
    let ylen = stride * lines(s.planes[0].height as usize);
    let uvlen = stride * lines((s.planes[1].height as usize).div_ceil(2));
    if ylen == 0 || ylen > 64 << 20 || uvlen > 64 << 20 {
        return Err(format!("plane sizes {ylen} and {uvlen}"));
    }
    let y = read_phys(mem, s.planes[0].phys, ylen).map_err(|e| format!("luma plane: {e}"))?;
    let uv = read_phys(mem, s.planes[1].phys, uvlen).map_err(|e| format!("chroma plane: {e}"))?;
    let frame = Frame {
        width: s.width as usize,
        height: s.height as usize,
        p010,
        vu: s.vtype & VIDTYPE_VIU_NV21 != 0,
        full_range: (s.signal_type >> 25) & 1 == 1,
        matrix: s.matrix(),
        y: Plane { data: &y, stride, blk },
        uv: Plane { data: &uv, stride, blk },
    };
    crate::convert::convert(&frame, dw, dh)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vframe_bytes() -> Vec<u8> {
        let mut b = vec![0u8; off::SIZE];
        let w32 = |b: &mut Vec<u8>, o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_le_bytes());
        w32(&mut b, off::TYPE, 0x509000);
        b[off::PTS_US64..off::PTS_US64 + 8].copy_from_slice(&123456u64.to_le_bytes());
        w32(&mut b, off::CANVAS0_ADDR, u32::MAX);
        w32(&mut b, off::PLANE_NUM, 2);
        b[off::CANVAS0_CONFIG..off::CANVAS0_CONFIG + 8].copy_from_slice(&0x507b0000u64.to_le_bytes());
        w32(&mut b, off::CANVAS0_CONFIG + 8, 960);
        w32(&mut b, off::CANVAS0_CONFIG + 12, 544);
        let o = off::CANVAS0_CONFIG + off::CONFIG_SIZE;
        b[o..o + 8].copy_from_slice(&0x50838000u64.to_le_bytes());
        w32(&mut b, o + 8, 960);
        w32(&mut b, o + 12, 544);
        w32(&mut b, off::WIDTH, 960);
        w32(&mut b, off::HEIGHT, 540);
        w32(&mut b, off::BITDEPTH, 0x2a00);
        w32(&mut b, off::SIGNAL_TYPE, 0x35091009);
        b
    }

    #[test]
    fn parses_the_frame_the_box_reported_for_double_write_mode_3() {
        let s = Snapshot::parse(0xffffff80_1234_0000, &vframe_bytes());
        assert_eq!((s.width, s.height, s.plane_num), (960, 540, 2));
        assert_eq!(s.planes[0], PlaneConfig { phys: 0x507b0000, width: 960, height: 544, block_mode: 0, bit_depth: 0 });
        assert_eq!(s.planes[1].phys, 0x50838000);
        assert_eq!(s.matrix(), Matrix::Bt2020);
        assert!(s.check().is_ok());
    }

    #[test]
    fn refuses_compressed_frames_without_planes_and_wrong_offsets() {
        let mut b = vframe_bytes();
        b[off::PLANE_NUM..off::PLANE_NUM + 4].copy_from_slice(&0u32.to_le_bytes());
        b[off::CANVAS0_CONFIG..off::CANVAS0_CONFIG + 8].fill(0);
        let err = Snapshot::parse(1, &b).check().unwrap_err();
        assert!(err.contains("double_write_mode"), "{err}");
        let mut b = vframe_bytes();
        b[off::WIDTH..off::WIDTH + 4].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        assert!(Snapshot::parse(1, &b).check().unwrap_err().contains("offsets"));
    }

    #[test]
    fn finds_symbols_in_kallsyms_text() {
        let text = "ffffffc008000000 T _text\nffffffc00a1b2c30 B cur_dispbuf\nffffffc00a1b2c40 B cur_dispbuf2\n";
        assert_eq!(symbol_address(text, "cur_dispbuf"), Some(0xffffffc00a1b2c30));
        assert_eq!(symbol_address(text, "missing"), None);
        assert_eq!(symbol_address("0000000000000000 B cur_dispbuf\n", "cur_dispbuf"), None);
    }

    #[test]
    fn reads_kernel_memory_through_the_segments_of_a_kcore_file() {
        let dir = std::env::temp_dir().join(format!("vframe-cap-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kcore");
        let mut f = vec![0u8; 64 + 56 + 64];
        f[..4].copy_from_slice(b"\x7fELF");
        f[4] = 2;
        f[32..40].copy_from_slice(&64u64.to_le_bytes());
        f[54..56].copy_from_slice(&56u16.to_le_bytes());
        f[56..58].copy_from_slice(&1u16.to_le_bytes());
        let ph = 64;
        f[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes());
        f[ph + 8..ph + 16].copy_from_slice(&120u64.to_le_bytes());
        f[ph + 16..ph + 24].copy_from_slice(&0xffff_ffc0_0a00_0000u64.to_le_bytes());
        f[ph + 32..ph + 40].copy_from_slice(&64u64.to_le_bytes());
        f[120 + 8..120 + 16].copy_from_slice(&0xdead_beef_u64.to_le_bytes());
        std::fs::write(&path, f).unwrap();
        let k = Kcore::open(path.to_str().unwrap()).unwrap();
        assert_eq!(k.read_u64(0xffff_ffc0_0a00_0008).unwrap(), 0xdead_beef);
        assert!(k.read_u64(0xffff_ffc0_0a00_0040).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
