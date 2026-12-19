//! QEMU and the kernel's sockets, for the fantastic OS checks (Phase 9, #54; Phase 10, #55).
//! [`super::boot`] (the kiosk) and [`super::system`] (the system canvas) share it.
//!
//! * [`Vm`] — QEMU and everything that talks to it: QMP, the guest agent, the forwarders.
//!   `start(true)` adds a sound card.
//! * forwards — `hostfwd` reaches the guest's NIC, never its loopback, so a socat in the
//!   guest listens on 18765 ([`HOME_FORWARD`]: the home kernel) and 18766 ([`SYSTEM_FORWARD`]:
//!   the system canvas), each behind its `hostfwd`.
//! * [`Guest`] — what the steps use of a guest, so a step is tested against a stub.

pub use super::kclient::HOME_FORWARD;
use super::{log, Fail, Res, Watch};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

/// The guest-side forwarder of the system canvas, and the host's end of QEMU's hostfwd.
pub const SYSTEM_FORWARD: u16 = 18766;
/// How often `wait_agent` offers the guest agent a new guest-sync, in s.
pub const SYNC_EVERY: f64 = 2.0;

// ── base64 (the guest agent's output channels) ───────────────────────────────

/// Standard base64, padding optional, whitespace ignored; `None` for anything else.
#[must_use]
pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

