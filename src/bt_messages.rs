use anyhow::{Result, bail, ensure};
use bytes::{Buf, BufMut, Bytes, BytesMut};

pub const BLOCK: u32 = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub index: u32,
    pub begin: u32,
    pub length: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    KeepAlive,
    Choke,
    Unchoke,
    Interested,
    NotInterested,
    Have(u32),
    Bitfield(Bytes),
    Request(Request),
    Piece {
        index: u32,
        begin: u32,
        block: Bytes,
    },
    Cancel(Request),
    Port(u16),
}

impl Message {
    /// Decode one payload after the length prefix has been removed.
    pub fn decode(mut data: Bytes) -> Result<Self> {
        if data.is_empty() {
            return Ok(Self::KeepAlive);
        }
        let tag = data.get_u8();
        Ok(match (tag, data.len()) {
            (0, 0) => Self::Choke,
            (1, 0) => Self::Unchoke,
            (2, 0) => Self::Interested,
            (3, 0) => Self::NotInterested,
            (4, 4) => Self::Have(data.get_u32()),
            (5, _) => Self::Bitfield(data),
            (6 | 8, 12) => {
                let req = Request {
                    index: data.get_u32(),
                    begin: data.get_u32(),
                    length: data.get_u32(),
                };
                if tag == 6 {
                    Self::Request(req)
                } else {
                    Self::Cancel(req)
                }
            }
            (7, n) if n > 8 => {
                ensure!(n <= 8 + BLOCK as usize, "oversized block");
                Self::Piece {
                    index: data.get_u32(),
                    begin: data.get_u32(),
                    block: data,
                }
            }
            (9, 2) => Self::Port(data.get_u16()),
            _ => bail!("invalid message {tag}"),
        })
    }
    pub fn encode(&self) -> Bytes {
        let mut out = BytesMut::new();
        out.put_u32(0);
        match self {
            Self::KeepAlive => {}
            Self::Choke => out.put_u8(0),
            Self::Unchoke => out.put_u8(1),
            Self::Interested => out.put_u8(2),
            Self::NotInterested => out.put_u8(3),
            Self::Have(i) => {
                out.put_u8(4);
                out.put_u32(*i);
            }
            Self::Bitfield(bits) => {
                out.put_u8(5);
                out.extend_from_slice(bits);
            }
            Self::Request(r) | Self::Cancel(r) => {
                out.put_u8(if matches!(self, Self::Request(_)) {
                    6
                } else {
                    8
                });
                out.put_u32(r.index);
                out.put_u32(r.begin);
                out.put_u32(r.length);
            }
            Self::Piece {
                index,
                begin,
                block,
            } => {
                out.put_u8(7);
                out.put_u32(*index);
                out.put_u32(*begin);
                out.extend_from_slice(block);
            }
            Self::Port(p) => {
                out.put_u8(9);
                out.put_u16(*p);
            }
        }
        let len = (out.len() - 4) as u32;
        out[..4].copy_from_slice(&len.to_be_bytes());
        out.freeze()
    }
}

#[test]
fn wire_examples() {
    for (msg, expected) in [
        (Message::Have(400), vec![0, 0, 0, 5, 4, 0, 0, 1, 144]),
        (
            Message::Request(Request {
                index: 3,
                begin: 257,
                length: 1799,
            }),
            vec![0, 0, 0, 13, 6, 0, 0, 0, 3, 0, 0, 1, 1, 0, 0, 7, 7],
        ),
    ] {
        assert_eq!(msg.encode(), expected);
        assert_eq!(Message::decode(msg.encode().slice(4..)).unwrap(), msg);
    }
    assert!(Message::decode(Bytes::from_static(&[7, 0])).is_err());
}
