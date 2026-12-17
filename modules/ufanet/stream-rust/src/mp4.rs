// The low-delay feed has two tracks, a millisecond clock, default-base-is-moof
// and one run per track. Reject other layouts before emitting media.
use crate::Result;
use std::io::Read;

pub struct Init {
    pub headers: Vec<Vec<u8>>,
}
pub struct Sample {
    pub video: bool,
    pub timestamp: u64,
    pub size: usize,
}

fn word(b: &[u8], i: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(
        b.get(i..i + 4).ok_or("short integer")?.try_into()?,
    ))
}
fn next<'a>(b: &mut &'a [u8]) -> Result<([u8; 4], &'a [u8])> {
    let n = word(b, 0)? as usize;
    if n < 8 || n > b.len() {
        return Err("invalid box length".into());
    }
    let (a, rest) = b.split_at(n);
    *b = rest;
    Ok((a[4..8].try_into()?, &a[8..]))
}
fn find<'a>(mut b: &'a [u8], kind: &[u8; 4]) -> Result<&'a [u8]> {
    while !b.is_empty() {
        let (k, v) = next(&mut b)?;
        if &k == kind {
            return Ok(v);
        }
    }
    Err("missing MP4 field".into())
}
pub fn header(r: &mut impl Read) -> Result<([u8; 4], usize)> {
    let mut b = [0; 8];
    r.read_exact(&mut b)?;
    let size = word(&b, 0)? as usize;
    if !(8..=4 * 1024 * 1024).contains(&size) {
        return Err("invalid stream box".into());
    }
    Ok((b[4..].try_into()?, size - 8))
}
pub fn metadata(r: &mut impl Read, n: usize) -> Result<Vec<u8>> {
    if n > 64 * 1024 {
        return Err("oversized metadata".into());
    }
    let mut b = vec![0; n];
    r.read_exact(&mut b)?;
    Ok(b)
}
pub fn init(mut b: &[u8]) -> Result<Init> {
    let mut headers = vec![];
    let mut audio = false;
    while !b.is_empty() {
        let (tag, track) = next(&mut b)?;
        if &tag != b"trak" {
            continue;
        }
        let id = word(find(track, b"tkhd")?, 12)?;
        let mdia = find(track, b"mdia")?;
        if word(find(mdia, b"mdhd")?, 12)? != 1000 {
            return Err("unsupported clock".into());
        }
        let entries = find(find(find(mdia, b"minf")?, b"stbl")?, b"stsd")?
            .get(8..)
            .ok_or("stsd")?;
        match id {
            1 if headers.is_empty() => {
                let avcc = find(find(entries, b"avc1")?.get(78..).ok_or("avc1")?, b"avcC")?;
                if avcc.len() < 7 || avcc[0] != 1 || avcc[4] & 3 != 3 || avcc[5] & 31 != 1 {
                    return Err("AVC layout".into());
                }
                let mut p = &avcc[6..];
                for nal in [7, 8] {
                    if nal == 8 {
                        if p.first() != Some(&1) {
                            return Err("PPS count".into());
                        }
                        p = &p[1..];
                    }
                    let n =
                        u16::from_be_bytes(p.get(..2).ok_or("AVC length")?.try_into()?) as usize;
                    let data = p.get(2..2 + n).ok_or("AVC header")?;
                    if data.is_empty() || data[0] & 31 != nal || n > 1024 {
                        return Err("parameter set".into());
                    }
                    headers.push(data.to_vec());
                    p = &p[2 + n..];
                }
            }
            2 if !audio => {
                let esds = find(find(entries, b"mp4a")?.get(28..).ok_or("mp4a")?, b"esds")?;
                // MPEG-4 DecoderSpecificInfo, AAC LC mono at 8 kHz.
                if !esds
                    .windows(7)
                    .any(|s| s == [5, 128, 128, 128, 2, 0x15, 0x88])
                {
                    return Err("unsupported source AAC".into());
                }
                audio = true;
            }
            _ => return Err("track layout".into()),
        }
    }
    if headers.len() != 2 || !audio {
        return Err("missing tracks".into());
    }
    Ok(Init { headers })
}

