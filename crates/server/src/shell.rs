//! Direct `lumon-shell` child process supervision, replacing `supervise.sh`.
//!
//! Enabled when `LUMON_SHELL_BIN` is set (optionally inside `LUMON_SHELL_CHROOT` on CoreELEC).
//! Handles initial startup, instant mode/DV switches via `drm::apply_dv` / `drm::wait_dv_off`,
//! crash restarts, log rotation, and clean shutdown back to `default_mode`.

use std::fs::OpenOptions;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct ShellConfig {
    pub bin: PathBuf,
    pub chroot: Option<PathBuf>,
    pub bind: String,
    pub initial_page: String,
    pub default_mode: String,
    pub extra_args: Vec<String>,
    pub log_path: Option<PathBuf>,
}

enum ShellCmd {
    Switch { mode: String, page: String, dv: String, hdr10_plus: bool },
    Shutdown { ack: mpsc::Sender<()> },
}

#[derive(Clone)]
pub struct ShellHandle {
    tx: mpsc::Sender<ShellCmd>,
    ctrl_socket: PathBuf,
}

impl ShellHandle {
    /// Attempts a live DRM modeset + Dolby Vision CRTC switch inside the running `lumon-shell`
    /// without restarting the shell or WebKit. Returns `true` on success.
    pub fn switch_live(&self, mode: &str, dv: &str, hdr10_plus: bool) -> bool {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixStream;
        let Ok(mut stream) = UnixStream::connect(&self.ctrl_socket) else {
            return false;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        if writeln!(stream, "{mode}\t{dv}\t{}", hdr10_plus as u8).is_err() {
            return false;
        }
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply).is_ok() && reply.trim() == "ok"
    }

    pub fn request_mode(&self, mode: &str, page: &str, dv: &str, hdr10_plus: bool) {
        let _ = self.tx.send(ShellCmd::Switch {
            mode: mode.to_string(),
            page: page.to_string(),
            dv: dv.to_string(),
            hdr10_plus,
        });
    }

    pub fn shutdown(&self) {
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.tx.send(ShellCmd::Shutdown { ack: ack_tx }).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_secs(20));
        }
    }
}

const CTRL_SOCKET_INNER: &str = "/tmp/lumon-shell-ctrl.sock";

pub fn start(config: ShellConfig) -> (ShellHandle, JoinHandle<()>) {
    let ctrl_socket = match &config.chroot {
        Some(root) => root.join(CTRL_SOCKET_INNER.trim_start_matches('/')),
        None => PathBuf::from(CTRL_SOCKET_INNER),
    };
    let (tx, rx) = mpsc::channel();
    let thread = thread::spawn(move || run_supervisor(config, rx));
    (ShellHandle { tx, ctrl_socket }, thread)
}

fn spawn_shell(cfg: &ShellConfig, mode: &str, page: &str) -> Option<Child> {
    let url = format!("http://{}/{}", cfg.bind, page.trim_start_matches('/'));
    let mut cmd = if let Some(root) = &cfg.chroot {
        let mut c = Command::new("chroot");
        c.arg(root)
            .arg("/usr/bin/env")
            .arg("HOME=/tmp")
            .arg("XDG_RUNTIME_DIR=/tmp")
            .arg("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1")
            .arg("WEBKIT_SKIA_ENABLE_CPU_RENDERING=0")
            .arg(format!("LUMON_CONTROL_SOCKET={CTRL_SOCKET_INNER}"));
        for key in ["LUMON_NATIVE_4K_OSD", "LUMON_NO_AFBC"] {
            if let Ok(val) = std::env::var(key) {
                if !val.is_empty() {
                    c.arg(format!("{key}={val}"));
                }
            }
        }
        c.arg(&cfg.bin);
        c
    } else {
        let mut c = Command::new(&cfg.bin);
        c.env("HOME", "/tmp")
            .env("XDG_RUNTIME_DIR", "/tmp")
            .env("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS", "1")
            .env("WEBKIT_SKIA_ENABLE_CPU_RENDERING", "0")
            .env("LUMON_CONTROL_SOCKET", CTRL_SOCKET_INNER);
        c
    };
    cmd.args(["--url", &url, "--mode", mode, "--alpha"]);
    for arg in &cfg.extra_args {
        if !arg.is_empty() {
            cmd.arg(arg);
        }
    }
    if let Some(log_path) = &cfg.log_path {
        if let Ok(meta) = std::fs::metadata(log_path) {
            if meta.len() > 1_000_000 {
                let _ = std::fs::write(log_path, b"");
            }
        }
        if let Ok(out) = OpenOptions::new().create(true).append(true).open(log_path) {
            if let Ok(err) = out.try_clone() {
                cmd.stdout(Stdio::from(out)).stderr(Stdio::from(err));
            }
        }
    }
    match cmd.spawn() {
        Ok(child) => {
            eprintln!("shell: started lumon-shell (pid {}) at {mode}: {page}", child.id());
            Some(child)
        }
        Err(e) => {
            eprintln!("shell: failed to spawn lumon-shell: {e}");
            None
        }
    }
}

