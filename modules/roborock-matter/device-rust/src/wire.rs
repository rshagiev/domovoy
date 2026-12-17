use aes::Aes128;
use ecb::cipher::{BlockDecryptMut, BlockEncryptMut, KeyInit, block_padding::Pkcs7};
use md5::{Digest, Md5};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::Result;

const HEADER: usize = 17;
const MAX_FRAME: usize = HEADER + 2 + 65_535 + 4;
const TIMEOUT: Duration = Duration::from_millis(1_500);
const SALT: &[u8] = b"TXdfu$jyZ#TZHsg4";

fn key(stamp: u32, local_key: &[u8; 16]) -> [u8; 16] {
    let timestamp = format!("{stamp:08x}");
    let reordered = [5, 6, 3, 7, 1, 2, 0, 4].map(|index| timestamp.as_bytes()[index]);
    let mut hash = Md5::new();
    hash.update(reordered);
    hash.update(local_key);
    hash.update(SALT);
    hash.finalize().into()
}

fn timestamp() -> Result<u32> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|time| time.as_secs().try_into().ok())
        .ok_or("invalid device clock")
}

fn random() -> Result<u32> {
    let mut bytes = [0; 4];
    getrandom::fill(&mut bytes).map_err(|_| "cannot initialize Roborock sequence")?;
    Ok(u32::from_ne_bytes(bytes))
}

fn send(
    stream: &mut TcpStream,
    local_key: &[u8; 16],
    opcode: u16,
    seq: u32,
    nonce: u32,
    stamp: u32,
    payload: Option<&[u8]>,
) -> Result<()> {
    let mut body = b"1.0".to_vec();
    body.extend(seq.to_be_bytes());
    body.extend(nonce.to_be_bytes());
    body.extend(stamp.to_be_bytes());
    body.extend(opcode.to_be_bytes());
    if let Some(payload) = payload {
        let cipher = ecb::Encryptor::<Aes128>::new(&key(stamp, local_key).into());
        let encrypted = cipher.encrypt_padded_vec_mut::<Pkcs7>(payload);
        let size = u16::try_from(encrypted.len()).map_err(|_| "Roborock command too long")?;
        body.extend(size.to_be_bytes());
        body.extend(encrypted);
    }
    body.extend(crc32fast::hash(&body).to_be_bytes());
    let mut frame = Vec::with_capacity(4 + body.len());
    frame.extend((body.len() as u32).to_be_bytes());
    frame.extend(body);
    stream
        .write_all(&frame)
        .map_err(|_| "could not send Roborock frame")
}

fn read_all(stream: &mut TcpStream, mut bytes: &mut [u8], deadline: Instant) -> Result<()> {
    while !bytes.is_empty() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("Roborock response timed out");
        }
        stream
            .set_read_timeout(Some(remaining))
            .map_err(|_| "could not set Roborock read timeout")?;
        let read = stream
            .read(bytes)
            .map_err(|_| "could not read Roborock frame")?;
        if read == 0 {
            return Err("Roborock connection closed");
        }
        bytes = &mut bytes[read..];
    }
    Ok(())
}

fn receive(
    stream: &mut TcpStream,
    local_key: &[u8; 16],
    deadline: Instant,
) -> Result<(u16, Option<Value>)> {
    let mut size = [0; 4];
    read_all(stream, &mut size, deadline)?;
    let size = u32::from_be_bytes(size) as usize;
    if !(HEADER..=MAX_FRAME).contains(&size) {
        return Err("invalid Roborock frame length");
    }
    let mut body = vec![0; size];
    read_all(stream, &mut body, deadline)?;
    if body[..3] != *b"1.0" {
        return Err("unexpected Roborock protocol version");
    }
    let protocol = u16::from_be_bytes([body[15], body[16]]);
    if size == HEADER {
        return Ok((protocol, None));
    }
    if size == HEADER + 4 {
        let trailer = &body[HEADER..];
        // The S7 acknowledges HELLO with a four-byte zero trailer.
        if trailer == crc32fast::hash(&body[..HEADER]).to_be_bytes()
            || (protocol == 1 && trailer == [0; 4])
        {
            return Ok((protocol, None));
        }
    }
    let length_bytes: [u8; 2] = body
        .get(HEADER..HEADER + 2)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or("missing Roborock payload header")?;
    let length = usize::from(u16::from_be_bytes(length_bytes));
    let end = HEADER + 2 + length;
    if size != end
        && (size != end + 4 || crc32fast::hash(&body[..end]).to_be_bytes() != body[end..])
    {
        return Err("invalid Roborock payload length or checksum");
    }
    if length == 0 {
        return Ok((protocol, None));
    }
    let stamp = u32::from_be_bytes(body[11..15].try_into().expect("checked frame length"));
    let cipher = ecb::Decryptor::<Aes128>::new(&key(stamp, local_key).into());
    let bytes = cipher
        .decrypt_padded_vec_mut::<Pkcs7>(&body[HEADER + 2..end])
        .map_err(|_| "could not decode Roborock payload")?;
    let json = serde_json::from_slice(&bytes).map_err(|_| "invalid Roborock JSON")?;
    Ok((protocol, Some(json)))
}

