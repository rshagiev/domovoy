use crate::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use libsrtp::{MasterKey, ProtectionProfile, SendSession, StreamConfig};
use serde::Deserialize;
use std::{
    io::Read,
    net::{Ipv4Addr, UdpSocket},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
pub struct Track {
    pub port: u16,
    pub payload: u8,
    pub ssrc: u32,
    pub keys: String,
}

pub fn config(keys: &str) -> Result<StreamConfig> {
    let bytes = STANDARD.decode(keys)?;
    if bytes.len() != 30 {
        return Err("key length".into());
    }
    let suite = ProtectionProfile::Aes128CmHmacSha180;
    Ok(StreamConfig::new(
        vec![MasterKey::new(
            &bytes[..16].to_vec(),
            &bytes[16..].to_vec(),
            &None,
        )],
        &suite,
        &suite,
    ))
}

pub struct Sender {
    udp: UdpSocket,
    target: Option<std::net::SocketAddr>,
    srtp: SendSession,
    packet: Vec<u8>,
    payload: u8,
    ssrc: u32,
    sequence: u16,
    base: u32,
    packets: u32,
    bytes: u32,
    report: Option<Instant>,
    presentation: Option<Instant>,
    last_frame: Option<Instant>,
    peak_gap_ms: u64,
    frames: u32,
}

impl Sender {
    #[cfg(test)]
    pub fn new(t: &Track) -> Result<Self> {
        Self::open(t, None)
    }

    pub fn open(t: &Track, endpoint: Option<&crate::direct::Endpoint>) -> Result<Self> {
        if t.port < 1024 || !(96..=127).contains(&t.payload) {
            return Err("invalid media destination".into());
        }
        let (udp, target) = if let Some(endpoint) = endpoint {
            let (socket, addr) = endpoint.socket()?;
            (socket, Some(addr))
        } else {
            let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
            udp.connect((Ipv4Addr::LOCALHOST, t.port))?;
            (udp, None)
        };
        let mut srtp = SendSession::new();
        srtp.add_stream(Some(t.ssrc), &config(&t.keys)?)?;
        let random = getrandom::u64().map_err(|_| "randomness")?;
        Ok(Self {
            udp,
            target,
            srtp,
            packet: Vec::new(),
            payload: t.payload,
            ssrc: t.ssrc,
            sequence: random as u16 & 0x7fff,
            base: (random >> 32) as u32,
            packets: 0,
            bytes: 0,
            report: None,
            presentation: None,
            last_frame: None,
            peak_gap_ms: 0,
            frames: 0,
        })
    }

    fn transmit(&self, data: &[u8]) -> Result<()> {
        if let Some(target) = self.target {
            crate::direct::send(&self.udp, target, data)?;
        } else {
            self.udp.send(data)?;
        }
        Ok(())
    }

    // Only aggregate completed frames. Never log peer addresses or packet data.
    fn completed(&mut self, track: &str) {
        if self.target.is_none() {
            return;
        }
        let now = Instant::now();
        let threshold = if track == "video" { 100 } else { 45 };
        let previous = self.peak_gap_ms;
        if let Some(last) = self.last_frame.replace(now) {
            self.peak_gap_ms = self.peak_gap_ms.max((now - last).as_millis() as u64);
        } else {
            println!("direct_{track}");
        }
        self.frames = self.frames.wrapping_add(1);
        // Report the first stall even if the viewer closes before frame 250.
        let boundary = self.frames.is_multiple_of(250);
        if boundary || (previous <= threshold && self.peak_gap_ms > threshold) {
            println!(
                "quality_{track}={} {} {}",
                self.frames, self.packets, self.peak_gap_ms
            );
            if boundary {
                self.peak_gap_ms = 0;
            }
        }
    }

    pub fn frame_pace(&self, size: usize) -> crate::pacing::FramePace {
        crate::pacing::FramePace::new(size, self.target.is_some())
    }

    pub fn present_at(&mut self, when: Instant) {
        self.presentation = Some(when);
    }
    fn send(&mut self, ts: u32, end: bool, prefix: &[u8], data: &[u8]) -> Result<()> {
        let ts = ts.wrapping_add(self.base);
        // The SRTP implementation encrypts in place and returns the same
        // allocation. Each track needs just one datagram buffer.
        let mut packet = std::mem::take(&mut self.packet);
        packet.clear();
        packet.reserve(data.len() + prefix.len() + 22);
        packet.extend([0x80, self.payload | if end { 128 } else { 0 }]);
        packet.extend(self.sequence.to_be_bytes());
        packet.extend(ts.to_be_bytes());
        packet.extend(self.ssrc.to_be_bytes());
        packet.extend_from_slice(prefix);
        packet.extend_from_slice(data);
        self.packet = self.srtp.rtp_protect(packet)?;
        self.transmit(&self.packet)?;
        self.sequence = self.sequence.wrapping_add(1);
        self.packets = self.packets.wrapping_add(1);
        self.bytes = self.bytes.wrapping_add((prefix.len() + data.len()) as u32);
        if self
            .report
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
        {
            // Pair the RTP timestamp with its presentation instant, not
            // the variable arrival time of the first fragment of an IDR.
            let now = Instant::now();
            let due = self.presentation.unwrap_or(now);
            let time = (SystemTime::now() + due.saturating_duration_since(now)
                - now.saturating_duration_since(due))
            .duration_since(UNIX_EPOCH)?;
            let seconds = (time.as_secs() + 2_208_988_800) as u32;
            let fraction = ((u64::from(time.subsec_nanos()) << 32) / 1_000_000_000) as u32;
            let mut sr = vec![0x80, 200, 0, 6];
            for v in [self.ssrc, seconds, fraction, ts, self.packets, self.bytes] {
                sr.extend(v.to_be_bytes())
            }
            sr.extend([0x81, 202, 0, 4]);
            sr.extend(self.ssrc.to_be_bytes());
            sr.extend_from_slice(b"\x01\x08kncam001");
            sr.extend([0, 0]);
            let report = self.srtp.rtcp_protect(sr)?;
            self.transmit(&report)?;
            self.report = Some(Instant::now());
        }
        Ok(())
    }

    pub fn audio(&mut self, ts: u32, data: &[u8]) -> Result<()> {
        let len = ((data.len() as u16) << 3).to_be_bytes();
        self.send(ts, true, &[0, 16, len[0], len[1]], data)?;
        self.completed("audio");
        Ok(())
    }

    // Consume a length-prefixed AVC sample straight from the reader. A large
    // IDR never becomes an in-memory frame, even when it contains many slices.
    pub fn video(
        &mut self,
        r: &mut impl Read,
        mut left: usize,
        ts: u32,
        mtu: usize,
        init: &crate::mp4::Init,
    ) -> Result<()> {
        if !(256..=1472).contains(&mtu) {
            return Err("mtu".into());
        }
        let mut buf = [0; 1472];
        let mut parameter_sets = false;
        let frame_pace = self.frame_pace(left);
        let mut pace = Instant::now();
        let mut burst = 0;
        while left > 0 {
            if left < 5 {
                return Err("short NAL".into());
            }
            r.read_exact(&mut buf[..5])?;
            let n = u32::from_be_bytes(buf[..4].try_into()?) as usize;
            if n == 0 || n > left - 4 {
                return Err("NAL length".into());
            }
            left -= 4 + n;
            let first = buf[4];
            let kind = first & 31;
            if !(1..=23).contains(&kind) {
                return Err("invalid AVC unit".into());
            }
            if kind == 5 && !parameter_sets {
                for ps in &init.headers {
                    if ps.len() + 22 > mtu {
                        return Err("parameter set too large".into());
                    }
                    self.send(ts, false, &[], ps)?;
                }
                parameter_sets = true;
            }
            if n + 22 <= mtu {
                r.read_exact(&mut buf[..n - 1])?;
                self.send(ts, left == 0, &[first], &buf[..n - 1])?;
            } else {
                let mut remaining = n - 1;
                let mut start = 128;
                while remaining > 0 {
                    let part = remaining.min(mtu - 24);
                    r.read_exact(&mut buf[..part])?;
                    remaining -= part;
                    let prefix = [
                        (first & 0xe0) | 28,
                        kind | start | if remaining == 0 { 64 } else { 0 },
                    ];
                    self.send(ts, left == 0 && remaining == 0, &prefix, &buf[..part])?;
                    start = 0;
                    burst += part;
                    if burst >= 1800 {
                        let now = Instant::now();
                        pace = (pace + frame_pace.time(burst)).max(now);
                        std::thread::sleep(pace.saturating_duration_since(now));
                        burst = 0;
                    }
                }
            }
        }
        self.completed("video");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_fragments_reassemble_and_authenticate() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let track = Track {
            port: socket.local_addr().unwrap().port(),
            payload: 99,
            ssrc: 18,
            keys: STANDARD.encode([40; 30]),
        };
        let mut tx = Sender::new(&track).unwrap();
        tx.sequence = 65534;
        let mut rx = libsrtp::RecvSession::new();
        rx.add_stream(Some(track.ssrc), &config(&track.keys).unwrap())
            .unwrap();
        let data = [&1801u32.to_be_bytes()[..], &[0x65], &[42; 1800]].concat();
        tx.video(
            &mut data.as_slice(),
            data.len(),
            90,
            512,
            &crate::mp4::Init { headers: vec![] },
        )
        .unwrap();
        let mut bytes = Vec::new();
        let mut reports = 0;
        loop {
            let mut buf = [0; 512];
            let n = socket.recv(&mut buf).unwrap();
            let packet = buf[..n].to_vec();
            if buf[1] == 200 {
                assert_eq!(rx.rtcp_unprotect(packet).unwrap().len(), 48);
                reports += 1;
                continue;
            }
            let clear = rx.rtp_unprotect(packet.clone()).unwrap();
            assert!(rx.rtp_unprotect(packet).is_err());
            assert_eq!(clear[12], 0x7c);
            assert_eq!(clear[13] & 128 != 0, bytes.is_empty());
            bytes.extend_from_slice(&clear[14..]);
            if clear[1] & 128 != 0 {
                assert_ne!(clear[13] & 64, 0);
                break;
            }
        }
        assert_eq!(bytes, vec![42; 1800]);
        assert_eq!(reports, 1);
    }
}
