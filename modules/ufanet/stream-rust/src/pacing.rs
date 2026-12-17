// Ufanet sends interleaved runs in bursts of roughly 250 ms. Demux ahead
// of playout, keeping only compressed data and a fixed number of chunks.
use crate::{Result, mp4::Init, rtp::Sender};
use std::{
    io::{self, Read},
    sync::mpsc::{Receiver, SyncSender, sync_channel},
    time::{Duration, Instant},
};

// Cover two typical 250 ms fragments plus time to send a large IDR.
const LEAD: Duration = Duration::from_millis(560);
// A partial chunk also takes a slot. Keep 512 KiB total, but leave room
// for a run of small pictures alongside a 310 KiB IDR before the AAC run.
const CHUNK: usize = 8 * 1024;
const CAPACITY: usize = 512 * 1024 / CHUNK;

#[derive(Clone, Copy)]
pub struct Clock {
    epoch: Instant,
    first: u64,
}

impl Clock {
    pub fn new(first: u64) -> Self {
        Self {
            epoch: Instant::now() + LEAD,
            first,
        }
    }
    pub fn due(&self, stamp: u64) -> Result<Instant> {
        let delta = stamp
            .checked_sub(self.first)
            .ok_or("reversed video clock")?;
        let due = self
            .epoch
            .checked_add(Duration::from_millis(delta))
            .ok_or("invalid clock")?;
        if due.saturating_duration_since(Instant::now()) > Duration::from_secs(2) {
            return Err("video clock jump".into());
        }
        Ok(due)
    }
    pub fn start(&self) -> Instant {
        self.epoch
    }
}

// Once a frame starts the queue contains exactly its remaining bytes before
// the next frame descriptor. Even a very large keyframe can drain in pieces.
pub struct Part {
    timestamp: u64,
    size: usize,
    due: Instant,
    bytes: Vec<u8>,
}

pub struct Input {
    send: SyncSender<Part>,
    spare: Receiver<Vec<u8>>,
}

pub struct Pictures {
    parts: Receiver<Part>,
    recycle: SyncSender<Vec<u8>>,
}

pub fn queue() -> (Input, Pictures) {
    let (send, parts) = sync_channel(CAPACITY);
    // At most a full queue plus one chunk on each side. Grow on demand.
    let (recycle, spare) = sync_channel(CAPACITY + 2);
    (Input { send, spare }, Pictures { parts, recycle })
}

impl Input {
    pub fn enqueue(
        &self,
        r: &mut impl Read,
        timestamp: u64,
        size: usize,
        due: Instant,
    ) -> Result<()> {
        let mut left = size;
        while left > 0 {
            let mut bytes = self.spare.try_recv().unwrap_or_else(|_| vec![0; CHUNK]);
            let used = left.min(CHUNK);
            r.read_exact(&mut bytes[..used])?;
            left -= used;
            self.send
                .send(Part {
                    timestamp,
                    size,
                    due,
                    bytes,
                })
                .map_err(|_| "video worker failed")?;
        }
        Ok(())
    }
}

struct Frame<'a> {
    queue: &'a Pictures,
    data: io::Cursor<Vec<u8>>,
    remaining: usize,
}

impl Drop for Frame<'_> {
    fn drop(&mut self) {
        let _ = self
            .queue
            .recycle
            .try_send(std::mem::take(self.data.get_mut()));
    }
}

impl Read for Frame<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 || buf.is_empty() {
            return Ok(0);
        }
        if self.data.position() as usize == CHUNK {
            let next = self
                .queue
                .parts
                .recv()
                .map_err(|_| io::ErrorKind::UnexpectedEof)?;
            let previous = std::mem::replace(&mut self.data, io::Cursor::new(next.bytes));
            let _ = self.queue.recycle.try_send(previous.into_inner());
        }
        // Never expose unused bytes from a recycled buffer on a short final chunk.
        let limit = buf.len().min(self.remaining);
        let n = self.data.read(&mut buf[..limit])?;
        self.remaining -= n;
        Ok(n)
    }
}

