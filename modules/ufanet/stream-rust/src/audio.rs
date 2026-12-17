// Fixed-size, mono-only FDK interface. No pointers survive a call except
// the two opaque handles. A codec is owned by a single worker thread.
use crate::Result;
use fdk_aac_sys::*;
use std::ptr::{null, null_mut};

pub struct Decoder(HANDLE_AACDECODER);
impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { aacDecoder_Close(self.0) }
    }
}
impl Decoder {
    pub fn new(mut config: Vec<u8>) -> Result<Self> {
        unsafe {
            let raw = aacDecoder_Open(TRANSPORT_TYPE_TT_MP4_RAW, 1);
            if raw.is_null() {
                return Err("decoder allocation".into());
            }
            let decoder = Self(raw);
            let len = config.len() as u32;
            if aacDecoder_ConfigRaw(raw, &mut config.as_mut_ptr(), &len) != 0 {
                return Err("unsupported audio configuration".into());
            }
            Ok(decoder)
        }
    }

    pub fn decode<'a>(
        &mut self,
        data: &mut [u8],
        pcm: &'a mut [i16; 2048],
        rate: i32,
    ) -> Result<&'a [i16]> {
        unsafe {
            let len = data.len() as u32;
            let mut left = len;
            if aacDecoder_Fill(self.0, &mut data.as_mut_ptr(), &len, &mut left) != 0
                || left != 0
                || aacDecoder_DecodeFrame(self.0, pcm.as_mut_ptr(), pcm.len() as i32, 0) != 0
            {
                return Err("AAC decode".into());
            }
            let info = aacDecoder_GetStreamInfo(self.0)
                .as_ref()
                .ok_or("missing audio info")?;
            if info.numChannels != 1
                || info.sampleRate != rate
                || !(1..=2048).contains(&info.frameSize)
            {
                return Err("unexpected audio layout".into());
            }
            Ok(&pcm[..info.frameSize as usize])
        }
    }
}

pub struct Encoder(HANDLE_AACENCODER);
impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            aacEncClose(&mut self.0);
        }
    }
}

impl Encoder {
    pub fn new(samples: usize, kbps: u16) -> Result<Self> {
        if !matches!(samples, 480 | 512) || !(8..=96).contains(&kbps) {
            return Err("invalid ELD mode".into());
        }
        unsafe {
            let mut raw = null_mut();
            // Mono ELD uses SBR at the negotiated bitrate. No stereo or metadata.
            // A zero mask would allocate all available FDK encoder modules.
            const AAC_AND_SBR: u32 = 0x01 | 0x02;
            if aacEncOpen(&mut raw, AAC_AND_SBR, 1) != 0 || raw.is_null() {
                return Err("encoder allocation".into());
            }
            let encoder = Self(raw);
            for (p, v) in [
                (AACENC_PARAM_AACENC_AOT, 39),
                (AACENC_PARAM_AACENC_SAMPLERATE, 16000),
                (AACENC_PARAM_AACENC_CHANNELMODE, 1),
                (AACENC_PARAM_AACENC_BITRATE, u32::from(kbps) * 1000),
                (AACENC_PARAM_AACENC_TRANSMUX, 0),
                (AACENC_PARAM_AACENC_GRANULE_LENGTH, samples as u32),
                (AACENC_PARAM_AACENC_AFTERBURNER, 1),
            ] {
                if aacEncoder_SetParam(raw, p, v) != 0 {
                    return Err(format!("ELD parameter {p}").into());
                }
            }
            if aacEncEncode(raw, null(), null(), null(), null_mut()) != 0 {
                return Err("ELD initialization".into());
            }
            let mut info: AACENC_InfoStruct = std::mem::zeroed();
            if aacEncInfo(raw, &mut info) != 0 || info.frameLength as usize != samples {
                return Err("ELD frame length".into());
            }
            Ok(encoder)
        }
    }

    pub fn encode<'a>(&mut self, pcm: &mut [i16], buf: &'a mut [u8; 1024]) -> Result<&'a [u8]> {
        let input = AACENC_BufDesc {
            numBufs: 1,
            bufs: &mut pcm.as_mut_ptr().cast(),
            bufferIdentifiers: &mut 0,
            bufSizes: &mut (std::mem::size_of_val(pcm) as i32),
            bufElSizes: &mut 2,
        };
        let output = AACENC_BufDesc {
            numBufs: 1,
            bufs: &mut buf.as_mut_ptr().cast(),
            bufferIdentifiers: &mut 3,
            bufSizes: &mut (buf.len() as i32),
            bufElSizes: &mut 1,
        };
        let args = AACENC_InArgs {
            numInSamples: pcm.len() as i32,
            numAncBytes: 0,
        };
        unsafe {
            let mut out: AACENC_OutArgs = std::mem::zeroed();
            if aacEncEncode(self.0, &input, &output, &args, &mut out) != 0
                || out.numInSamples != args.numInSamples
            {
                return Err("ELD encoding".into());
            }
            Ok(buf
                .get(..out.numOutBytes as usize)
                .ok_or("invalid encoder length")?)
        }
    }
}

// Second-order high pass at 145 Hz, mono 8 kHz input. Interpolate the
// half samples for the negotiated 16 kHz ELD clock without a frame queue.
#[derive(Default)]
pub struct Voice {
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}
impl Voice {
    pub fn upsample(&mut self, x: i16) -> [i16; 2] {
        let x = x as f32;
        let y = 0.92262 * (x - 2. * self.x1 + self.x2) + 1.83924 * self.y1 - 0.85124 * self.y2;
        let pair = [((y + self.y1) * 0.5) as i16, y as i16];
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        pair
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eld_round_trip() {
        for size in [480, 512] {
            let mut enc = Encoder::new(size, 24).unwrap();
            let mut info: AACENC_InfoStruct = unsafe { std::mem::zeroed() };
            assert_eq!(unsafe { aacEncInfo(enc.0, &mut info) }, 0);
            assert_eq!(
                &info.confBuf[..info.confSize as usize],
                &[
                    0xf8,
                    0xf0,
                    if size == 480 { 0x31 } else { 0x21 },
                    0x2c,
                    0,
                    0xbc,
                    0
                ]
            );
            let mut dec = Decoder::new(info.confBuf[..info.confSize as usize].to_vec()).unwrap();
            let mut loud = false;
            for k in 0..10 {
                let mut pcm: Vec<_> = (0..size)
                    .map(|i| (10000. * ((i + k * size) as f32 * 0.17).sin()) as i16)
                    .collect();
                let mut buf = [0; 1024];
                let mut bytes = enc.encode(&mut pcm, &mut buf).unwrap().to_vec();
                let mut samples = [0; 2048];
                let decoded = dec.decode(&mut bytes, &mut samples, 16000).unwrap();
                assert_eq!(decoded.len(), size);
                loud |= decoded.iter().any(|s| s.unsigned_abs() > 2000);
            }
            assert!(loud);
        }
    }
}
