// Exercise the file that build.sh installs over the pinned crate's TCP module.
#[path = "../../locks-rust/hap-tcp.rs"]
mod tcp;

use aead::{Aead, NewAead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use std::time::Duration;
use tcp::{EncryptedStream, Session};
use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

const SECRET: [u8; 32] = [53; 32];

fn hkdf_extract_and_expand(
    salt: &[u8],
    ikm: &[u8],
    info: &[u8],
) -> Result<[u8; 32], hkdf::InvalidLength> {
    let mut key = [0; 32];
    hkdf::Hkdf::<sha2::Sha512>::new(Some(salt), ikm).expand(info, &mut key)?;
    Ok(key)
}

fn cipher(direction: &str) -> ChaCha20Poly1305 {
    let key = hkdf_extract_and_expand(
        b"Control-Salt",
        &SECRET,
        format!("Control-{direction}-Encryption-Key").as_bytes(),
    )
    .unwrap();
    ChaCha20Poly1305::new(&key.into())
}

fn session() -> Session {
    Session {
        controller_id: Uuid::nil(),
        shared_secret: SECRET,
    }
}

#[tokio::test]
async fn tiny_socket_retains_jpeg_and_sends_event_after_body() {
    let (a, mut b) = duplex(17);
    let (mut bridge, events, pair) = EncryptedStream::new(a);
    let jpeg: Vec<_> = (0..262_147).map(|i| i as u8).collect();
    let event = vec![42; 1537];
    let write = async {
        assert!(pair.send(session()).is_ok());
        bridge.flush().await.unwrap();
        assert_eq!(*bridge.controller_id.read().unwrap(), None);
        bridge.write_all(&[1; 45]).await.unwrap();
        bridge.flush().await.unwrap();
        assert_eq!(*bridge.controller_id.read().unwrap(), Some(Uuid::nil()));
        bridge.write_all(&jpeg[..1025]).await.unwrap();
        events.try_send(event.clone()).unwrap();
        bridge.write_all(&jpeg[1025..]).await.unwrap();
        bridge.shutdown().await.unwrap();
    };
    let read = async {
        let mut plain = [0; 45];
        b.read_exact(&mut plain).await.unwrap();
        assert_eq!(plain, [1; 45]);
        let key = cipher("Read");
        let mut received = Vec::new();
        for seq in 0u64.. {
            if received.len() >= jpeg.len() + event.len() {
                break;
            }
            let n = b.read_u16_le().await.unwrap();
            assert!((1..=1024).contains(&n));
            let mut record = vec![0; n as usize + 16];
            b.read_exact(&mut record).await.unwrap();
            let mut nonce = Nonce::default();
            nonce[4..].copy_from_slice(&seq.to_le_bytes());
            received.extend(
                key.decrypt(
                    &nonce,
                    Payload {
                        msg: &record,
                        aad: &n.to_le_bytes(),
                    },
                )
                .unwrap(),
            );
        }
        assert_eq!(received.len(), jpeg.len() + event.len());
        assert_eq!(&received[..jpeg.len()], jpeg);
        assert_eq!(&received[jpeg.len()..], event);
    };
    tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(write, read);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fragmented_input_and_small_reads_preserve_records() {
    let (a, mut b) = duplex(7);
    let (mut bridge, _events, pair) = EncryptedStream::new(a);
    assert!(pair.send(session()).is_ok());
    bridge.write_all(b"M4").await.unwrap();
    bridge.flush().await.unwrap();
    let expected = vec![9; 2035];
    let send = async {
        let key = cipher("Write");
        for (i, piece) in expected.chunks(1024).enumerate() {
            let mut nonce = Nonce::default();
            nonce[4] = i as u8;
            let header = (piece.len() as u16).to_le_bytes();
            let bytes = key
                .encrypt(
                    &nonce,
                    Payload {
                        msg: piece,
                        aad: &header,
                    },
                )
                .unwrap();
            b.write_all(&header).await.unwrap();
            b.write_all(&bytes).await.unwrap();
        }
        b.shutdown().await.unwrap();
    };
    let receive = async {
        for byte in &expected {
            assert_eq!(bridge.read_u8().await.unwrap(), *byte);
        }
        assert_eq!(bridge.read(&mut [0]).await.unwrap(), 0);
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(send, receive);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn event_queue_is_bounded_and_wakes_an_idle_connection() {
    let (a, mut b) = duplex(1024);
    let (mut bridge, events, pair) = EncryptedStream::new(a);
    assert!(pair.send(session()).is_ok());
    bridge.write_all(b"M4").await.unwrap();
    bridge.flush().await.unwrap();
    let task = tokio::spawn(async move { bridge.read_u8().await });
    tokio::task::yield_now().await;
    for _ in 0..16 {
        events.try_send(vec![3]).unwrap();
    }
    assert!(events.try_send(vec![4]).is_err());
    let mut data = [0; 2 + 16 * 19];
    tokio::time::timeout(Duration::from_secs(2), b.read_exact(&mut data))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&data[0..2], b"M4");
    b.shutdown().await.unwrap();
    assert!(task.await.unwrap().is_err());
}

#[tokio::test]
async fn incomplete_or_unauthenticated_input_never_returns_plaintext() {
    use std::io::ErrorKind::{InvalidData, UnexpectedEof};
    for (wire, expected) in [
        (vec![1], UnexpectedEof),
        (vec![1, 0, 9], UnexpectedEof),
        (vec![0, 0], InvalidData),
        (vec![1, 4], InvalidData),
        ([vec![1, 0], vec![0; 17]].concat(), InvalidData),
    ] {
        let (a, mut b) = duplex(128);
        let (mut bridge, _events, pair) = EncryptedStream::new(a);
        assert!(pair.send(session()).is_ok());
        bridge.write_all(b"M4").await.unwrap();
        bridge.flush().await.unwrap();
        b.write_all(&wire).await.unwrap();
        b.shutdown().await.unwrap();
        let mut buf = [0x55; 32];
        assert_eq!(bridge.read(&mut buf).await.unwrap_err().kind(), expected);
        assert_eq!(buf, [0x55; 32]);
    }
}
