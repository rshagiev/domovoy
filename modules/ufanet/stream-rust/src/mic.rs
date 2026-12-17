// One negotiated talkback stream per process. Packets reach stdin via a
// bounded queue, including the first one that caused this process to start.
use crate::{Result, audio::Decoder, rtp::config};
use libsrtp::RecvSession;
use serde::Deserialize;
use std::{
    io::{BufRead, Read},
    net::{Ipv4Addr, UdpSocket},
};

#[derive(Deserialize)]
struct Mic {
    keys: String,
    port: u16,
    payload: u8,
    samples: usize,
}

fn access_unit(packet: &mut [u8], payload: u8) -> Option<&mut [u8]> {
    if packet.len() < 17 || packet[0] >> 6 != 2 || packet[1] & 127 != payload {
        return None;
    }
    let mut at = 12 + 4 * usize::from(packet[0] & 15);
    if packet[0] & 16 != 0 {
        let n = u16::from_be_bytes(packet.get(at + 2..at + 4)?.try_into().ok()?);
        at += 4 + 4 * usize::from(n);
    }
    let end = if packet[0] & 32 != 0 {
        packet.len().checked_sub(usize::from(*packet.last()?))?
    } else {
        packet.len()
    };
    let raw = packet.get_mut(at..end)?;
    if raw.len() <= 4
        || raw[..2] != [0, 16]
        || usize::from(u16::from_be_bytes([raw[2], raw[3]]) >> 3) != raw.len() - 4
    {
        return None;
    }
    Some(&mut raw[4..])
}

pub fn run(mut input: impl BufRead) -> Result<()> {
    let mut plan = vec![];
    input.by_ref().take(1024).read_until(b'\n', &mut plan)?;
    let mic: Mic = serde_json::from_slice(&plan)?;
    if mic.port < 1024 || !(96..=127).contains(&mic.payload) || !matches!(mic.samples, 480 | 512) {
        return Err("mic plan".into());
    }
    let mut decoder = Decoder::new(vec![
        0xf8,
        0xf0,
        if mic.samples == 480 { 0x31 } else { 0x21 },
        0x2c,
        0,
        0xbc,
        0,
    ])?;
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let key = config(&mic.keys)?;
    let mut session = None;
    let mut pcm = [0; 2048];
    let mut output = [0; 320];
    let mut filled = 0;
    let mut emitted = 0u64;
    let mut previous = 0i32;
    while !input.fill_buf()?.is_empty() {
        let mut size = [0; 2];
        input.read_exact(&mut size)?;
        let n = usize::from(u16::from_be_bytes(size));
        if !(23..=2048).contains(&n) {
            return Err("RTP length".into());
        }
        let mut packet = vec![0; n];
        input.read_exact(&mut packet)?;
        let pinned = session.is_some();
        let mut rx = match session.take() {
            Some(rx) => rx,
            None => {
                let mut rx = RecvSession::new();
                rx.add_stream(Some(u32::from_be_bytes(packet[8..12].try_into()?)), &key)?;
                rx
            }
        };
        let clear = rx.rtp_unprotect(packet);
        if clear.is_ok() || pinned {
            session = Some(rx);
        }
        let Ok(mut clear) = clear else { continue };
        let Some(raw) = access_unit(&mut clear, mic.payload) else {
            continue;
        };
        let Ok(samples) = decoder.decode(raw, &mut pcm, 16000) else {
            continue;
        };
        for pair in samples.chunks_exact(2) {
            // Low pass before decimating to the 8 kHz intercom clock.
            let value = (previous + 2 * i32::from(pair[0]) + i32::from(pair[1])) / 4;
            previous = i32::from(pair[1]);
            output[filled..filled + 2].copy_from_slice(&(value as i16).to_le_bytes());
            filled += 2;
            if filled == output.len() {
                socket.send_to(&output, (Ipv4Addr::LOCALHOST, mic.port))?;
                filled = 0;
                emitted += 1;
                if emitted % 20 == 1 {
                    println!("out_time_us={}", emitted * 20000);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        audio::Encoder,
        rtp::{Sender, Track},
    };
    use base64::{Engine, engine::general_purpose::STANDARD};
    #[test]
    fn first_frame_survives_startup_and_replays_are_discarded() {
        for samples in [480, 512] {
            let bind = (Ipv4Addr::LOCALHOST, 0);
            let wire = UdpSocket::bind(bind).unwrap();
            let sink = UdpSocket::bind(bind).unwrap();
            wire.set_read_timeout(Some(std::time::Duration::from_secs(1)))
                .unwrap();
            let track = Track {
                port: wire.local_addr().unwrap().port(),
                payload: 110,
                ssrc: 17,
                keys: STANDARD.encode([32; 30]),
            };
            let mut sender = Sender::new(&track).unwrap();
            let mut enc = Encoder::new(samples, 24).unwrap();
            let mut pipe=format!("{}\n",serde_json::json!({"keys":track.keys,"port":sink.local_addr().unwrap().port(),"payload":110,"samples":samples})).into_bytes();
            for frame in 0..10 {
                let mut pcm: Vec<_> = (0..samples)
                    .map(|i| (12000. * ((i + frame * samples) as f32 * 0.15).sin()) as i16)
                    .collect();
                let mut buf = [0; 1024];
                sender
                    .audio(
                        (frame * samples) as u32,
                        enc.encode(&mut pcm, &mut buf).unwrap(),
                    )
                    .unwrap();
                loop {
                    let mut buf = [0; 2048];
                    let n = wire.recv(&mut buf).unwrap();
                    if buf[1] == 200 {
                        continue;
                    }
                    for _ in 0..2 {
                        pipe.extend((n as u16).to_be_bytes());
                        pipe.extend(&buf[..n]);
                    }
                    break;
                }
            }
            run(pipe.as_slice()).unwrap();
            sink.set_nonblocking(true).unwrap();
            let mut buf = [0; 321];
            let mut count = 0;
            let mut loud = false;
            while let Ok(n) = sink.recv(&mut buf) {
                assert_eq!(n, 320);
                loud |= buf[..320]
                    .chunks_exact(2)
                    .any(|p| i16::from_le_bytes([p[0], p[1]]).unsigned_abs() > 1000);
                count += 1;
            }
            assert!(loud);
            assert_eq!(count, 10 * samples / 320);
        }
    }
}
