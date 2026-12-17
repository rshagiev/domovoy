use crate::{
    media::{CameraSource, ReturnAudio},
    protocol::{Command, Endpoints, Selection, SessionId, Setup},
};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Interest, unix::AsyncFd},
    net::UdpSocket,
    process::{Child, Command as Process},
    sync::{Mutex, mpsc, watch},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout},
};

pub const EMPTY_SETUP: &str = "AgEC";
pub const EMPTY_SELECTION: &str = "AQMCAQI=";
const PREPARE_FOR: Duration = Duration::from_secs(15);
const STARTUP: Duration = Duration::from_secs(40);
const FAST_STARTUP: Duration = Duration::from_secs(6);
type Error = Box<dyn std::error::Error + Send + Sync>;

pub struct CameraStream {
    source: CameraSource,
    ffmpeg: PathBuf,
    address: Ipv4Addr,
    state: Mutex<State>,
    status: watch::Sender<u8>,
}

struct State {
    enabled: bool,
    reply: String,
    selected: String,
    slot: Option<Slot>,
}

enum Slot {
    Prepared(Box<Prepared>, Task),
    Playing { id: SessionId, _task: Task },
}

struct Prepared {
    offer: Setup,
    endpoints: Endpoints,
    video: UdpSocket,
    audio: UdpSocket,
}

// Shared sockets stay writable while the child sends. Registering EPOLLOUT
// wakes the parent on every datagram even though it only handles feedback.
enum Port {
    Duplex(UdpSocket),
    Feedback(AsyncFd<std::net::UdpSocket>),
}

impl Port {
    fn feedback(self) -> std::io::Result<Self> {
        match self {
            Self::Duplex(socket) => Ok(Self::Feedback(AsyncFd::with_interest(
                socket.into_std()?,
                Interest::READABLE,
            )?)),
            other => Ok(other),
        }
    }

    async fn recv_from(&self, buf: &mut [u8]) -> std::io::Result<(usize, SocketAddr)> {
        match self {
            Self::Duplex(socket) => socket.recv_from(buf).await,
            Self::Feedback(socket) => {
                socket
                    .async_io(Interest::READABLE, |s| s.recv_from(buf))
                    .await
            }
        }
    }
}

struct MediaTransport {
    video: Port,
    audio: Port,
    video_input: UdpSocket,
    audio_input: UdpSocket,
    video_target: SocketAddr,
    audio_target: SocketAddr,
}

impl MediaTransport {
    async fn forward(
        input: &UdpSocket,
        output: &Port,
        target: SocketAddr,
        buffer: &mut [u8],
    ) -> std::io::Result<bool> {
        let Port::Duplex(output) = output else {
            return Err(std::io::ErrorKind::InvalidInput.into());
        };
        let length = input.recv(buffer).await?;
        output.send_to(&buffer[..length], target).await?;
        Ok(length >= 12 && buffer[0] >> 6 == 2 && !(192..=223).contains(&buffer[1]))
    }
}

