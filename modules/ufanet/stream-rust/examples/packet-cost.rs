// Fixed SRTP workload. No network, camera data or installation keys.
use libsrtp::{MasterKey, ProtectionProfile, SendSession, StreamConfig};
use std::time::Instant;

fn main() {
    let suite = ProtectionProfile::Aes128CmHmacSha180;
    let config = StreamConfig::new(
        vec![MasterKey::new(&vec![1; 16], &vec![2; 14], &None)],
        &suite,
        &suite,
    );
    let mut session = SendSession::new();
    session.add_stream(Some(18), &config).unwrap();
    let mut packet = Vec::with_capacity(1240);
    for pass in 0..4 {
        let start = Instant::now();
        for index in 0..4000 {
            let seq: u16 = pass * 4000 + index;
            packet.clear();
            packet.extend([0x80, 99]);
            packet.extend(seq.to_be_bytes());
            packet.extend((u32::from(seq) * 90).to_be_bytes());
            packet.extend(18u32.to_be_bytes());
            packet.resize(1230, 0x55);
            packet = session.rtp_protect(packet).unwrap();
            assert_eq!(std::hint::black_box(&packet).len(), 1240);
        }
        println!("packets=4000 us={}", start.elapsed().as_micros());
    }
}