pub struct Client {
    stream: TcpStream,
    local_key: [u8; 16],
    seq: u32,
    next_id: u32,
}

impl Client {
    pub fn connect(address: SocketAddr, local_key: [u8; 16]) -> Result<Self> {
        let mut stream = TcpStream::connect_timeout(&address, TIMEOUT)
            .map_err(|_| "could not connect to Roborock")?;
        stream
            .set_write_timeout(Some(TIMEOUT))
            .map_err(|_| "could not set Roborock write timeout")?;
        let seq = 100_000 + random()? % 900_000;
        let next_id = 10_000 + random()? % 22_768;
        let nonce = 10_000 + random()? % 22_768;
        send(&mut stream, &local_key, 0, 1, nonce, timestamp()?, None)?;
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if receive(&mut stream, &local_key, deadline)?.0 == 1 {
                return Ok(Self {
                    stream,
                    local_key,
                    seq,
                    next_id,
                });
            }
        }
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.seq += 1;
        self.next_id += 1;
        let stamp = timestamp()?;
        let request = json!({"id":self.next_id, "method":method, "params":params}).to_string();
        let envelope = json!({"dps":{"101":request}, "t":stamp}).to_string();
        send(
            &mut self.stream,
            &self.local_key,
            4,
            self.seq,
            random()?,
            stamp,
            Some(envelope.as_bytes()),
        )?;
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let (_, Some(payload)) = receive(&mut self.stream, &self.local_key, deadline)? else {
                continue;
            };
            let Some(reply) = payload["dps"].get("102") else {
                continue;
            };
            let reply = match reply.as_str() {
                Some(text) => {
                    serde_json::from_str::<Value>(text).map_err(|_| "invalid Roborock reply")?
                }
                None => reply.clone(),
            };
            if reply["id"].as_u64() != Some(u64::from(self.next_id)) {
                continue;
            }
            if !reply["error"].is_null() {
                return Err("Roborock rejected command");
            }
            return reply
                .get("result")
                .filter(|result| !result.is_null())
                .cloned()
                .ok_or("Roborock reply omitted result");
        }
    }
}

#[cfg(test)]
pub mod fixture {
    use super::*;

    pub const KEY: [u8; 16] = *b"fixture-key-1234";

    pub fn handshake(peer: &mut TcpStream) {
        let deadline = Instant::now() + TIMEOUT;
        assert_eq!(receive(peer, &KEY, deadline).unwrap().0, 0);
        let mut reply = b"\x00\x00\x00\x151.0".to_vec();
        reply.extend(1_u32.to_be_bytes());
        reply.extend(2_u32.to_be_bytes());
        reply.extend(1_700_000_000_u32.to_be_bytes());
        reply.extend([0, 1, 0, 0, 0, 0]);
        peer.write_all(&reply).unwrap();
    }

    pub fn exchange(peer: &mut TcpStream, handler: impl FnOnce(Value) -> Value) {
        let (protocol, request) = receive(peer, &KEY, Instant::now() + TIMEOUT).unwrap();
        assert_eq!(protocol, 4);
        let request =
            serde_json::from_str::<Value>(request.unwrap()["dps"]["101"].as_str().unwrap())
                .unwrap();
        let id = request["id"].clone();
        let reply = json!({"dps":{"102":json!({"id":id, "result":handler(request)}).to_string()}});
        send(
            peer,
            &KEY,
            5,
            2,
            2,
            1_700_000_000,
            Some(reply.to_string().as_bytes()),
        )
        .unwrap();
    }
}