// A single H.264 frame may span hundreds of datagrams. Keep the sender
// on the CPU selected for this worker to avoid switching transmit queues
// mid-frame. This is a hint for the lifetime of this thread only.
#[cfg(target_os = "linux")]
fn keep_sender_cpu() {
    // SAFETY: CPU_SET is passed a checked index and a live mask. A pid of
    // zero limits sched_setaffinity to the calling thread. On systems with
    // restricted affinity, retaining the original scheduler policy is safe.
    unsafe {
        let cpu = libc::sched_getcpu();
        if cpu >= 0 && cpu < libc::CPU_SETSIZE as i32 {
            let mut mask: libc::cpu_set_t = std::mem::zeroed();
            libc::CPU_SET(cpu as usize, &mut mask);
            let _ = libc::sched_setaffinity(0, std::mem::size_of_val(&mask), &mask);
        }
    }
}

pub fn video(mut sender: Sender, queue: Pictures, mtu: usize, init: Init) -> Result<()> {
    #[cfg(target_os = "linux")]
    keep_sender_cpu();
    let mut earliest = Instant::now();
    while let Ok(first) = queue.parts.recv() {
        let mut frame = Frame {
            queue: &queue,
            data: io::Cursor::new(first.bytes),
            remaining: first.size,
        };
        let lead = sender
            .frame_pace(first.size)
            .time(first.size)
            .min(Duration::from_millis(90));
        // If the network stalls longer than the reserve, recover over
        // several frames instead of sending a whole run at once.
        std::thread::sleep(
            (first.due.max(earliest) - lead).saturating_duration_since(Instant::now()),
        );
        sender.present_at(first.due);
        sender.video(
            &mut frame,
            first.size,
            (first.timestamp as u32).wrapping_mul(90),
            mtu,
            &init,
        )?;
        earliest = Instant::now() + Duration::from_millis(22);
    }
    Ok(())
}

// A 310 KiB IDR takes ~71 ms at the original 36 Mbit/s. A direct
// sender can fit that into one 40 ms frame period. Reserve 8 ms for
// scheduler/crypto overhead, cap at 80 Mbit/s, keep loopback unchanged.
pub struct FramePace(u64);

impl FramePace {
    pub fn new(size: usize, direct: bool) -> Self {
        let nanos = if direct {
            (32_000_000 / size.max(1) as u64).clamp(100, 225)
        } else {
            225
        };
        Self(nanos)
    }

    pub fn time(&self, bytes: usize) -> Duration {
        Duration::from_nanos(bytes as u64 * self.0)
    }
}

