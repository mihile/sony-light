//! Sony MDR binary frame encoder and streaming decoder.
//!
//! Wire format:
//! `[0x3E] escape([DataType:1][Seq:1][PayloadLenBE:4][Payload:N][Checksum:1]) [0x3C]`
//!
//! Escaped bytes inside frame body:
//! - `0x3C` (`<`) -> `0x3D 0x2C`
//! - `0x3D` (`=`) -> `0x3D 0x2D`
//! - `0x3E` (`>`) -> `0x3D 0x2E`

pub const START_MARKER: u8 = 0x3E; // '>'
pub const END_MARKER: u8 = 0x3C; // '<'
pub const ESCAPE_SENTRY: u8 = 0x3D; // '='
pub const ESCAPED_3C: u8 = 0x2C; // 44
pub const ESCAPED_3D: u8 = 0x2D; // 45
pub const ESCAPED_3E: u8 = 0x2E; // 46

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DataType {
    Data = 0x00,
    Ack = 0x01,
    DataMcNo1 = 0x02,
    DataIcd = 0x09,
    DataEv = 0x0A,
    DataMdr = 0x0C,
    DataCommon = 0x0D,
    DataMdrNo2 = 0x0E,
    Shot = 0x10,
    ShotMdr = 0x1C,
    ShotMdrNo2 = 0x1E,
    Unknown(u8),
}

impl DataType {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0x00 => Self::Data,
            0x01 => Self::Ack,
            0x02 => Self::DataMcNo1,
            0x09 => Self::DataIcd,
            0x0A => Self::DataEv,
            0x0C => Self::DataMdr,
            0x0D => Self::DataCommon,
            0x0E => Self::DataMdrNo2,
            0x10 => Self::Shot,
            0x1C => Self::ShotMdr,
            0x1E => Self::ShotMdrNo2,
            other => Self::Unknown(other),
        }
    }

    pub fn as_u8(self) -> u8 {
        match self {
            Self::Data => 0x00,
            Self::Ack => 0x01,
            Self::DataMcNo1 => 0x02,
            Self::DataIcd => 0x09,
            Self::DataEv => 0x0A,
            Self::DataMdr => 0x0C,
            Self::DataCommon => 0x0D,
            Self::DataMdrNo2 => 0x0E,
            Self::Shot => 0x10,
            Self::ShotMdr => 0x1C,
            Self::ShotMdrNo2 => 0x1E,
            Self::Unknown(v) => v,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub data_type: DataType,
    pub seq: u8,
    pub payload: Vec<u8>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FrameError {
    #[error("frame too short")]
    TooShort,
    #[error("missing start/end markers")]
    BadMarker,
    #[error("invalid escape sequence")]
    BadEscape,
    #[error("checksum mismatch: expected 0x{expected:02X}, got 0x{actual:02X}")]
    BadChecksum { expected: u8, actual: u8 },
    #[error("payload length mismatch: header={declared}, actual={actual}")]
    LengthMismatch { declared: usize, actual: usize },
}

pub fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |acc, &b| acc.wrapping_add(b))
}

pub fn escape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 8);
    for &b in data {
        match b {
            0x3C => {
                out.push(ESCAPE_SENTRY);
                out.push(ESCAPED_3C);
            }
            0x3D => {
                out.push(ESCAPE_SENTRY);
                out.push(ESCAPED_3D);
            }
            0x3E => {
                out.push(ESCAPE_SENTRY);
                out.push(ESCAPED_3E);
            }
            other => out.push(other),
        }
    }
    out
}

pub fn unescape(data: &[u8]) -> Result<Vec<u8>, FrameError> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        let b = data[i];
        i += 1;
        if b == ESCAPE_SENTRY {
            if i >= data.len() {
                return Err(FrameError::BadEscape);
            }
            let next = data[i];
            i += 1;
            match next {
                ESCAPED_3C => out.push(0x3C),
                ESCAPED_3D => out.push(0x3D),
                ESCAPED_3E => out.push(0x3E),
                _ => return Err(FrameError::BadEscape),
            }
        } else {
            out.push(b);
        }
    }
    Ok(out)
}

/// Pack a command payload into a framed Sony MDR packet.
pub fn pack_frame(data_type: DataType, seq: u8, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(payload.len() + 7);
    body.push(data_type.as_u8());
    body.push(seq);
    body.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    body.extend_from_slice(payload);
    let sum = checksum(&body);
    body.push(sum);

    let escaped = escape(&body);
    let mut frame = Vec::with_capacity(escaped.len() + 2);
    frame.push(START_MARKER);
    frame.extend_from_slice(&escaped);
    frame.push(END_MARKER);
    frame
}

/// Build an ACK frame acknowledging `received_seq`.
/// Sony MDR alternating-bit ARQ replies with `1 - received_seq`.
pub fn pack_ack(received_seq: u8) -> Vec<u8> {
    pack_frame(DataType::Ack, 1u8.wrapping_sub(received_seq) & 1, &[])
}

/// Unpack a single framed Sony MDR packet (including leading 0x3E and trailing 0x3C).
pub fn unpack_frame(raw: &[u8]) -> Result<Frame, FrameError> {
    if raw.len() < 2 {
        return Err(FrameError::TooShort);
    }
    if raw[0] != START_MARKER || raw[raw.len() - 1] != END_MARKER {
        return Err(FrameError::BadMarker);
    }
    let body = unescape(&raw[1..raw.len() - 1])?;
    if body.len() < 7 {
        return Err(FrameError::TooShort);
    }
    let expected = body[body.len() - 1];
    let actual = checksum(&body[..body.len() - 1]);
    if expected != actual {
        return Err(FrameError::BadChecksum { expected, actual });
    }
    let data_type = DataType::from_u8(body[0]);
    let seq = body[1];
    let declared = u32::from_be_bytes([body[2], body[3], body[4], body[5]]) as usize;
    let payload = &body[6..body.len() - 1];
    if payload.len() != declared {
        return Err(FrameError::LengthMismatch {
            declared,
            actual: payload.len(),
        });
    }
    Ok(Frame {
        data_type,
        seq,
        payload: payload.to_vec(),
    })
}

/// Streaming frame extractor resilient to partial reads and noise between packets.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self {
            buf: Vec::with_capacity(1024),
        }
    }

    pub fn clear(&mut self) {
        self.buf.clear();
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<Result<Frame, FrameError>> {
        self.buf.extend_from_slice(bytes);
        let mut results = Vec::new();
        loop {
            let Some(start) = self.buf.iter().position(|&b| b == START_MARKER) else {
                self.buf.clear();
                break;
            };
            if start > 0 {
                self.buf.drain(..start);
            }
            let Some(end_rel) = self.buf[1..].iter().position(|&b| b == END_MARKER) else {
                // Keep buffer bounded if corrupted stream never closes.
                if self.buf.len() > 8192 {
                    self.buf.clear();
                }
                break;
            };
            let end = end_rel + 1;
            let raw: Vec<u8> = self.buf.drain(..=end).collect();
            results.push(unpack_frame(&raw));
        }
        results
    }
}
