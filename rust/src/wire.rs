use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const VERSION: u8 = 1;
pub const HEADER: usize = 8;
pub const MAX_FRAME: usize = 64 * 1024;
pub const REQUEST: u8 = 1;
pub const RESPONSE: u8 = 2;
pub const ERROR: u8 = 3;
pub const PUSH: u8 = 4;
pub const HELLO: u16 = 0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub kind: u8,
    pub opcode: u16,
    pub id: u32,
    pub payload: Vec<u8>,
}

pub(crate) fn invalid(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

impl Frame {
    pub fn new(kind: u8, opcode: u16, id: u32, payload: impl Into<Vec<u8>>) -> Self {
        Self {
            kind,
            opcode,
            id,
            payload: payload.into(),
        }
    }
    fn check(&self) -> io::Result<()> {
        if !(REQUEST..=PUSH).contains(&self.kind) || (self.kind == PUSH) != (self.id == 0) {
            return Err(invalid("invalid frame kind/id"));
        }
        if self.payload.len() > MAX_FRAME - HEADER {
            return Err(invalid("frame too large"));
        }
        Ok(())
    }
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        self.check()?;
        let n = HEADER + self.payload.len();
        let mut out = Vec::with_capacity(n + 4);
        out.extend((n as u32).to_be_bytes());
        out.extend([VERSION, self.kind]);
        out.extend(self.opcode.to_be_bytes());
        out.extend(self.id.to_be_bytes());
        out.extend(&self.payload);
        Ok(out)
    }
    pub fn decode(body: &[u8]) -> io::Result<Self> {
        if !(HEADER..=MAX_FRAME).contains(&body.len()) {
            return Err(invalid("invalid length"));
        }
        if body[0] != VERSION {
            return Err(invalid("unsupported protocol version"));
        }
        let frame = Self::new(
            body[1],
            u16::from_be_bytes([body[2], body[3]]),
            u32::from_be_bytes(body[4..8].try_into().unwrap()),
            body[8..].to_vec(),
        );
        frame.check()?;
        Ok(frame)
    }
}

pub async fn read_frame(rd: &mut (impl AsyncRead + Unpin)) -> io::Result<Frame> {
    let len = rd.read_u32().await? as usize;
    if !(HEADER..=MAX_FRAME).contains(&len) {
        return Err(invalid("invalid length"));
    }
    let mut body = vec![0; len];
    rd.read_exact(&mut body).await?;
    Frame::decode(&body)
}

pub async fn write_frame(wr: &mut (impl AsyncWrite + Unpin), frame: &Frame) -> io::Result<()> {
    wr.write_all(&frame.encode()?).await?;
    wr.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn known_vector() {
        let bytes = Frame::new(REQUEST, 258, 3, [0, 255]).encode().unwrap();
        assert_eq!(bytes, [0, 0, 0, 10, 1, 1, 1, 2, 0, 0, 0, 3, 0, 255]);
        assert_eq!(Frame::decode(&bytes[4..]).unwrap().payload, [0, 255]);
    }
    #[tokio::test]
    async fn short_and_concatenated_frames() {
        let (mut tx, mut rx) = tokio::io::duplex(128);
        let frame = Frame::new(REQUEST, 10, 2, [1, 9]);
        let bytes = frame.encode().unwrap();
        let first = bytes.clone();
        let write = tokio::spawn(async move {
            tx.write_all(&first[..3]).await.unwrap();
            tokio::task::yield_now().await;
            tx.write_all(&[&first[3..], &first].concat()).await.unwrap()
        });
        assert_eq!(read_frame(&mut rx).await.unwrap(), frame);
        assert_eq!(read_frame(&mut rx).await.unwrap(), frame);
        write.await.unwrap();
    }
    #[tokio::test]
    async fn reject_oversize_prefix_without_body() {
        let (mut tx, mut rx) = tokio::io::duplex(16);
        tx.write_u32((MAX_FRAME + 1) as u32).await.unwrap();
        assert_eq!(
            read_frame(&mut rx).await.unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
    #[test]
    fn invalid_kind_id_and_version() {
        assert!(Frame::new(PUSH, 7, 1, []).encode().is_err());
        assert!(Frame::new(REQUEST, 7, 0, []).encode().is_err());
        assert!(Frame::decode(&[2, 1, 0, 0, 0, 0, 0, 1]).is_err());
    }
}
