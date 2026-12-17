mod audio;
mod direct;
mod mic;
mod mp4;
mod pacing;
mod rtp;
use rtp::{Sender, Track};
use serde::Deserialize;
use std::{
    io::{self, BufReader, Read},
    sync::mpsc::{Receiver, sync_channel},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Deserialize)]
struct Plan {
    relay: u16,
    direct: Option<direct::Ports>,
    reference: String,
    video: Track,
    audio: Track,
    mtu: usize,
    samples: usize,
    kbps: u16,
}

fn transcode(
    mut stream: Sender,
    mut decoder: audio::Decoder,
    mut encoder: audio::Encoder,
    frames: Receiver<(Instant, bool, Vec<u8>)>,
    samples: usize,
) -> Result<()> {
    let mut pcm = [0; 2048];
    let mut input = [0; 512];
    let mut out = [0; 1024];
    let mut filled = 0;
    let mut ts = 0u32;
    let mut cadence = None;
    let mut voice = audio::Voice::default();
    for (start, priming, mut bytes) in frames {
        let decoded = decoder.decode(&mut bytes, &mut pcm, 8000)?;
        // Some feeds start with two AAC units at timestamp zero. Decode
        // both for overlap history, but do not play an extra 128 ms of
        // all-zero priming samples before the first real unit.
        if priming && decoded.iter().all(|&s| s == 0) {
            continue;
        }
        let clock = cadence.get_or_insert_with(|| pacing::AudioClock::new(start, samples));
        for sample in decoded {
            let pair = voice.upsample(*sample);
            input[filled..filled + 2].copy_from_slice(&pair);
            filled += 2;
            if filled == samples {
                let frame = encoder.encode(&mut input[..samples], &mut out)?;
                if !frame.is_empty() {
                    let due = clock.next();
                    std::thread::sleep(due.saturating_duration_since(Instant::now()));
                    stream.present_at(clock.presentation());
                    stream.audio(ts, frame)?;
                    ts = ts.wrapping_add(samples as u32);
                    clock.advance(Instant::now());
                }
                filled = 0;
            }
        }
    }
    Ok(())
}

fn stream(plan: Plan, mut r: impl Read) -> Result<()> {
    let (tag, n) = mp4::header(&mut r)?;
    if &tag != b"ftyp" {
        return Err("missing file type".into());
    }
    mp4::metadata(&mut r, n)?;
    let (tag, n) = mp4::header(&mut r)?;
    if &tag != b"moov" {
        return Err("no movie header".into());
    }
    let init = mp4::init(&mp4::metadata(&mut r, n)?)?;
    let video = Sender::open(&plan.video, plan.direct.as_ref().map(|p| &p.video))?;
    let audio = Sender::open(&plan.audio, plan.direct.as_ref().map(|p| &p.audio))?;
    let direct = plan.direct.is_some();
    let (pictures, queue) = pacing::queue();
    let picture = std::thread::Builder::new()
        .name("h264".into())
        .stack_size(128 * 1024)
        .spawn(move || pacing::video(video, queue, plan.mtu, init))?;
    let (tx, rx) = sync_channel(6);
    let (ready, check) = sync_channel(1);
    let sound = std::thread::Builder::new()
        .name("aac".into())
        .stack_size(512 * 1024)
        .spawn(move || -> Result<()> {
            let dec = audio::Decoder::new(vec![0x15, 0x88])?;
            let enc = audio::Encoder::new(plan.samples, plan.kbps)?;
            ready.send(())?;
            transcode(audio, dec, enc, rx, plan.samples)
        })?;
    check.recv_timeout(Duration::from_secs(2))?;
    let mut progress = Instant::now();
    let started = progress;
    let mut clock = None;
    let mut first_audio = true;
    loop {
        let (tag, n) = mp4::header(&mut r)?;
        if &tag != b"moof" {
            return Err("no fragment".into());
        }
        let meta = mp4::metadata(&mut r, n)?;
        let (tag, n) = mp4::header(&mut r)?;
        if &tag != b"mdat" {
            return Err("no media".into());
        }
        let entries = mp4::samples(&meta, n)?;
        if sound.is_finished() {
            return Err("audio worker ended".into());
        }
        if picture.is_finished() {
            return Err("video worker ended".into());
        }
        let mut entries = entries.into_iter().peekable();
        while let Some(sample) = entries.next() {
            if sample.video {
                if direct && clock.is_none() {
                    // Commit the SRTP sequence before enabling either sender.
                    println!("direct_ready");
                }
                let timeline = clock.get_or_insert_with(|| pacing::Clock::new(sample.timestamp));
                pictures.enqueue(
                    &mut r,
                    sample.timestamp,
                    sample.size,
                    timeline.due(sample.timestamp)?,
                )?;
            } else {
                let mut bytes = vec![0; sample.size];
                r.read_exact(&mut bytes)?;
                if let Some(timeline) = clock {
                    let priming = first_audio
                        && entries
                            .peek()
                            .is_some_and(|s| !s.video && s.timestamp == sample.timestamp);
                    first_audio = false;
                    tx.send((timeline.start(), priming, bytes))
                        .map_err(|_| "audio worker failed")?;
                }
            }
        }
        if progress.elapsed() >= Duration::from_millis(500) && clock.is_some() {
            println!("out_time_us={}", started.elapsed().as_micros());
            progress = Instant::now();
        }
    }
}

fn run(plan: Plan) -> Result<()> {
    if plan.relay < 1024
        || plan.reference.len() != 12
        || !plan.reference.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err("invalid camera".into());
    }
    let short = Some(Duration::from_secs(4));
    let agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_connect(short)
        .timeout_recv_response(short)
        .timeout_per_read(short)
        .max_idle_connections(0)
        .build()
        .new_agent();
    let url = format!(
        "http://127.0.0.1:{}/camera/{}/live.mp4",
        plan.relay, plan.reference
    );
    let reply = agent.get(url).call()?;
    if reply.status() != 302 {
        return Err("expected relay redirect".into());
    }
    let location = reply
        .headers()
        .get("location")
        .ok_or("no camera location")?
        .to_str()?;
    let uri = location.parse::<ureq::http::Uri>()?;
    let host = uri.host().ok_or("missing host")?;
    if uri.scheme_str() != Some("https")
        || !["ucams.ru", "ufanet.ru"]
            .iter()
            .any(|d| host == *d || host.strip_suffix(d).is_some_and(|p| p.ends_with('.')))
    {
        return Err("unexpected camera provider".into());
    }
    let response = agent.get(location).call()?;
    if response.status() != 200 {
        return Err("feed unavailable".into());
    }
    stream(
        plan,
        BufReader::with_capacity(16384, response.into_body().into_reader()),
    )
}

fn main() {
    let result = (|| -> Result<()> {
        if std::env::args().nth(1).as_deref() == Some("--mic") {
            return mic::run(io::stdin().lock());
        }
        let plan = serde_json::from_reader(io::stdin().lock().take(4096))?;
        run(plan)
    })();
    // Never log a signed media URL, access token or SRTP parameters.
    if result.is_err() {
        eprintln!("Ufanet native stream ended");
        std::process::exit(1)
    }
}