/// Standard base64 with padding.
#[must_use]
pub fn b64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for ch in data.chunks(3) {
        let n = (u32::from(ch[0]) << 16)
            | (u32::from(*ch.get(1).unwrap_or(&0)) << 8)
            | u32::from(*ch.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= ch.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

// ── the command line ─────────────────────────────────────────────────────────

/// A binary PPM (`P6`, maxval 255): (width, height, RGB pixels).
///
/// # Errors
/// Anything else, naming what is wrong.
pub fn parse_ppm(data: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    let mut pos = 0;
    let mut tokens: Vec<&[u8]> = Vec::new();
    while tokens.len() < 4 {
        while pos < data.len() && data[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos < data.len() && data[pos] == b'#' {
            while pos < data.len() && data[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        let start = pos;
        while pos < data.len() && !data[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if start == pos {
            return Err("ppm: truncated header".into());
        }
        tokens.push(&data[start..pos]);
    }
    let text = |t: &[u8]| String::from_utf8_lossy(t).into_owned();
    if tokens[0] != b"P6" {
        return Err(format!("ppm: magic {:?}, not P6", text(tokens[0])));
    }
    let num = |t: &[u8]| text(t).parse::<i64>();
    let (Ok(width), Ok(height), Ok(top)) = (num(tokens[1]), num(tokens[2]), num(tokens[3])) else {
        return Err(format!(
            "ppm: bad header {:?}",
            tokens.iter().map(|t| text(t)).collect::<Vec<_>>()
        ));
    };
    if width <= 0 || height <= 0 {
        return Err(format!("ppm: size {width}x{height}"));
    }
    if top != 255 {
        return Err(format!("ppm: maxval {top}, not 255"));
    }
    pos += 1; // the single whitespace byte after maxval
    let pixels = data.get(pos..).unwrap_or(&[]);
    let (w, h) = (width as usize, height as usize);
    if pixels.len() != w * h * 3 {
        return Err(format!(
            "ppm: {} pixel bytes, {w}x{h} needs {}",
            pixels.len(),
            w * h * 3
        ));
    }
    Ok((w, h, pixels.to_vec()))
}

/// The sound device, a null backend (the issue's PR C): the guest sees a card, nothing plays.
///
/// # Errors
/// An unknown arch.
pub fn audio_argv(arch: &str) -> Result<Vec<String>, String> {
    let v: &[&str] = match arch {
        "x86-64" => &[
            "-audiodev",
            "none,id=snd0",
            "-device",
            "intel-hda",
            "-device",
            "hda-duplex,audiodev=snd0",
        ],
        "arm64" => &[
            "-audiodev",
            "none,id=snd0",
            "-device",
            "virtio-sound-pci,audiodev=snd0",
        ],
        _ => return Err(format!("unknown arch {arch:?}")),
    };
    Ok(v.iter().map(ToString::to_string).collect())
}

/// The QEMU command line (the issue's §5.1). `snapshot=on` keeps the image pristine.
///
/// The NIC forwards the home's port ([`HOME_FORWARD`]) and the system canvas's
/// ([`SYSTEM_FORWARD`]); `audio` adds a sound card.
///
/// # Errors
/// An unknown arch.
pub fn qemu_argv(arch: &str, image: &Path, out: &Path, audio: bool) -> Result<Vec<String>, String> {
    let s = |x: &str| x.to_string();
    let (qmp, qga) = (out.join("qmp.sock"), out.join("qga.sock"));
    let mut argv: Vec<String> = match arch {
        "x86-64" => vec![
            s("qemu-system-x86_64"),
            s("-machine"),
            s("q35,accel=kvm:tcg"),
            s("-cpu"),
            s("max"),
            s("-drive"),
            s("if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd"),
            s("-drive"),
            format!(
                "if=pflash,format=raw,file={}",
                out.join("OVMF_VARS_4M.fd").display()
            ),
            s("-device"),
            s("virtio-vga"),
            s("-device"),
            s("qemu-xhci"),
            s("-device"),
            s("usb-kbd"),
            s("-device"),
            s("usb-tablet"),
        ],
        "arm64" => vec![
            s("qemu-system-aarch64"),
            s("-machine"),
            s("virt,accel=kvm:tcg"),
            s("-cpu"),
            s("max"),
            s("-drive"),
            s("if=pflash,format=raw,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.fd"),
            s("-drive"),
            format!(
                "if=pflash,format=raw,file={}",
                out.join("AAVMF_VARS.fd").display()
            ),
            s("-device"),
            s("virtio-gpu-pci"),
            s("-device"),
            s("virtio-keyboard-pci"),
            s("-device"),
            s("virtio-tablet-pci"),
        ],
        _ => return Err(format!("unknown arch {arch:?}")),
    };
    let fwd: Vec<String> = [HOME_FORWARD, SYSTEM_FORWARD]
        .iter()
        .map(|p| format!("hostfwd=tcp:127.0.0.1:{p}-:{p}"))
        .collect();
    argv.extend([
        s("-smp"),
        s("2"),
        s("-m"),
        s("4096"),
        s("-drive"),
        format!("if=virtio,format=raw,file={},snapshot=on", image.display()),
        s("-display"),
        s("none"),
        s("-nic"),
        format!("user,model=virtio-net-pci,{}", fwd.join(",")),
        s("-qmp"),
        format!("unix:{},server=on,wait=off", qmp.display()),
        s("-chardev"),
        format!("socket,id=qga0,path={},server=on,wait=off", qga.display()),
        s("-device"),
        s("virtio-serial-pci"),
        s("-device"),
        s("virtserialport,chardev=qga0,name=org.qemu.guest_agent.0"),
        s("-serial"),
        format!("file:{}", out.join("serial.log").display()),
    ]);
    if audio {
        argv.extend(audio_argv(arch)?);
    }
    Ok(argv)
}

/// The firmware's variable store QEMU writes to (copied into --out).
#[must_use]
pub fn vars_firmware(arch: &str) -> PathBuf {
    PathBuf::from(if arch == "x86-64" {
        "/usr/share/OVMF/OVMF_VARS_4M.fd"
    } else {
        "/usr/share/AAVMF/AAVMF_VARS.fd"
    })
}

// ── the channels ─────────────────────────────────────────────────────────────

/// What a [`Chan`] asks when its peer goes: is QEMU still there?
pub type AliveFn = Arc<dyn Fn() -> Res<()> + Send + Sync>;

#[cfg(test)]
pub(crate) static TEST_SNDBUF: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// A line-delimited JSON channel on a unix socket (QMP, the guest agent).
pub struct Chan {
    path: PathBuf,
    alive: AliveFn,
    buf: Vec<u8>,
    sock: UnixStream,
}

impl Chan {
    /// Connect to `path`, retrying for `wait` s while QEMU creates the socket.
    ///
    /// # Errors
    /// QEMU exited, or the socket was not connectable in time.
    pub async fn connect(path: &Path, wait: f64, alive: AliveFn) -> Res<Self> {
        let end = Instant::now() + Duration::from_secs_f64(wait);
        loop {
            alive()?;
            match UnixStream::connect(path).await {
                Ok(sock) => {
                    #[cfg(test)]
                    {
                        use std::os::fd::AsRawFd;
                        let n = TEST_SNDBUF.load(std::sync::atomic::Ordering::SeqCst);
                        if n > 0 {
                            // SAFETY: a plain setsockopt on a socket this function owns.
                            unsafe {
                                libc::setsockopt(
                                    sock.as_raw_fd(),
                                    libc::SOL_SOCKET,
                                    libc::SO_SNDBUF,
                                    std::ptr::addr_of!(n).cast(),
                                    4,
                                );
                            }
                        }
                    }
                    return Ok(Self::from_stream(path, sock, alive));
                }
                Err(e) => {
                    if Instant::now() > end {
                        let name = path
                            .file_name()
                            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                        return Err(fail!("{name}: not connectable within {wait} s: {e}"));
                    }
                    // NO EVENT: the guest's socket opens with no notice to the host
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
        }
    }

    /// A channel on a stream already connected.
    #[must_use]
    pub fn from_stream(path: &Path, sock: UnixStream, alive: AliveFn) -> Self {
        Self {
            path: path.to_path_buf(),
            alive,
            buf: Vec::new(),
            sock,
        }
    }

    fn name(&self) -> String {
        self.path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }

    /// Send one object, as one line (its own bound of 30 s).
    ///
    /// # Errors
    /// The socket did not take it.
    pub async fn send(&mut self, obj: &Value) -> Res<()> {
        let mut line = obj.to_string().into_bytes();
        line.push(b'\n');
        tokio::time::timeout(Duration::from_secs(30), self.sock.write_all(&line))
            .await
            .map_err(|_| fail!("{}: not writable within 30 s", self.name()))??;
        Ok(())
    }

    /// Whether the socket takes a short write now: `poll(POLLOUT)` with a zero timeout on
    /// the raw fd (tokio's cached readiness can say writable while the buffer is full).
    /// QEMU reads the guest agent's socket only while the guest has its port open, so
    /// before qemu-ga starts the writes queue up until the socket's buffer is full.
    #[must_use]
    pub fn writable(&self) -> bool {
        use std::os::fd::AsRawFd;
        let mut p = libc::pollfd {
            fd: self.sock.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: one valid pollfd, and a zero timeout: poll only reads the fd's state.
        let n = unsafe { libc::poll(&mut p, 1, 0) };
        n > 0 && p.revents & libc::POLLOUT != 0
    }

    /// The next JSON line, or `None` after `timeout` s.
    ///
    /// # Errors
    /// The peer closed (QEMU went), or a line is not JSON.
    pub async fn recv(&mut self, timeout: f64) -> Res<Option<Value>> {
        let end = Instant::now() + Duration::from_secs_f64(timeout.max(0.0));
        loop {
            if let Some(i) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=i).collect();
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                return Ok(Some(serde_json::from_slice(&line)?));
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let mut chunk = vec![0u8; 65536];
            match tokio::time::timeout(left, self.sock.read(&mut chunk)).await {
                Err(_) => return Ok(None),
                Ok(Err(e)) => return Err(fail!("{}: {e}", self.name())),
                Ok(Ok(0)) => {
                    (self.alive)()?;
                    return Err(fail!("{}: closed by QEMU", self.name()));
                }
                Ok(Ok(n)) => self.buf.extend_from_slice(&chunk[..n]),
            }
        }
    }
}

// ── the guest ────────────────────────────────────────────────────────────────

/// What the steps use of a guest: its agent, its keyboard, its screen, its forwarders.
/// [`Vm`] is the real one; a test's stub records what it is asked.
#[allow(async_fn_in_trait)]
pub trait Guest: Watch {
    /// Run `argv` in the guest as root; (exit code, stdout, stderr).
    async fn ga_run(&self, argv: &[&str], timeout: f64) -> Res<(i64, String, String)>;
    /// Start `argv` in the guest and leave it running; its pid.
    async fn ga_spawn(&self, argv: &[&str]) -> Res<u64>;
    /// The guest's socat, by the port it listens on: its pid.
    fn forwarders(&self) -> &Mutex<HashMap<u16, u64>>;
    /// Press and release `qcodes` together on the guest's keyboard.
    async fn send_keys(&self, qcodes: &[&str]) -> Res<()>;
    /// `<out>/<name>.ppm` (parsed and returned) and `<name>.png` (for the humans).
    async fn screendump(&self, name: &str) -> Res<(usize, usize, Vec<u8>)>;

    /// A call to `home` the way a page makes one: through `user`, over the home's forward.
    async fn home_call(
        &self,
        port: u16,
        payload: Value,
    ) -> Result<Value, super::kclient::CallError> {
        super::kclient::forward_call(port, "home", payload, 10.0, HOME_FORWARD, None, None).await
    }

    /// A call to agent `target` of the system canvas, through its `user`, over the system forward.
    async fn sys_call(
        &self,
        port: u16,
        target: &str,
        payload: Value,
        timeout: f64,
    ) -> Result<Value, super::kclient::CallError> {
        super::kclient::forward_call(port, target, payload, timeout, SYSTEM_FORWARD, None, None)
            .await
    }

    /// `path` through the home's forward: 200 with `marker` in the body.
    async fn page_served(&self, port: u16, path: &str, marker: &str) -> bool {
        super::kclient::page_served(port, path, marker, HOME_FORWARD, None).await
    }

    /// `sh -c script` in the guest; stdout, or a failure with its output.
    async fn sh(&self, script: &str, timeout: f64) -> Res<String> {
        let (code, out, err) = self.ga_run(&["/bin/sh", "-c", script], timeout).await?;
        if code != 0 {
            return Err(fail!(
                "guest `{script}` exited {code}: {} {}",
                out.trim(),
                err.trim()
            ));
        }
        Ok(out)
    }

    /// socat in the guest: 0.0.0.0:`via` -> the kernel's loopback `port`; one per `via`
    /// ([`HOME_FORWARD`] for the home, [`SYSTEM_FORWARD`] for the system canvas). A second
    /// forward on the same `via` replaces the first.
    ///
    /// QEMU's hostfwd delivers to the guest's NIC address, never to its loopback.
    async fn forward(&self, port: u16, via: u16) -> Res<()> {
        let old = self.forwarders().lock().expect("forwarders").remove(&via);
        if let Some(pid) = old {
            self.sh(&format!("kill {pid}"), 60.0).await?;
        }
        let pid = self
            .ga_spawn(&[
                "/usr/bin/socat",
                &format!("TCP-LISTEN:{via},fork,reuseaddr"),
                &format!("TCP:127.0.0.1:{port}"),
            ])
            .await?;
        self.forwarders()
            .lock()
            .expect("forwarders")
            .insert(via, pid);
        log(&format!(
            "forwarder: host 127.0.0.1:{via} -> guest 127.0.0.1:{port} (socat pid {pid})"
        ));
        Ok(())
    }
}

/// QEMU and everything that talks to it: QMP, the guest agent, the forwarder.
pub struct Vm {
    image: PathBuf,
    arch: String,
    /// The run's output folder.
    pub out: PathBuf,
    proc: Arc<Mutex<Option<tokio::process::Child>>>,
    qmp: tokio::sync::Mutex<Option<Chan>>,
    qga: tokio::sync::Mutex<Option<Chan>>,
    forwarders: Mutex<HashMap<u16, u64>>,
    /// How long a QMP or guest-agent reply is waited for, in s.
    pub reply_wait: f64,
    /// How often `wait_agent` offers a new guest-sync, in s.
    pub sync_every: f64,
}

fn serial_tail_of(out: &Path, lines: usize) -> String {
    match std::fs::read(out.join("serial.log")) {
        Ok(b) => {
            let text = String::from_utf8_lossy(&b).into_owned();
            let all: Vec<&str> = text.lines().collect();
            all[all.len().saturating_sub(lines)..].join("\n")
        }
        Err(e) => format!("(no serial.log: {e})"),
    }
}

fn alive_of(proc: &Arc<Mutex<Option<tokio::process::Child>>>, out: &Path) -> Res<()> {
    let mut g = proc.lock().expect("qemu");
    if let Some(c) = g.as_mut() {
        if let Ok(Some(st)) = c.try_wait() {
            return Err(fail!(
                "qemu exited with {}; serial.log ends:\n{}",
                st.code()
                    .map_or_else(|| "a signal".to_string(), |c| c.to_string()),
                serial_tail_of(out, 40)
            ));
        }
    }
    Ok(())
}

impl Vm {
    /// A VM of `image` (not started).
    #[must_use]
    pub fn new(image: &Path, arch: &str, out: &Path) -> Self {
        Self {
            image: image.to_path_buf(),
            arch: arch.into(),
            out: out.to_path_buf(),
            proc: Arc::new(Mutex::new(None)),
            qmp: tokio::sync::Mutex::new(None),
            qga: tokio::sync::Mutex::new(None),
            forwarders: Mutex::new(HashMap::new()),
            reply_wait: 30.0,
            sync_every: SYNC_EVERY,
        }
    }

    fn alive_fn(&self) -> AliveFn {
        let (proc, out) = (self.proc.clone(), self.out.clone());
        Arc::new(move || alive_of(&proc, &out))
    }

    /// The argv `start` hands to the process.
    ///
    /// # Errors
    /// An unknown arch.
    pub fn argv(&self, audio: bool) -> Res<Vec<String>> {
        qemu_argv(&self.arch, &self.image, &self.out, audio).map_err(Fail)
    }

    /// Start QEMU; `audio` gives the guest a sound card.
    ///
    /// # Errors
    /// QEMU cannot start.
    pub fn start(&self, audio: bool) -> Res<()> {
        let fw = vars_firmware(&self.arch);
        std::fs::copy(&fw, self.out.join(fw.file_name().unwrap_or_default()))?;
        let argv = self.argv(audio)?;
        log(&format!("qemu: {}", argv.join(" ")));
        let outf = std::fs::File::create(self.out.join("qemu.out"))?;
        let child = tokio::process::Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(std::process::Stdio::null())
            .stdout(outf.try_clone()?)
            .stderr(outf)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| fail!("{}: {e}", argv[0]))?;
        *self.proc.lock().expect("qemu") = Some(child);
        Ok(())
    }

    /// The serial log's tail.
    #[must_use]
    pub fn serial_tail(&self, lines: usize) -> String {
        serial_tail_of(&self.out, lines)
    }

    /// QMP `quit`, then reap QEMU (killed only if it does not go).
    pub async fn quit(&self) {
        let running = matches!(
            self.proc
                .lock()
                .expect("qemu")
                .as_mut()
                .map(tokio::process::Child::try_wait),
            Some(Ok(None))
        );
        if !running {
            return;
        }
        if let Err(e) = self.qmp_call("quit", None).await {
            log(&format!("qmp quit: {e}"));
        }
        let child = self.proc.lock().expect("qemu").take();
        if let Some(mut c) = child {
            if tokio::time::timeout(Duration::from_secs(30), c.wait())
                .await
                .is_err()
            {
                log("qemu did not exit within 30 s of quit: killing it");
                let _ = c.kill().await;
            }
        }
    }

    /// One QMP command (the connection and its handshake on the first).
    ///
    /// # Errors
    /// No greeting, QEMU's error, or no reply in time.
    pub async fn qmp_call(&self, command: &str, arguments: Option<Value>) -> Res<Value> {
        let mut g = self.qmp.lock().await;
        if g.is_none() {
            let mut ch = Chan::connect(&self.out.join("qmp.sock"), 30.0, self.alive_fn()).await?;
            if ch.recv(10.0).await?.is_none_or(|m| {
                m.get("QMP")
                    .is_none_or(|q| q.is_null() || q == &json!(false))
            }) {
                return Err(fail!("qmp: no greeting"));
            }
            ch.send(&json!({"execute": "qmp_capabilities"})).await?;
            self.qmp_reply(&mut ch, "qmp_capabilities").await?;
            *g = Some(ch);
        }
        let ch = g.as_mut().expect("qmp");
        let frame = match arguments {
            Some(a) => json!({"execute": command, "arguments": a}),
            None => json!({"execute": command}),
        };
        ch.send(&frame).await?;
        self.qmp_reply(ch, command).await
    }

    async fn qmp_reply(&self, ch: &mut Chan, command: &str) -> Res<Value> {
        let end = Instant::now() + Duration::from_secs_f64(self.reply_wait);
        while Instant::now() < end {
            self.alive()?;
            let Some(m) = ch.recv(1.0).await? else {
                continue;
            };
            if m.get("event").is_some() {
                continue; // asynchronous events are not replies
            }
            if let Some(e) = m.get("error") {
                return Err(fail!("qmp {command}: {e}"));
            }
            return Ok(m.get("return").cloned().unwrap_or(Value::Null));
        }
        Err(fail!(
            "qmp {command}: no reply within {} s",
            self.reply_wait
        ))
    }

    /// `guest-sync` every `sync_every` s until the reply carries our id. A sync is sent
    /// only while the socket takes it: a slow boot (arm64 on TCG) would otherwise fill the
    /// unread socket and block the send. The queued syncs reach qemu-ga once it starts; it
    /// answers each, and only the newest id counts.
    ///
    /// # Errors
    /// The agent did not answer in time, or QEMU exited.
    pub async fn wait_agent(&self, timeout: f64) -> Res<()> {
        let mut ch = Chan::connect(&self.out.join("qga.sock"), timeout, self.alive_fn()).await?;
        let end = Instant::now() + Duration::from_secs_f64(timeout);
        let mut n: Option<i64> = None; // the newest sync's id
        let mut counter = 0i64;
        while Instant::now() < end {
            self.alive()?;
            if ch.writable() {
                counter += 1;
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| i64::from(d.subsec_nanos()));
                let id = (nanos.wrapping_mul(2_654_435_761).wrapping_add(counter)) & 0x7fff_ffff;
                // a send that does not go through (a full buffer) is "not yet", not an abort
                let frame = json!({"execute": "guest-sync", "arguments": {"id": id}});
                match tokio::time::timeout(
                    Duration::from_secs_f64(self.sync_every.max(0.5)),
                    ch.send(&frame),
                )
                .await
                {
                    Ok(Ok(())) => n = Some(id),
                    _ => log("guest agent: a sync did not go through yet"),
                }
            }
            let end_try = Instant::now() + Duration::from_secs_f64(self.sync_every);
            while Instant::now() < end_try {
                let left = end_try
                    .saturating_duration_since(Instant::now())
                    .as_secs_f64()
                    .max(0.1);
                if let Some(m) = ch.recv(left).await? {
                    if n.is_some() && m.get("return").and_then(Value::as_i64) == n {
                        *self.qga.lock().await = Some(ch);
                        return Ok(());
                    }
                }
            }
        }
        Err(fail!(
            "the guest agent did not answer within {timeout} s; serial.log ends:\n{}",
            self.serial_tail(40)
        ))
    }

    async fn ga(&self, command: &str, arguments: Value) -> Res<Value> {
        let mut g = self.qga.lock().await;
        let Some(ch) = g.as_mut() else {
            return Err(fail!("the guest agent is not connected"));
        };
        ch.send(&json!({"execute": command, "arguments": arguments}))
            .await?;
        let Some(m) = ch.recv(self.reply_wait).await? else {
            return Err(fail!(
                "guest agent {command}: no reply within {} s",
                self.reply_wait
            ));
        };
        if let Some(e) = m.get("error") {
            return Err(fail!("guest agent {command}: {e}"));
        }
        Ok(m.get("return").cloned().unwrap_or(Value::Null))
    }
}

impl Watch for Vm {
    /// Fails, with the serial log's tail, once QEMU has exited.
    fn alive(&self) -> Res<()> {
        alive_of(&self.proc, &self.out)
    }
}

impl Guest for Vm {
    async fn ga_run(&self, argv: &[&str], timeout: f64) -> Res<(i64, String, String)> {
        let r = self
            .ga(
                "guest-exec",
                json!({"path": argv[0], "arg": &argv[1..], "capture-output": true}),
            )
            .await?;
        let pid = r["pid"].clone();
        let end = Instant::now() + Duration::from_secs_f64(timeout);
        while Instant::now() < end {
            self.alive()?;
            let st = self.ga("guest-exec-status", json!({"pid": pid})).await?;
            if st["exited"].as_bool().unwrap_or(false) {
                let code = st
                    .get("exitcode")
                    .and_then(Value::as_i64)
                    .unwrap_or_else(|| -st.get("signal").and_then(Value::as_i64).unwrap_or(1));
                let dec = |k: &str| {
                    String::from_utf8_lossy(
                        &b64_decode(st[k].as_str().unwrap_or("")).unwrap_or_default(),
                    )
                    .into_owned()
                };
                return Ok((code, dec("out-data"), dec("err-data")));
            }
            // NO EVENT: the guest agent's exec status is read by asking; it pushes nothing
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Err(fail!("guest {argv:?}: not finished within {timeout} s"))
    }

    async fn ga_spawn(&self, argv: &[&str]) -> Res<u64> {
        let r = self
            .ga(
                "guest-exec",
                json!({"path": argv[0], "arg": &argv[1..], "capture-output": false}),
            )
            .await?;
        r["pid"]
            .as_u64()
            .ok_or_else(|| fail!("guest-exec answered {r}, not a pid"))
    }

    fn forwarders(&self) -> &Mutex<HashMap<u16, u64>> {
        &self.forwarders
    }

    async fn send_keys(&self, qcodes: &[&str]) -> Res<()> {
        let keys: Vec<Value> = qcodes
            .iter()
            .map(|q| json!({"type": "qcode", "data": q}))
            .collect();
        self.qmp_call("send-key", Some(json!({"keys": keys})))
            .await
            .map(|_| ())
    }

    async fn screendump(&self, name: &str) -> Res<(usize, usize, Vec<u8>)> {
        let ppm = self.out.join(format!("{name}.ppm"));
        self.qmp_call(
            "screendump",
            Some(json!({"filename": ppm.to_string_lossy()})),
        )
        .await?;
        self.qmp_call("screendump", Some(json!({"filename": self.out.join(format!("{name}.png")).to_string_lossy(), "format": "png"}))).await?;
        let bytes = std::fs::read(&ppm).map_err(|e| fail!("{name}.ppm: {e}"))?;
        parse_ppm(&bytes).map_err(|e| fail!("{name}.ppm: {e}"))
    }
}

/// A stand-in for the steps' tests: a [`Guest`] that only records.
#[cfg(test)]
pub(crate) mod stub {
    use super::*;

    /// What the stub guest was asked, in order.
    #[derive(Debug, Clone, PartialEq)]
    pub enum Event {
        Spawn(Vec<String>, u64),
        Sh(String),
    }

    /// A guest whose agent only records what it spawned and what shell it ran.
    pub struct FakeGuest {
        pub events: Mutex<Vec<Event>>,
        next_pid: Mutex<u64>,
        forwarders: Mutex<HashMap<u16, u64>>,
    }

    impl FakeGuest {
        pub fn new() -> Self {
            Self {
                events: Mutex::default(),
                next_pid: Mutex::new(100),
                forwarders: Mutex::default(),
            }
        }
    }

    impl Watch for FakeGuest {
        fn alive(&self) -> Res<()> {
            Ok(())
        }
    }

    impl Guest for FakeGuest {
        async fn ga_run(&self, argv: &[&str], _timeout: f64) -> Res<(i64, String, String)> {
            self.events
                .lock()
                .unwrap()
                .push(Event::Sh(argv.last().unwrap_or(&"").to_string()));
            Ok((0, String::new(), String::new()))
        }

        async fn ga_spawn(&self, argv: &[&str]) -> Res<u64> {
            let mut n = self.next_pid.lock().unwrap();
            *n += 1;
            self.events.lock().unwrap().push(Event::Spawn(
                argv.iter().map(ToString::to_string).collect(),
                *n,
            ));
            Ok(*n)
        }

        fn forwarders(&self) -> &Mutex<HashMap<u16, u64>> {
            &self.forwarders
        }

        async fn send_keys(&self, _q: &[&str]) -> Res<()> {
            Ok(())
        }

        async fn screendump(&self, _name: &str) -> Res<(usize, usize, Vec<u8>)> {
            Ok((1, 1, vec![0, 0, 0]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::stub::{Event, FakeGuest};
    use super::*;
    use std::future::Future;
    use tokio::net::UnixListener;

    fn ppm(w: usize, h: usize, pixels: &[u8], header: &[u8]) -> Vec<u8> {
        let mut v = header.to_vec();
        v.extend(format!("{w} {h}\n255\n").bytes());
        v.extend(pixels);
        v
    }

    #[test]
    fn a_ppm_reads_its_header_and_pixels() {
        let px: Vec<u8> = (0..12).collect();
        assert_eq!(parse_ppm(&ppm(2, 2, &px, b"P6\n")).unwrap(), (2, 2, px));
        let px = vec![1, 2, 3];
        assert_eq!(
            parse_ppm(&ppm(1, 1, &px, b"P6\n# made by qemu\n")).unwrap(),
            (1, 1, px)
        );
        let px = b"\n\n\n \x00 ".to_vec();
        assert_eq!(
            parse_ppm(&ppm(2, 1, &px, b"P6\n")).unwrap(),
            (2, 1, px),
            "pixel bytes that look like whitespace are pixels"
        );
    }

    #[test]
    fn a_bad_ppm_is_refused() {
        let cases: Vec<(Vec<u8>, &str)> = vec![
            (b"P5\n1 1\n255\n\x00".to_vec(), "magic"),
            (ppm(1, 1, &[0, 0], b"P6\n"), "short"),
            (ppm(1, 1, &[0; 6], b"P6\n"), "long"),
            (
                [b"P6\n1 1\n65535\n".to_vec(), vec![0; 6]].concat(),
                "maxval",
            ),
            (b"P6\n0 1\n255\n".to_vec(), "size"),
            (b"P6\n1".to_vec(), "truncated"),
            (b"P6\nx 1\n255\n\x00\x00\x00".to_vec(), "not a number"),
        ];
        for (bad, why) in cases {
            assert!(parse_ppm(&bad).is_err(), "{why}");
        }
    }

    fn argv(arch: &str) -> Vec<String> {
        qemu_argv(
            arch,
            Path::new("/img/fantastic-os.raw"),
            Path::new("/out"),
            false,
        )
        .unwrap()
    }

    #[test]
    fn the_x86_command_line() {
        let a = argv("x86-64");
        assert_eq!(a[0], "qemu-system-x86_64");
        for want in [
            "q35,accel=kvm:tcg",
            "if=virtio,format=raw,file=/img/fantastic-os.raw,snapshot=on",
            "if=pflash,format=raw,file=/out/OVMF_VARS_4M.fd",
            "virtio-vga",
            "usb-kbd",
        ] {
            assert!(a.contains(&want.to_string()), "{want}");
        }
    }

    #[test]
    fn the_arm64_command_line() {
        let a = argv("arm64");
        assert_eq!(a[0], "qemu-system-aarch64");
        for want in [
            "virt,accel=kvm:tcg",
            "if=pflash,format=raw,file=/out/AAVMF_VARS.fd",
            "virtio-gpu-pci",
            "virtio-keyboard-pci",
        ] {
            assert!(a.contains(&want.to_string()), "{want}");
        }
        assert!(!a.contains(&"usb-kbd".to_string()));
    }

    #[test]
    fn both_command_lines_forward_the_two_ports_and_open_the_channels() {
        assert_eq!((HOME_FORWARD, SYSTEM_FORWARD), (18765, 18766));
        for arch in ["x86-64", "arm64"] {
            for audio in [false, true] {
                let a = qemu_argv(arch, Path::new("/img/x.raw"), Path::new("/out"), audio).unwrap();
                let nic = &a[a.iter().position(|x| x == "-nic").unwrap() + 1];
                assert_eq!(nic, "user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:18765-:18765,hostfwd=tcp:127.0.0.1:18766-:18766", "{arch} {audio}");
                for want in [
                    "unix:/out/qmp.sock,server=on,wait=off",
                    "socket,id=qga0,path=/out/qga.sock,server=on,wait=off",
                    "file:/out/serial.log",
                ] {
                    assert!(a.contains(&want.to_string()), "{want}");
                }
                assert_eq!(
                    a[a.iter().position(|x| x == "-display").unwrap() + 1],
                    "none"
                );
            }
        }
    }

    #[test]
    fn the_sound_card_only_with_audio() {
        for arch in ["x86-64", "arm64"] {
            let a = argv(arch);
            assert!(!a.contains(&"-audiodev".to_string()));
            assert!(
                !a.iter().any(|x| x.contains("hda") || x.contains("sound")),
                "{a:?}"
            );
        }
        let a = qemu_argv("x86-64", Path::new("/i"), Path::new("/o"), true).unwrap();
        let i = a.iter().position(|x| x == "-audiodev").unwrap();
        assert_eq!(
            a[i..],
            [
                "-audiodev",
                "none,id=snd0",
                "-device",
                "intel-hda",
                "-device",
                "hda-duplex,audiodev=snd0"
            ]
        );
        let a = qemu_argv("arm64", Path::new("/i"), Path::new("/o"), true).unwrap();
        let i = a.iter().position(|x| x == "-audiodev").unwrap();
        assert_eq!(
            a[i..],
            [
                "-audiodev",
                "none,id=snd0",
                "-device",
                "virtio-sound-pci,audiodev=snd0"
            ]
        );
        assert_eq!(a[0], "qemu-system-aarch64");
        assert!(!a.contains(&"intel-hda".to_string()));
    }

    #[test]
    fn an_unknown_arch_is_refused_with_or_without_audio() {
        assert!(qemu_argv("riscv", Path::new("/i"), Path::new("/o"), false).is_err());
        assert!(qemu_argv("riscv", Path::new("/i"), Path::new("/o"), true).is_err());
        assert!(audio_argv("riscv").is_err());
    }

    #[test]
    fn the_firmware_stores() {
        assert_eq!(
            vars_firmware("x86-64").file_name().unwrap(),
            "OVMF_VARS_4M.fd"
        );
        assert_eq!(vars_firmware("arm64").file_name().unwrap(), "AAVMF_VARS.fd");
    }

    #[test]
    fn base64_round_trips() {
        for s in ["", "f", "fo", "foo", "foob", "fooba", "foobar", "out\n"] {
            assert_eq!(b64_decode(&b64_encode(s.as_bytes())).unwrap(), s.as_bytes());
        }
        assert_eq!(b64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(b64_decode("b3V0Cg==").unwrap(), b"out\n");
        assert!(b64_decode("a$b").is_none());
    }

    #[tokio::test]
    async fn a_forward_spawns_one_socat_per_via_with_the_exact_command() {
        let vm = FakeGuest::new();
        vm.forward(4242, SYSTEM_FORWARD).await.unwrap();
        assert_eq!(
            *vm.events.lock().unwrap(),
            [Event::Spawn(
                vec![
                    "/usr/bin/socat".into(),
                    "TCP-LISTEN:18766,fork,reuseaddr".into(),
                    "TCP:127.0.0.1:4242".into()
                ],
                101
            )]
        );
        assert_eq!(
            *vm.forwarders().lock().unwrap(),
            HashMap::from([(18766, 101)])
        );
        vm.forward(5000, HOME_FORWARD).await.unwrap();
        assert_eq!(
            vm.events.lock().unwrap().last().unwrap(),
            &Event::Spawn(
                vec![
                    "/usr/bin/socat".into(),
                    "TCP-LISTEN:18765,fork,reuseaddr".into(),
                    "TCP:127.0.0.1:5000".into()
                ],
                102
            )
        );
    }

    #[tokio::test]
    async fn a_forward_on_the_same_via_kills_the_old_socat_first() {
        let vm = FakeGuest::new();
        vm.forward(4242, HOME_FORWARD).await.unwrap();
        vm.forward(4343, HOME_FORWARD).await.unwrap();
        let ev = vm.events.lock().unwrap().clone();
        assert!(
            matches!(
                (&ev[0], &ev[1], &ev[2]),
                (Event::Spawn(..), Event::Sh(_), Event::Spawn(..))
            ),
            "the old one is killed before the new one listens: {ev:?}"
        );
        assert_eq!(ev[1], Event::Sh("kill 101".into()));
        let Event::Spawn(a, _) = &ev[2] else { panic!() };
        assert_eq!(a.last().unwrap(), "TCP:127.0.0.1:4343");
        assert_eq!(
            *vm.forwarders().lock().unwrap(),
            HashMap::from([(18765, 102)]),
            "one socat for the via"
        );
    }

    #[tokio::test]
    async fn two_vias_keep_both_listeners() {
        let vm = FakeGuest::new();
        vm.forward(4242, HOME_FORWARD).await.unwrap();
        vm.forward(4343, SYSTEM_FORWARD).await.unwrap();
        assert_eq!(
            vm.events.lock().unwrap().len(),
            2,
            "neither killed the other"
        );
        assert_eq!(
            *vm.forwarders().lock().unwrap(),
            HashMap::from([(18765, 101), (18766, 102)])
        );
        vm.forward(4444, SYSTEM_FORWARD).await.unwrap();
        assert_eq!(vm.events.lock().unwrap()[2], Event::Sh("kill 102".into()));
        assert_eq!(
            *vm.forwarders().lock().unwrap(),
            HashMap::from([(18765, 101), (18766, 103)])
        );
    }

    // ── the channels, against a fake agent on a unix socket ──────────────────

    type Seen = Arc<Mutex<Vec<Value>>>;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "qemu-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A unix-socket server that speaks QMP or the guest agent's protocol: `handler` gets
    /// the first connection and the list of every command seen.
    fn fake<F, Fut>(path: &Path, handler: F) -> Seen
    where
        F: FnOnce(UnixStream, Seen) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let l = UnixListener::bind(path).unwrap();
        let seen: Seen = Arc::default();
        let s2 = seen.clone();
        tokio::spawn(async move {
            let (c, _) = l.accept().await.unwrap();
            handler(c, s2).await;
        });
        seen
    }

    async fn lines(c: &mut UnixStream, buf: &mut Vec<u8>) -> Option<Value> {
        loop {
            if let Some(i) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=i).collect();
                return Some(serde_json::from_slice(&line).unwrap());
            }
            let mut tmp = [0u8; 4096];
            let n = c.read(&mut tmp).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
    }

    async fn put(c: &mut UnixStream, v: Value) {
        let _ = c.write_all(format!("{v}\n").as_bytes()).await;
    }

    /// A guest agent that answers its first sync with a stale reply before the real one.
    async fn agent(mut c: UnixStream, seen: Seen) {
        let mut buf = Vec::new();
        let mut status_calls = 0;
        while let Some(m) = lines(&mut c, &mut buf).await {
            seen.lock().unwrap().push(m.clone());
            match m["execute"].as_str().unwrap() {
                "guest-sync" => {
                    put(&mut c, json!({"return": 1})).await; // a stale reply to an older sync
                    put(&mut c, json!({"return": m["arguments"]["id"]})).await;
                }
                "guest-exec" => put(&mut c, json!({"return": {"pid": 77}})).await,
                "guest-exec-status" => {
                    status_calls += 1;
                    if status_calls == 1 {
                        put(&mut c, json!({"return": {"exited": false}})).await;
                    } else {
                        put(&mut c, json!({"return": {"exited": true, "exitcode": 3, "out-data": b64_encode(b"out\n"), "err-data": b64_encode(b"err\n")}})).await;
                    }
                }
                _ => {}
            }
        }
    }

    /// A guest agent: answers guest-sync, and each other command with `replies(m)` (None: silence).
    fn guest_replies(
        replies: fn(&Value) -> Option<Value>,
    ) -> impl FnOnce(UnixStream, Seen) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
        move |mut c, seen| {
            Box::pin(async move {
                let mut buf = Vec::new();
                while let Some(m) = lines(&mut c, &mut buf).await {
                    seen.lock().unwrap().push(m.clone());
                    if m["execute"] == "guest-sync" {
                        put(&mut c, json!({"return": m["arguments"]["id"]})).await;
                    } else if let Some(r) = replies(&m) {
                        put(&mut c, r).await;
                    }
                }
            })
        }
    }

    async fn qmp_server(mut c: UnixStream, seen: Seen) {
        put(&mut c, json!({"QMP": {"version": {}}})).await;
        let mut buf = Vec::new();
        while let Some(m) = lines(&mut c, &mut buf).await {
            seen.lock().unwrap().push(m.clone());
            match m["execute"].as_str().unwrap() {
                "send-key" => {
                    put(&mut c, json!({"event": "RESET"})).await; // asynchronous events are not replies
                    put(&mut c, json!({"return": {}})).await;
                }
                "bad" => {
                    put(
                        &mut c,
                        json!({"error": {"class": "GenericError", "desc": "nope"}}),
                    )
                    .await
                }
                _ => put(&mut c, json!({"return": {}})).await,
            }
        }
    }

    fn vm(d: &Path) -> Vm {
        let mut v = Vm::new(Path::new("/img"), "x86-64", d);
        v.sync_every = 0.05;
        v
    }

    #[tokio::test]
    async fn the_guest_agent_runs_and_spawns() {
        let d = dir("agent");
        let seen = fake(&d.join("qga.sock"), agent);
        let vm = vm(&d);
        vm.wait_agent(10.0).await.unwrap();
        let (code, out, err) = vm.ga_run(&["/bin/echo", "x", "y"], 60.0).await.unwrap();
        assert_eq!((code, out.as_str(), err.as_str()), (3, "out\n", "err\n"));
        let exec = seen
            .lock()
            .unwrap()
            .iter()
            .find(|m| m["execute"] == "guest-exec")
            .cloned()
            .unwrap();
        assert_eq!(
            exec["arguments"],
            json!({"path": "/bin/echo", "arg": ["x", "y"], "capture-output": true})
        );
        assert_eq!(vm.ga_spawn(&["/bin/sleep", "9"]).await.unwrap(), 77);
        let spawn = seen
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|m| m["execute"] == "guest-exec")
            .cloned()
            .unwrap();
        assert_eq!(spawn["arguments"]["capture-output"], json!(false));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn the_guest_agent_after_a_slow_boot() {
        // qemu-ga starts late (arm64 on TCG): until then nothing reads the socket, and the
        // syncs fill its buffer (on CI after about 150 s). A small send buffer fills it here
        // within the 2 s; the wait must hold off rather than block on the full socket.
        let d = dir("slow");
        let started = Arc::new(tokio::sync::Notify::new());
        let s2 = started.clone();
        fake(&d.join("qga.sock"), move |c, seen| async move {
            let _ = tokio::time::timeout(Duration::from_secs(10), s2.notified()).await;
            agent(c, seen).await;
        });
        let vm = vm(&d);
        TEST_SNDBUF.store(1024, std::sync::atomic::Ordering::SeqCst);
        let n = started.clone();
        tokio::spawn(async move {
            // NOT A WAIT: the test peer answers late on purpose (the subject: a held reply)
            tokio::time::sleep(Duration::from_secs(2)).await;
            n.notify_one();
        });
        let r = vm.wait_agent(10.0).await;
        TEST_SNDBUF.store(0, std::sync::atomic::Ordering::SeqCst);
        r.unwrap();
        assert_eq!(vm.ga_run(&["/bin/true"], 60.0).await.unwrap().0, 3);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn writable_follows_the_buffer() {
        let (a, mut b) = UnixStream::pair().unwrap();
        {
            use std::os::fd::AsRawFd;
            let n: i32 = 1024;
            // SAFETY: a plain setsockopt on a socket this test owns.
            unsafe {
                libc::setsockopt(
                    a.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_SNDBUF,
                    std::ptr::addr_of!(n).cast(),
                    4,
                )
            };
        }
        let ch = Chan::from_stream(Path::new("qga.sock"), a, Arc::new(|| Ok(())));
        assert!(ch.writable(), "an empty buffer takes a write");
        while ch.sock.try_write(&[b'x'; 512]).is_ok() {}
        assert!(
            !ch.writable(),
            "a full buffer does not (whatever tokio cached)"
        );
        let mut sink = vec![0u8; 1 << 20];
        while tokio::time::timeout(Duration::from_millis(50), b.read(&mut sink))
            .await
            .is_ok_and(|r| r.is_ok_and(|n| n > 0))
        {}
        assert!(ch.writable(), "drained, it does again");
    }

    #[test]
    fn the_vm_hands_its_command_line_to_the_process() {
        let vm = Vm::new(
            Path::new("/img/fantastic-os.raw"),
            "arm64",
            Path::new("/out"),
        );
        assert_eq!(
            vm.argv(false).unwrap(),
            qemu_argv(
                "arm64",
                Path::new("/img/fantastic-os.raw"),
                Path::new("/out"),
                false
            )
            .unwrap()
        );
        assert!(vm
            .argv(true)
            .unwrap()
            .contains(&"virtio-sound-pci,audiodev=snd0".to_string()));
        assert!(!vm.argv(false).unwrap().contains(&"-audiodev".to_string()));
        assert!(Vm::new(Path::new("/i"), "riscv", Path::new("/o"))
            .argv(false)
            .is_err());
    }

    #[tokio::test]
    async fn sh_fails_with_the_output() {
        let d = dir("sh");
        fake(&d.join("qga.sock"), agent);
        let vm = vm(&d);
        vm.wait_agent(10.0).await.unwrap();
        let e = vm.sh("false", 60.0).await.unwrap_err();
        assert!(e.0.contains("exited 3"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn qmp_sends_keys_and_refuses_an_error() {
        let d = dir("qmp");
        let seen = fake(&d.join("qmp.sock"), qmp_server);
        let vm = vm(&d);
        vm.send_keys(&["ctrl", "0"]).await.unwrap();
        let cmds: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|m| m["execute"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(cmds, ["qmp_capabilities", "send-key"]);
        assert_eq!(
            seen.lock().unwrap()[1]["arguments"],
            json!({"keys": [{"type": "qcode", "data": "ctrl"}, {"type": "qcode", "data": "0"}]})
        );
        let e = vm.qmp_call("bad", None).await.unwrap_err();
        assert!(e.0.contains("nope"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    async fn agent_vm(d: &Path, replies: fn(&Value) -> Option<Value>) -> Vm {
        fake(&d.join("qga.sock"), guest_replies(replies));
        let vm = vm(d);
        vm.wait_agent(10.0).await.unwrap();
        vm
    }

    #[tokio::test]
    async fn guest_agent_errors_are_failures() {
        let d = dir("gaerr");
        let vm = agent_vm(&d, |_| Some(json!({"error": {"desc": "denied"}}))).await;
        let e = vm.ga_run(&["/bin/true"], 60.0).await.unwrap_err();
        assert!(
            e.0.starts_with("guest agent guest-exec: ") && e.0.contains("denied"),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_guest_agent_reply_that_never_comes_fails() {
        let d = dir("ganone");
        let mut vm = agent_vm(&d, |_| None).await;
        vm.reply_wait = 0.3;
        let e = vm.ga_run(&["/bin/true"], 60.0).await.unwrap_err();
        assert!(
            e.0.contains("guest agent guest-exec: no reply within 0.3 s"),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn the_guest_agent_not_connected() {
        let e = vm(Path::new("/nowhere"))
            .ga_run(&["/bin/true"], 60.0)
            .await
            .unwrap_err();
        assert!(e.0.contains("the guest agent is not connected"), "{e}");
    }

    #[tokio::test]
    async fn a_run_that_never_finishes_fails_at_its_timeout() {
        let d = dir("never");
        let vm = agent_vm(&d, |m| {
            Some(if m["execute"] == "guest-exec" {
                json!({"return": {"pid": 5}})
            } else {
                json!({"return": {"exited": false}})
            })
        })
        .await;
        let e = vm.ga_run(&["/bin/sleep", "9"], 0.3).await.unwrap_err();
        assert!(e.0.contains("not finished within 0.3 s"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_run_killed_by_a_signal_is_its_negative_number() {
        let d = dir("sig");
        let vm = agent_vm(&d, |m| {
            Some(if m["execute"] == "guest-exec" {
                json!({"return": {"pid": 5}})
            } else {
                json!({"return": {"exited": true, "signal": 9}})
            })
        })
        .await;
        assert_eq!(
            vm.ga_run(&["/bin/sleep", "9"], 60.0).await.unwrap(),
            (-9, String::new(), String::new())
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn qmp_without_a_greeting_fails() {
        let d = dir("nogreet");
        fake(&d.join("qmp.sock"), |mut c, _| async move {
            put(&mut c, json!({"return": {}})).await
        });
        let e = vm(&d).qmp_call("query-status", None).await.unwrap_err();
        assert!(e.0.contains("qmp: no greeting"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn qmp_with_no_reply_fails() {
        let d = dir("qmpsilent");
        fake(&d.join("qmp.sock"), |mut c, seen| async move {
            put(&mut c, json!({"QMP": {"version": {}}})).await;
            let mut buf = Vec::new();
            while let Some(m) = lines(&mut c, &mut buf).await {
                seen.lock().unwrap().push(m.clone());
                if m["execute"] != "bad" {
                    put(&mut c, json!({"return": {}})).await;
                }
            }
        });
        let mut vm = vm(&d);
        vm.qmp_call("ok", None).await.unwrap(); // the handshake
        vm.reply_wait = 1.5;
        let e = vm.qmp_call("bad", None).await.unwrap_err();
        assert!(e.0.contains("qmp bad: no reply within 1.5 s"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_channel_not_connectable() {
        let d = dir("missing");
        let e = Chan::connect(&d.join("missing.sock"), 0.3, Arc::new(|| Ok(())))
            .await
            .err()
            .unwrap();
        assert!(
            e.0.contains("missing.sock: not connectable within 0.3 s"),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    fn pair_chan(alive: AliveFn) -> (Chan, tokio::net::UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        (Chan::from_stream(Path::new("qmp.sock"), a, alive), b)
    }

    #[tokio::test]
    async fn recv_frames_lines_split_across_chunks() {
        let (mut ch, mut peer) = pair_chan(Arc::new(|| Ok(())));
        tokio::spawn(async move {
            peer.write_all(b"{\"retu").await.unwrap();
            // NOT A WAIT: the test peer splits its writes in time (the subject: framing across reads)
            tokio::time::sleep(Duration::from_millis(50)).await;
            peer.write_all(b"rn\": 1}\n\n{\"return\": 2}\n{\"ret")
                .await
                .unwrap(); // a blank line, two lines, a split one
                           // NOT A WAIT: as above, the split write is the subject
            tokio::time::sleep(Duration::from_millis(50)).await;
            peer.write_all(b"urn\": 3}\n").await.unwrap();
            // NOT A WAIT: the test peer holds its end open after the last line
            tokio::time::sleep(Duration::from_millis(500)).await;
        });
        assert_eq!(ch.recv(2.0).await.unwrap(), Some(json!({"return": 1})));
        assert_eq!(ch.recv(2.0).await.unwrap(), Some(json!({"return": 2})));
        assert_eq!(ch.recv(2.0).await.unwrap(), Some(json!({"return": 3})));
    }

    #[tokio::test]
    async fn recv_returns_none_on_timeout() {
        let (mut ch, _peer) = pair_chan(Arc::new(|| Ok(())));
        assert_eq!(ch.recv(0.2).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_socket_closed_by_qemu_fails() {
        let asked = Arc::new(Mutex::new(0));
        let a2 = asked.clone();
        let (mut ch, peer) = pair_chan(Arc::new(move || {
            *a2.lock().unwrap() += 1;
            Ok(())
        }));
        drop(peer);
        let e = ch.recv(2.0).await.unwrap_err();
        assert!(e.0.contains("closed by QEMU"), "{e}");
        assert!(*asked.lock().unwrap() > 0, "alive was asked");
    }

    #[tokio::test]
    async fn until_watches_the_vm() {
        struct Gone;
        impl Watch for Gone {
            fn alive(&self) -> Res<()> {
                Err(fail!("qemu exited with 1"))
            }
        }
        let e = super::super::until::<(), _, _>(Some(&Gone), "x", || async { Ok(None) }, 5.0, 0.01)
            .await
            .unwrap_err();
        assert!(e.0.contains("qemu exited"), "{e}");
    }

    #[tokio::test]
    async fn a_finished_qemu_fails_alive_with_the_serial_tail() {
        let d = dir("dead");
        std::fs::write(d.join("serial.log"), "one\ntwo\nthree\n").unwrap();
        let vm = vm(&d);
        let child = tokio::process::Command::new("false").spawn().unwrap();
        *vm.proc.lock().unwrap() = Some(child);
        for _ in 0..50 {
            if vm.alive().is_err() {
                break;
            }
            // NO EVENT: the fake VM's liveness is read on this grain (the subject)
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let e = vm.alive().unwrap_err();
        assert!(
            e.0.contains("qemu exited with 1") && e.0.contains("three"),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