struct Task(JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Slot {
    fn id(&self) -> SessionId {
        match self {
            Self::Prepared(s, _) => s.offer.session,
            Self::Playing { id, .. } => *id,
        }
    }
}

impl CameraStream {
    pub fn new(
        source: CameraSource,
        ffmpeg: PathBuf,
        address: Ipv4Addr,
        enabled: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            source,
            ffmpeg,
            address,
            state: Mutex::new(State {
                enabled,
                reply: EMPTY_SETUP.into(),
                selected: EMPTY_SELECTION.into(),
                slot: None,
            }),
            status: watch::channel(if enabled { 0 } else { 2 }).0,
        })
    }

    pub fn subscribe(&self) -> watch::Receiver<u8> {
        self.status.subscribe()
    }

    pub fn streaming_status(&self) -> u8 {
        *self.status.borrow()
    }

    pub async fn reply(&self) -> String {
        self.state.lock().await.reply.clone()
    }

    pub async fn selected(&self) -> String {
        self.state.lock().await.selected.clone()
    }

    pub async fn enabled(&self) -> bool {
        self.state.lock().await.enabled
    }

    pub async fn set_enabled(&self, enabled: bool) {
        let mut state = self.state.lock().await;
        if state.enabled != enabled {
            state.enabled = enabled;
            self.reset(&mut state);
        }
    }

    fn reset(&self, state: &mut State) {
        state.slot = None;
        state.reply = EMPTY_SETUP.into();
        state.selected = EMPTY_SELECTION.into();
        self.status.send_replace(if state.enabled { 0 } else { 2 });
    }

    pub async fn prepare(self: &Arc<Self>, value: &str) -> Result<(), Error> {
        let offer = Setup::parse(value)?;
        let family = if offer.video.is_ipv6() {
            "IPv6"
        } else {
            "IPv4"
        };
        eprintln!("Ufanet camera Setup Endpoints requested: {family}");
        let address = media_address(self.address, offer.video).await?;

        let mut state = self.state.lock().await;
        if !state.enabled {
            return Err("camera streaming is disabled".into());
        }
        if state.slot.is_some() {
            state.reply = offer.busy();
            return Ok(());
        }
        let video = UdpSocket::bind((address, 0)).await?;
        let audio = UdpSocket::bind((address, 0)).await?;
        let mut sync_sources = [0; 8];
        getrandom::fill(&mut sync_sources).map_err(|_| "could not allocate media identifiers")?;
        let endpoints = Endpoints {
            address,
            video_port: video.local_addr()?.port(),
            audio_port: audio.local_addr()?.port(),
            video_ssrc: (u32::from_le_bytes(sync_sources[..4].try_into()?) & 0x7fff_ffff).max(1),
            audio_ssrc: (u32::from_le_bytes(sync_sources[4..].try_into()?) & 0x7fff_ffff).max(1),
        };
        let reply = offer.accepted(&endpoints)?;
        let controller = Arc::downgrade(self);
        let session = offer.session;
        let expiry = Instant::now() + PREPARE_FOR;
        let timer = Task(tokio::spawn(async move {
            sleep_until(expiry).await;
            if let Some(controller) = controller.upgrade() {
                let mut state = controller.state.lock().await;
                if matches!(&state.slot, Some(Slot::Prepared(ready, _)) if ready.offer.session == session)
                {
                    controller.reset(&mut state);
                }
            }
        }));
        state.reply = reply;
        state.slot = Some(Slot::Prepared(
            Box::new(Prepared {
                offer,
                endpoints,
                video,
                audio,
            }),
            timer,
        ));
        self.status.send_replace(1);
        eprintln!("Ufanet camera Setup Endpoints accepted: {family}");
        Ok(())
    }

    pub async fn select(self: &Arc<Self>, value: &str) -> Result<(), Error> {
        let mut state = self.state.lock().await;
        let slot = state
            .slot
            .as_ref()
            .ok_or("camera has no prepared session")?;
        let ipv6 = matches!(slot, Slot::Prepared(ready, _) if ready.offer.video.is_ipv6());
        let selection = Selection::parse(value, ipv6)?;
        let id = selection.session;
        if id != slot.id() {
            return Err("camera command does not match the active session".into());
        }
        match (&selection.command, slot) {
            (Command::Stop, _) => {
                self.reset(&mut state);
                return Ok(());
            }
            (Command::Reconfigure { .. }, Slot::Playing { .. }) => {
                // H.264 uses the source dimensions and bitrate when copied.
                state.selected = value.to_owned();
                return Ok(());
            }
            (Command::Start { .. }, Slot::Prepared(..)) => {}
            _ => return Err("camera command is invalid in this session state".into()),
        }

        let video_input = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        // A 280 KiB IDR can overrun the loopback queue when a decoder
        // competes for CPU. Raise only this active stream's receive limit.
        // Leave larger defaults alone and allow operation on capped kernels.
        let socket = socket2::SockRef::from(&video_input);
        if socket.recv_buffer_size().is_ok_and(|n| n < 256 * 1024)
            && socket.set_recv_buffer_size(256 * 1024).is_err()
        {
            eprintln!("Ufanet camera using default video receive buffer");
        }
        let audio_input = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let decoder_input = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let video_address = video_input.local_addr()?;
        let audio_address = audio_input.local_addr()?;
        let decoder_address = decoder_input.local_addr()?;
        let Some(Slot::Prepared(ready, _timer)) = state.slot.take() else {
            unreachable!()
        };
        let media = match self.source.ffmpeg(
            &ready.offer,
            &ready.endpoints,
            &selection,
            video_address,
            audio_address,
            decoder_address.port(),
        ) {
            Ok(media) => media,
            Err(error) => {
                self.reset(&mut state);
                return Err(error.into());
            }
        };
        drop(decoder_input);
        let child = match start_media(&self.ffmpeg, media.native, media.outbound, &ready).await {
            Ok(child) => child,
            Err(error) => {
                self.reset(&mut state);
                return Err(error);
            }
        };
        if let Command::Start { audio, .. } = &selection.command {
            eprintln!(
                "Ufanet camera audio negotiated: {} Hz, {} ms",
                audio.sample_rate, audio.packet_time
            );
        }
        let ffmpeg = self.ffmpeg.clone();
        let controller = Arc::downgrade(self);
        let inactivity =
            Duration::from_secs_f32(media.rtcp_idle_seconds).max(Duration::from_secs(8));
        // Keep the advertised UDP ports for both media and returning control packets.
        let transport = MediaTransport {
            video: Port::Duplex(ready.video),
            audio: Port::Duplex(ready.audio),
            video_input,
            audio_input,
            video_target: ready.offer.video,
            audio_target: ready.offer.audio,
        };
        let playback = Task(tokio::spawn(async move {
            supervise(
                child,
                &ffmpeg,
                transport,
                media.hls,
                media.microphone,
                decoder_address,
                inactivity,
            )
            .await;
            if let Some(controller) = controller.upgrade() {
                let mut state = controller.state.lock().await;
                if matches!(&state.slot, Some(Slot::Playing { id: session, .. }) if *session == id)
                {
                    controller.reset(&mut state);
                }
            }
        }));
        state.slot = Some(Slot::Playing {
            id,
            _task: playback,
        });
        state.selected = value.to_owned();
        Ok(())
    }
}

