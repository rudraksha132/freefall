//! Binary media frames: `[1 byte kind][8 bytes float64 ts][4 bytes uint32 seq][payload]`,
//! header big endian (struct `>BdI`, 13 bytes).

pub const HEADER_BYTES: usize = 13;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MediaKind {
    /// Client -> brain JPEG screen frame.
    ScreenFrame = 1,
    /// Client -> brain PCM16 24 kHz mono audio.
    AudioIn = 2,
    /// Brain -> client PCM16 24 kHz mono agent voice.
    VoiceOut = 3,
}

impl MediaKind {
    pub fn from_byte(b: u8) -> Option<MediaKind> {
        match b {
            1 => Some(MediaKind::ScreenFrame),
            2 => Some(MediaKind::AudioIn),
            3 => Some(MediaKind::VoiceOut),
            _ => None,
        }
    }
}

pub fn encode(kind: MediaKind, ts: f64, seq: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_BYTES + payload.len());
    out.push(kind as u8);
    out.extend_from_slice(&ts.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn decode(frame: &[u8]) -> Result<(MediaKind, f64, u32, &[u8]), String> {
    if frame.len() < HEADER_BYTES {
        return Err("short media frame".into());
    }
    let kind = MediaKind::from_byte(frame[0]).ok_or("unknown media kind")?;
    let ts = f64::from_be_bytes(frame[1..9].try_into().unwrap());
    let seq = u32::from_be_bytes(frame[9..13].try_into().unwrap());
    if !ts.is_finite() || ts < 0.0 {
        return Err("invalid media timestamp".into());
    }
    Ok((kind, ts, seq, &frame[HEADER_BYTES..]))
}

pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Result<u8, String> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err("invalid base64 character".into()),
        }
    }
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() || clean.len() % 4 != 0 {
        return Err("invalid base64 length".into());
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for (idx, chunk) in clean.chunks_exact(4).enumerate() {
        let is_last = (idx + 1) * 4 == clean.len();
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        match (chunk[2], chunk[3]) {
            (b'=', b'=') if is_last => {
                out.push((a << 2) | (b >> 4));
            }
            (c2, b'=') if is_last => {
                let c = val(c2)?;
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
            }
            (c2, c3) => {
                let c = val(c2)?;
                let d = val(c3)?;
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
                out.push((c << 6) | d);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_matches_python_struct_layout() {
        let f = encode(MediaKind::ScreenFrame, 0.5, 17, b"jpeg");
        // struct.pack(">BdI", 1, 0.5, 17) in Python
        assert_eq!(&f[..13], &[1, 0x3f, 0xe0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 17]);
        let (k, ts, seq, p) = decode(&f).unwrap();
        assert_eq!((k, ts, seq, p), (MediaKind::ScreenFrame, 0.5, 17, &b"jpeg"[..]));
        assert!(decode(&f[..5]).is_err());
        assert!(decode(&encode(MediaKind::VoiceOut, f64::NAN, 1, b"")).is_err());
    }

    #[test]
    fn decodes_standard_base64() {
        assert_eq!(decode_base64("SGVsbG8=").unwrap(), b"Hello");
        assert_eq!(decode_base64("SGk=").unwrap(), b"Hi");
        assert_eq!(decode_base64("TWFu").unwrap(), b"Man");
        assert!(decode_base64("").is_err());
        assert!(decode_base64("A===").is_err());
        assert!(decode_base64("AAAA=AAA").is_err());
    }
}