// Keep the AAC clock anchored to the video timeline. After a delayed read
// recover up to 2 ms per packet instead of bursting or adding permanent lag.
pub struct AudioClock {
    pts: Instant,
    earliest: Instant,
    interval: Duration,
}
impl AudioClock {
    pub fn new(start: Instant, samples: usize) -> Self {
        Self {
            pts: start,
            earliest: start,
            interval: Duration::from_micros(samples as u64 * 1_000_000 / 16000),
        }
    }
    pub fn next(&self) -> Instant {
        self.pts.max(self.earliest)
    }
    pub fn presentation(&self) -> Instant {
        self.pts
    }
    pub fn advance(&mut self, sent: Instant) {
        self.pts += self.interval;
        self.earliest = sent + self.interval - Duration::from_millis(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_idr_and_twenty_small_frames_leave_space_for_demux() {
        let (input, pictures) = queue();
        let now = Instant::now();
        let idr = 310 * 1024usize;
        assert!(idr.div_ceil(CHUNK) + 20 <= CAPACITY);
        input.enqueue(&mut io::repeat(1), 0, idr, now).unwrap();
        for n in 1..=20 {
            input
                .enqueue(&mut io::repeat(2), n * 40, 4096, now)
                .unwrap();
        }
        // No receiver was running. The producer can now reach interleaved audio.
        assert_eq!(pictures.parts.try_iter().count(), idr.div_ceil(CHUNK) + 20);
    }

    #[test]
    fn recycles_storage_without_exposing_previous_frame() {
        let (input, queue) = queue();
        let mut previous = None;
        for n in (1..=1000).rev() {
            input
                .enqueue(&mut io::repeat(n as u8), 0, n, Instant::now())
                .unwrap();
            let part = queue.parts.recv().unwrap();
            if let Some(ptr) = previous {
                assert_eq!(part.bytes.as_ptr(), ptr);
            }
            previous = Some(part.bytes.as_ptr());
            let mut f = Frame {
                queue: &queue,
                data: io::Cursor::new(part.bytes),
                remaining: part.size,
            };
            let mut data = Vec::new();
            f.read_to_end(&mut data).unwrap();
            assert_eq!(data, vec![n as u8; n]);
        }
    }

    #[test]
    fn only_large_direct_frames_accelerate_and_stay_bounded() {
        for size in [0, 2048, 120_000] {
            assert_eq!(
                FramePace::new(size, true).time(size),
                FramePace::new(size, false).time(size)
            );
        }
        let large = 310 * 1024;
        let pace = FramePace::new(large, true);
        assert!(pace.time(large) <= Duration::from_millis(32));
        assert_eq!(pace.time(large), pace.time(large / 2) * 2);
        assert!(FramePace::new(large, false).time(large) > Duration::from_millis(70));
        assert_eq!(
            FramePace::new(2 * 1024 * 1024, true).time(1000),
            Duration::from_micros(100)
        );
    }

    #[test]
    fn large_keyframe_drains_across_queue_boundary() {
        let input: Vec<_> = (0..CHUNK * (CAPACITY + 2) + 5)
            .map(|i| (i % 251) as u8)
            .collect();
        let (tx, rx) = queue();
        std::thread::scope(|s| {
            let bytes = &input[..];
            s.spawn(move || {
                tx.enqueue(&mut &bytes[..], 0, bytes.len(), Instant::now())
                    .unwrap();
                tx.enqueue(&mut &[77u8][..], 40, 1, Instant::now()).unwrap();
            });
            let first = rx.parts.recv().unwrap();
            let mut reader = Frame {
                queue: &rx,
                data: io::Cursor::new(first.bytes),
                remaining: first.size,
            };
            let mut out = vec![];
            reader.read_to_end(&mut out).unwrap();
            assert_eq!(out, input);
            let short = rx.parts.recv().unwrap();
            let mut reader = Frame {
                queue: &rx,
                data: io::Cursor::new(short.bytes),
                remaining: short.size,
            };
            out.clear();
            reader.read_to_end(&mut out).unwrap();
            assert_eq!(out, [77]);
        });
    }
    #[test]
    fn preserves_camera_cadence_and_rejects_bad_time() {
        let clock = Clock::new(9500);
        for n in [0, 40, 80, 160, 201, 240] {
            assert_eq!(
                clock.due(9500 + n).unwrap(),
                clock.start() + Duration::from_millis(n)
            );
        }
        assert!(clock.due(9499).is_err());
        assert!(clock.due(u64::MAX).is_err());
    }
    #[test]
    fn late_sound_neither_bursts_nor_drifts() {
        for n in [480, 512] {
            let start = Instant::now();
            let mut clock = AudioClock::new(start, n);
            let mut last = start + Duration::from_millis(80);
            for _ in 0..50 {
                clock.advance(last);
                let due = clock.next();
                assert!(due - last >= Duration::from_millis(28));
                last = due;
            }
            assert_eq!(
                last,
                start + Duration::from_millis(if n == 480 { 1500 } else { 1600 })
            );
        }
    }
}