fn native_worker(path: &Path) -> Option<&'static Path> {
    let worker = Path::new("/ufanet/ufanet-stream");
    (path == Path::new("/ufanet/ffmpeg-homebridge/ffmpeg") && worker.is_file()).then_some(worker)
}

fn spawn_direct(worker: &Path, video: &UdpSocket, audio: &UdpSocket) -> std::io::Result<Child> {
    let ports = [video.as_raw_fd(), audio.as_raw_fd()];
    let mut command = Process::new(worker);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // SAFETY: the two sockets are borrowed through spawn. Only async-signal-safe
    // fcntl is used in the child. Never change the parent's close-on-exec flags,
    // including while spawning a second camera or an unrelated accessory.
    unsafe {
        command.pre_exec(move || {
            for fd in ports {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    command.spawn()
}

async fn start_media(
    path: &Path,
    plan: Vec<u8>,
    legacy: Vec<String>,
    ready: &Prepared,
) -> Result<Child, Error> {
    if let Some(worker) = native_worker(path) {
        let endpoint =
            |socket: &UdpSocket, target: SocketAddr| -> std::io::Result<serde_json::Value> {
                let source = socket.local_addr()?;
                Ok(serde_json::json!({"fd":socket.as_raw_fd(),"source":source,"target":target}))
            };
        let mut direct: serde_json::Value = serde_json::from_slice(&plan)?;
        let video = endpoint(&ready.video, ready.offer.video)?;
        let audio = endpoint(&ready.audio, ready.offer.audio)?;
        direct["direct"] = serde_json::json!({"video":video,"audio":audio});
        let direct = serde_json::to_vec(&direct)?;
        if let Ok(mut child) = spawn_direct(worker, &ready.video, &ready.audio) {
            // The worker requires EOF before emitting any SRTP packets.
            let mut input = child.stdin.take().ok_or("media plan pipe")?;
            input.write_all(&direct).await?;
            drop(input);
            eprintln!("Ufanet camera native stream started: live MP4");
            return Ok(child);
        }
    }
    let child = spawn_worker(path, legacy, false)?;
    eprintln!("Ufanet camera FFmpeg started: live MP4");
    Ok(child)
}

fn is_voice(packet: &[u8], payload: u8) -> bool {
    packet.len() > 22
        && packet[0] >> 6 == 2
        && !(192..=223).contains(&packet[1])
        && packet[1] & 127 == payload
}

// A bounded queue keeps the first syllable during process startup. A pipe
// avoids the UDP bind race and never exposes the SRTP key in argv.
async fn on_demand_microphone(
    path: &Path,
    plan: Vec<u8>,
    active: watch::Sender<Instant>,
    mut packets: mpsc::Receiver<Vec<u8>>,
) {
    let Some(first) = packets.recv().await else {
        return;
    };
    let Ok(mut child) = spawn_worker(path, vec!["--mic".into()], true) else {
        return;
    };
    let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
        return;
    };
    let _writer = Task(tokio::spawn(async move {
        if input.write_all(&plan).await.is_err() {
            return;
        }
        let mut packet = first;
        loop {
            if input.write_u16(packet.len() as u16).await.is_err()
                || input.write_all(&packet).await.is_err()
            {
                return;
            }
            let Some(next) = packets.recv().await else {
                return;
            };
            packet = next;
        }
    }));
    report_mic(output, active).await;
}

fn spawn_worker(path: &Path, args: Vec<String>, piped: bool) -> Result<Child, Error> {
    Ok(Process::new(path)
        .args(args)
        .stdin(if piped { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?)
}

async fn decode_microphone(path: PathBuf, media: ReturnAudio, active: watch::Sender<Instant>) {
    let Ok(mut child) = spawn_worker(&path, media.args, true) else {
        eprintln!("Rust camera microphone decoder could not start");
        return;
    };
    let Some(mut input) = child.stdin.take() else {
        return;
    };
    if input.write_all(media.sdp.as_bytes()).await.is_err() {
        return;
    }
    drop(input);

    let Some(output) = child.stdout.take() else {
        return;
    };
    report_mic(output, active).await;
}

async fn report_mic(output: tokio::process::ChildStdout, active: watch::Sender<Instant>) {
    let mut lines = BufReader::new(output).lines();
    let mut last = 0;
    while let Ok(Some(line)) = lines.next_line().await {
        if let Some(time) = progress(&line).filter(|time| *time > last) {
            last = time;
            active.send_replace(Instant::now());
        }
    }
}

fn quality(line: &str) -> Option<(&str, u32, u32, u64)> {
    let (track, values) = line.strip_prefix("quality_")?.split_once('=')?;
    if !matches!(track, "video" | "audio") {
        return None;
    }
    let mut fields = values.split_ascii_whitespace();
    let result = (
        track,
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
    );
    fields.next().is_none().then_some(result)
}

fn progress(line: &str) -> Option<u64> {
    line.strip_prefix("out_time_us=")?.parse().ok()
}

async fn media_address(bind: Ipv4Addr, target: SocketAddr) -> Result<IpAddr, Error> {
    match target.ip() {
        IpAddr::V4(ip) if ip.is_private() || (ip.is_loopback() && bind.is_loopback()) => {
            Ok(bind.into())
        }
        IpAddr::V6(ip) if ip.is_unique_local() || (ip.is_loopback() && bind.is_loopback()) => {
            let route = UdpSocket::bind((Ipv6Addr::UNSPECIFIED, 0)).await?;
            route.connect(target).await?;
            let local = route.local_addr()?.ip();
            if matches!(local, IpAddr::V6(ip) if ip.is_unique_local() || (ip.is_loopback() && bind.is_loopback()))
            {
                Ok(local)
            } else {
                Err("camera has no private IPv6 source address".into())
            }
        }
        _ => Err("camera controller must use a private IPv4 or IPv6 ULA address".into()),
    }
}

async fn supervise(
    mut child: Child,
    path: &Path,
    mut transport: MediaTransport,
    hls: Vec<String>,
    microphone: Option<ReturnAudio>,
    decoder_address: SocketAddr,
    inactivity: Duration,
) {
    let Some(output) = child.stdout.take() else {
        return;
    };
    let mut lines = BufReader::new(output).lines();
    let (updates, mut mic) = watch::channel(Instant::now());
    let (voice, packets) = mpsc::channel(10);
    let payload = microphone.as_ref().map(|m| m.payload);
    let native = native_worker(path);
    let _decoder = microphone.map(|media| match native {
        Some(worker) => Task(tokio::spawn(on_demand_microphone(
            worker,
            media.native,
            updates,
            packets,
        ))),
        None => Task(tokio::spawn(decode_microphone(path.into(), media, updates))),
    });
    let mut mic_enabled = payload.is_some();
    let mut video_packet = [0; 2048];
    let mut audio_packet = [0; 2048];
    let mut feedback = [0; 2048];
    let mut talk = [0; 2048];
    let mut initialized = false;
    let mut sent_video = false;
    let mut direct = false;
    let mut received_rtcp = false;
    let mut started = Instant::now();
    let mut until = started + FAST_STARTUP;
    let mut fallback = Some(hls);
    loop {
        let ended = tokio::select! {
            line = lines.next_line() => {
                match line {
                    Ok(Some(line)) if line == "direct_ready" => {
                        // The worker has committed to using the negotiated SRTP
                        // sequence. Never start a second encoder on those ports.
                        transport.video = match transport.video.feedback() {
                            Ok(port) => port,
                            Err(_) => break,
                        };
                        transport.audio = match transport.audio.feedback() {
                            Ok(port) => port,
                            Err(_) => break,
                        };
                        direct = true;
                        fallback = None;
                        false
                    }
                    Ok(Some(line)) if direct && line == "direct_video" => {
                        sent_video = true;
                        until = Instant::now() + inactivity;
                        eprintln!("Ufanet camera first direct video after {} ms", started.elapsed().as_millis());
                        false
                    }
                    Ok(Some(line)) if direct && line.starts_with("quality_") => {
                        if let Some((track, frames, packets, gap)) = quality(&line) {
                            // One sample per track, then only log stalls. The
                            // worker reports bounded counters, never endpoints.
                            if frames == 250 || gap > if track == "video" { 100 } else { 45 } {
                                eprintln!("Ufanet direct {track} frames={frames} packets={packets} max_gap_ms={gap}");
                            }
                        }
                        false
                    }
                    Ok(Some(line)) => {
                        if !initialized && progress(&line).is_some_and(|time| time > 0) {
                            initialized = true;
                            eprintln!("Ufanet camera first media after {} ms", started.elapsed().as_millis());
                            until = Instant::now() + inactivity;
                        }
                        false
                    }
                    _ => {
                        if let Ok(Ok(status)) = timeout(Duration::from_millis(250), child.wait()).await {
                            eprintln!("Ufanet camera worker exited: {status}; sent_media={initialized}");
                        }
                        true
                    }
                }
            }
            result = MediaTransport::forward(&transport.video_input, &transport.video, transport.video_target, &mut video_packet), if !direct => {
                match result {
                    Ok(true) if !sent_video => {
                        sent_video = true;
                        until = Instant::now() + inactivity;
                        eprintln!("Ufanet camera first video packet forwarded after {} ms", started.elapsed().as_millis());
                    }
                    Ok(_) => {}
                    Err(error) => {
                        eprintln!("Ufanet camera video UDP forward failed: {}", error.kind());
                        break;
                    }
                }
                // A new encoder would start a second SRTP sequence on these sockets.
                fallback = None;
                false
            }
            result = MediaTransport::forward(&transport.audio_input, &transport.audio, transport.audio_target, &mut audio_packet), if !direct => {
                if let Err(error) = result {
                    eprintln!("Ufanet camera audio UDP forward failed: {}", error.kind());
                    break;
                }
                fallback = None;
                false
            }
            received = transport.video.recv_from(&mut feedback) => {
                let Ok((size, peer)) = received else { break; };
                if size >= 8 && peer.ip() == transport.video_target.ip() && feedback[0] >> 6 == 2 && (192..=223).contains(&feedback[1]) {
                    if !received_rtcp {
                        received_rtcp = true;
                        eprintln!("Ufanet camera first video RTCP feedback");
                    }
                    if sent_video {
                        until = Instant::now() + inactivity;
                    }
                }
                false
            }
            received = transport.audio.recv_from(&mut talk) => {
                let Ok((size, peer)) = received else { break; };
                if mic_enabled && peer.ip() == transport.audio_target.ip()
                    && payload.is_some_and(|pt| is_voice(&talk[..size], pt)) {
                    if native.is_some() {
                        let _ = voice.try_send(talk[..size].to_vec());
                    } else {
                        let _ = transport.audio_input.send_to(&talk[..size], decoder_address).await;
                    }
                }
                false
            }
            activity = mic.changed(), if mic_enabled => {
                if activity.is_ok() {
                    let active = *mic.borrow_and_update();
                    if sent_video {
                        until = active + inactivity;
                    }
                } else {
                    mic_enabled = false;
                }
                false
            }
            _ = sleep_until(until) => {
                eprintln!("Ufanet camera stream timed out; sent_video={sent_video}; rtcp={received_rtcp}");
                true
            },
        };
        if !ended {
            continue;
        }
        let Some(hls) = fallback.take() else {
            break;
        };
        let _ = child.kill().await;
        // A timeout may race with direct_ready. Reap first, then drain the
        // control pipe so a queued commitment cannot trigger a second sender.
        while let Ok(Some(line)) = lines.next_line().await {
            if line == "direct_ready" {
                return;
            }
        }
        // Discard any queued packets from the failed encoder before starting another.
        while transport.video_input.try_recv(&mut video_packet).is_ok() {}
        while transport.audio_input.try_recv(&mut audio_packet).is_ok() {}
        let Ok(next) = spawn_worker(path, hls, false) else {
            break;
        };
        child = next;
        let Some(output) = child.stdout.take() else {
            break;
        };
        lines = BufReader::new(output).lines();
        initialized = false;
        started = Instant::now();
        until = started + STARTUP;
        eprintln!("Ufanet camera FFmpeg started: HLS fallback");
    }
    let _ = child.kill().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_accepts_only_track_and_three_numbers() {
        assert_eq!(
            quality("quality_video=250 2048 83"),
            Some(("video", 250, 2048, 83))
        );
        for value in [
            "quality_other=1 2 3",
            "quality_audio=1 2 3 extra",
            "quality_audio=-1 2 3",
        ] {
            assert_eq!(quality(value), None);
        }
    }

    #[test]
    fn microphone_ignores_rtcp_and_other_payloads() {
        let mut packet = [0u8; 42];
        packet[0] = 128;
        packet[1] = 201;
        assert!(!is_voice(&packet, 110));
        packet[1] = 110 | 128;
        assert!(is_voice(&packet, 110));
        assert!(!is_voice(&packet, 111));
        assert!(!is_voice(&packet[..22], 110));
    }

    #[tokio::test]
    async fn direct_spawn_preserves_parent_close_on_exec() {
        let v = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let a = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut child = spawn_direct(Path::new("/bin/sh"), &v, &a).unwrap();
        let script = format!(
            "test -S /dev/fd/{} && test -S /dev/fd/{}\n",
            v.as_raw_fd(),
            a.as_raw_fd()
        );
        let mut input = child.stdin.take().unwrap();
        input.write_all(script.as_bytes()).await.unwrap();
        drop(input);
        assert!(child.wait().await.unwrap().success());
        for socket in [&v, &a] {
            // SAFETY: fcntl reads a flag on a borrowed, live socket.
            let flags = unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_GETFD) };
            assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0);
        }
    }

    #[tokio::test]
    async fn forwards_media_from_the_advertised_udp_port() {
        let bind = (Ipv4Addr::LOCALHOST, 0);
        let encoder = UdpSocket::bind(bind).await.unwrap();
        let input = UdpSocket::bind(bind).await.unwrap();
        let socket = UdpSocket::bind(bind).await.unwrap();
        let source = socket.local_addr().unwrap();
        let advertised = Port::Duplex(socket);
        let controller = UdpSocket::bind(bind).await.unwrap();
        let packet = [0x80, 99, 0, 1, 0, 0, 0, 4, 0, 0, 0, 8, 0x11];
        encoder
            .send_to(&packet, input.local_addr().unwrap())
            .await
            .unwrap();
        let mut buffer = [0; 128];
        assert!(
            timeout(
                Duration::from_secs(1),
                MediaTransport::forward(
                    &input,
                    &advertised,
                    controller.local_addr().unwrap(),
                    &mut buffer,
                )
            )
            .await
            .unwrap()
            .unwrap()
        );
        let (size, from) = timeout(Duration::from_secs(1), controller.recv_from(&mut buffer))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(from, source);
        assert_eq!(&buffer[..size], &packet);
        controller.send_to(&packet, source).await.unwrap();
        let receiver = advertised.feedback().unwrap();
        let (size, from) = timeout(Duration::from_secs(1), receiver.recv_from(&mut buffer))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(from, controller.local_addr().unwrap());
        assert_eq!(&buffer[..size], &packet);
    }

    #[tokio::test]
    async fn uses_the_route_family_and_limits_the_controller_to_local_networks() {
        let fixture = Ipv4Addr::LOCALHOST;
        assert_eq!(
            media_address(fixture, "127.0.0.1:50000".parse().unwrap())
                .await
                .unwrap(),
            IpAddr::V4(fixture)
        );
        assert_eq!(
            media_address(fixture, "[::1]:50000".parse().unwrap())
                .await
                .unwrap(),
            IpAddr::V6(Ipv6Addr::LOCALHOST)
        );
        assert!(
            media_address(fixture, "[2001:db8::1]:50000".parse().unwrap())
                .await
                .is_err()
        );
        assert!(
            media_address(
                Ipv4Addr::new(192, 168, 50, 12),
                "[::1]:50000".parse().unwrap()
            )
            .await
            .is_err()
        );
    }
}
