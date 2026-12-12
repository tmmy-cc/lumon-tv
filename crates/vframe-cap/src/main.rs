//! vframe-cap OUT.ppm [WIDTH HEIGHT]: writes the frame on the video layer, converted to WIDTH x HEIGHT (default
//! 480x270), as a PPM. Needs root. The frame must carry linear planes: HEVC with double_write_mode 3 gives a
//! quarter-size copy next to the compressed picture, double_write_mode 0x10 a full-size 8-bit picture.

use std::fs::{self, File};
use std::process::ExitCode;
use vframe_cap::source::{render, snapshot, symbol_address, Kcore};

fn run(args: &[String]) -> Result<(), String> {
    let out = args.first().ok_or("usage: vframe-cap OUT.ppm [WIDTH HEIGHT]")?;
    let dim = |i: usize, default: usize| args.get(i).map_or(Ok(default), |s| s.parse::<usize>().map_err(|e| format!("{s}: {e}")));
    let (w, h) = (dim(1, 480)?, dim(2, 270)?);
    let kallsyms = fs::read_to_string("/proc/kallsyms").map_err(|e| format!("/proc/kallsyms: {e}"))?;
    let sym = symbol_address(&kallsyms, "cur_dispbuf").ok_or("cur_dispbuf is not in /proc/kallsyms (run as root)")?;
    let kcore = Kcore::open("/proc/kcore").map_err(|e| format!("/proc/kcore: {e}"))?;
    let mem = File::open("/dev/mem").map_err(|e| format!("/dev/mem: {e}"))?;
    let s = snapshot(&kcore, sym)?;
    let bgr = render(&mem, &s, w, h)?;
    let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
    ppm.extend(bgr.chunks(3).flat_map(|p| [p[2], p[1], p[0]]));
    fs::write(out, ppm).map_err(|e| format!("{out}: {e}"))?;
    println!("{}x{} from {}x{} pts {} type {:#x} planes {:#x} {:#x}", w, h, s.width, s.height, s.pts_us64, s.vtype, s.planes[0].phys, s.planes[1].phys);
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("vframe-cap: {e}");
            ExitCode::FAILURE
        }
    }
}