fn stop_shell(child: &mut Option<Child>) {
    let Some(mut proc) = child.take() else { return };
    let pid = proc.id() as libc::pid_t;
    unsafe { libc::kill(pid, libc::SIGTERM) };
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Ok(Some(_)) = proc.try_wait() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = proc.kill();
    let _ = proc.wait();
}

fn run_supervisor(cfg: ShellConfig, rx: mpsc::Receiver<ShellCmd>) {
    crate::drm::apply_dv("", true);
    let mut cur_mode = cfg.default_mode.clone();
    let mut cur_page = cfg.initial_page.clone();
    let mut cur_dv = String::new();
    let mut child = spawn_shell(&cfg, &cur_mode, &cur_page);
    let mut restarts = 0u32;

    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(ShellCmd::Switch { mut mode, mut page, mut dv, mut hdr10_plus }) => {
                // Drain any queued switches so only the latest target is applied.
                let mut shutdown_ack = None;
                while let Ok(next) = rx.try_recv() {
                    match next {
                        ShellCmd::Switch { mode: m, page: p, dv: d, hdr10_plus: h } => {
                            mode = m;
                            page = p;
                            dv = d;
                            hdr10_plus = h;
                        }
                        ShellCmd::Shutdown { ack } => {
                            shutdown_ack = Some(ack);
                            break;
                        }
                    }
                }
                if let Some(ack) = shutdown_ack {
                    teardown(&cfg, &mut child, &cur_mode);
                    let _ = ack.send(());
                    return;
                }
                if !cur_dv.is_empty() && dv.is_empty() {
                    crate::drm::wait_dv_off(Duration::from_secs(8));
                }
                stop_shell(&mut child);
                crate::drm::apply_dv(&dv, hdr10_plus);
                cur_mode = mode;
                cur_page = page;
                cur_dv = dv;
                restarts = 0;
                child = spawn_shell(&cfg, &cur_mode, &cur_page);
            }
            Ok(ShellCmd::Shutdown { ack }) => {
                teardown(&cfg, &mut child, &cur_mode);
                let _ = ack.send(());
                return;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                teardown(&cfg, &mut child, &cur_mode);
                return;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(proc) = child.as_mut() {
                    if let Ok(Some(status)) = proc.try_wait() {
                        eprintln!("shell: lumon-shell exited ({status}), restart {}/50", restarts + 1);
                        child = None;
                        if restarts < 50 {
                            restarts += 1;
                            thread::sleep(Duration::from_secs(1));
                            child = spawn_shell(&cfg, &cur_mode, &cur_page);
                        }
                    }
                }
            }
        }
    }
}

fn teardown(cfg: &ShellConfig, child: &mut Option<Child>, cur_mode: &str) {
    crate::drm::wait_dv_off(Duration::from_secs(8));
    stop_shell(child);
    crate::drm::apply_dv("", true);
    let _ = std::fs::write("/sys/class/tsync/enable", "1");
    let display_mode = std::fs::read_to_string("/sys/class/display/mode").unwrap_or_default();
    if display_mode.trim() != cfg.default_mode || cur_mode != cfg.default_mode {
        let mut reset_child = spawn_shell(cfg, &cfg.default_mode, "about:blank");
        thread::sleep(Duration::from_secs(2));
        stop_shell(&mut reset_child);
    }
}