pub fn samples(mut b: &[u8], bytes: usize) -> Result<Vec<Sample>> {
    let start = b.len() + 16;
    let mut runs = Vec::new();
    while !b.is_empty() {
        let (tag, traf) = next(&mut b)?;
        if &tag != b"traf" {
            continue;
        }
        let h = find(traf, b"tfhd")?;
        let tfdt = find(traf, b"tfdt")?;
        let run = find(traf, b"trun")?;
        let id = word(h, 4)?;
        if !matches!(id, 1 | 2)
            || word(h, 0)? != 0x2003a
            || word(tfdt, 0)? != 0x01000000
            || runs.len() >= 2
            || runs.iter().any(|&(_, i, _, _, _, _)| i == id)
        {
            return Err("fragment layout".into());
        }
        let ts = u64::from_be_bytes(tfdt.get(4..12).ok_or("timestamp")?.try_into()?);
        runs.push((
            word(run, 8)? as usize,
            id,
            ts,
            word(h, 12)?,
            word(h, 16)? as usize,
            run,
        ));
    }
    runs.sort_unstable_by_key(|r| r.0);
    let mut list = Vec::new();
    let mut offset = start;
    for (pos, id, mut ts, default, default_size, run) in runs {
        let flags = word(run, 0)? & 0x00ffffff;
        if pos != offset || flags & !0x305 != 0 || flags & 1 == 0 {
            return Err("sample offsets".into());
        }
        let count = word(run, 4)? as usize;
        if count > 128 {
            return Err("long run".into());
        }
        let mut cursor = if flags & 4 != 0 { 16 } else { 12 };
        for _ in 0..count {
            let duration = if flags & 0x100 != 0 {
                let v = word(run, cursor)?;
                cursor += 4;
                v
            } else {
                default
            };
            let size = if flags & 0x200 != 0 {
                let v = word(run, cursor)? as usize;
                cursor += 4;
                v
            } else {
                default_size
            };
            if size == 0 || size > if id == 1 { 2 * 1024 * 1024 } else { 4096 } {
                return Err("sample size".into());
            }
            list.push(Sample {
                video: id == 1,
                timestamp: ts,
                size,
            });
            offset += size;
            ts = ts
                .checked_add(duration as u64)
                .ok_or("timestamp overflow")?;
        }
        if cursor != run.len() {
            return Err("run length".into());
        }
    }
    if offset != start + bytes || list.is_empty() {
        return Err("fragment size mismatch".into());
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn atom(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        [
            ((data.len() + 8) as u32).to_be_bytes().as_slice(),
            tag,
            data,
        ]
        .concat()
    }
    #[test]
    fn bounded_and_truncated() {
        assert!(header(&mut [0xffu8; 8].as_slice()).is_err());
        assert!(metadata(&mut &[][..], 65537).is_err());
        let h = atom(
            b"tfhd",
            &[
                0, 2, 0, 58, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 40, 0, 0, 0, 8, 0, 0, 0, 0,
            ],
        );
        let t = atom(b"tfdt", &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5]);
        let r = atom(
            b"trun",
            &[1, 0, 2, 1, 0, 0, 0, 2, 0, 0, 0, 104, 0, 0, 0, 9, 0, 0, 0, 8],
        );
        let durations = atom(
            b"trun",
            &[
                1, 0, 1, 1, 0, 0, 0, 2, 0, 0, 0, 104, 0, 0, 0, 39, 0, 0, 0, 41,
            ],
        );
        let uniform = atom(b"traf", &[h.clone(), t.clone(), durations].concat());
        let parsed = samples(&uniform, 16).unwrap();
        assert_eq!((parsed[1].size, parsed[1].timestamp), (8, 44));
        let frag = atom(b"traf", &[h, t, r].concat());
        assert_eq!(samples(&frag, 17).unwrap()[1].timestamp, 45);
        for n in 0..frag.len() {
            assert!(samples(&frag[..n], 17).is_err())
        }
        assert!(samples(&frag, 18).is_err());
    }
}
