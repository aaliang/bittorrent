use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

#[derive(Debug, PartialEq)]
pub struct Value<'a> {
    pub raw: &'a [u8],
    pub kind: Bencode<'a>,
}

#[derive(Debug, PartialEq)]
pub enum Bencode<'a> {
    Int(i64),
    ByteString(&'a [u8]),
    List(Vec<Value<'a>>),
    Dict(BTreeMap<&'a [u8], Value<'a>>),
}

impl Bencode<'_> {
    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Int(n) => out.extend_from_slice(format!("i{n}e").as_bytes()),
            Self::ByteString(bytes) => {
                out.extend_from_slice(bytes.len().to_string().as_bytes());
                out.push(b':');
                out.extend_from_slice(bytes);
            }
            Self::List(items) => {
                out.push(b'l');
                for item in items {
                    item.kind.encode(out);
                }
                out.push(b'e');
            }
            Self::Dict(map) => {
                out.push(b'd');
                for (key, value) in map {
                    Self::ByteString(key).encode(out);
                    value.kind.encode(out);
                }
                out.push(b'e');
            }
        }
    }
}

impl<'a> Value<'a> {
    pub fn get(&self, key: &str) -> Option<&Self> {
        if let Bencode::Dict(map) = &self.kind {
            map.get(key.as_bytes())
        } else {
            None
        }
    }
    pub fn field(&self, key: &str) -> Result<&Self> {
        self.get(key).with_context(|| format!("missing {key}"))
    }
    pub fn bytes(&self) -> Result<&'a [u8]> {
        match self.kind {
            Bencode::ByteString(s) => Ok(s),
            _ => bail!("expected bytes"),
        }
    }
    pub fn unsigned(&self) -> Result<u64> {
        match self.kind {
            Bencode::Int(n) => Ok(n.try_into()?),
            _ => bail!("expected integer"),
        }
    }
}

pub fn decode(mut input: &[u8]) -> Result<Value<'_>> {
    let value = parse(&mut input, 0)?;
    ensure!(input.is_empty(), "trailing bencode");
    Ok(value)
}

fn number(input: &mut &[u8], delimiter: u8) -> Result<i64> {
    let end = input
        .iter()
        .position(|&c| c == delimiter)
        .context("unterminated number")?;
    let text = std::str::from_utf8(&input[..end])?;
    let n: i64 = text.parse()?;
    ensure!(text == n.to_string(), "noncanonical number");
    *input = &input[end + 1..];
    Ok(n)
}

fn string<'a>(input: &mut &'a [u8]) -> Result<&'a [u8]> {
    let len = usize::try_from(number(input, b':')?)?;
    let (bytes, rest) = input.split_at_checked(len).context("short string")?;
    *input = rest;
    Ok(bytes)
}

fn parse<'a>(input: &mut &'a [u8], depth: usize) -> Result<Value<'a>> {
    ensure!(depth < 64, "bencode nested too deeply");
    let start = *input;
    let tag = *start.first().context("unexpected end of bencode")?;
    let kind = match tag {
        b'i' => {
            *input = &start[1..];
            Bencode::Int(number(input, b'e')?)
        }
        b'l' => {
            *input = &start[1..];
            let mut list = Vec::new();
            while input.first() != Some(&b'e') {
                list.push(parse(input, depth + 1)?);
            }
            *input = &input[1..];
            Bencode::List(list)
        }
        b'd' => {
            *input = &start[1..];
            let mut map = BTreeMap::new();
            while input.first() != Some(&b'e') {
                let key = string(input)?;
                ensure!(
                    map.insert(key, parse(input, depth + 1)?).is_none(),
                    "duplicate key"
                );
            }
            *input = &input[1..];
            Bencode::Dict(map)
        }
        b'0'..=b'9' => Bencode::ByteString(string(input)?),
        _ => bail!("invalid bencode tag"),
    };
    Ok(Value {
        raw: &start[..start.len() - input.len()],
        kind,
    })
}

#[test]
fn binary_and_nested() {
    let root = decode(b"d1:ali-2e2:\xff\x00ee").unwrap();
    let mut encoded = Vec::new();
    root.kind.encode(&mut encoded);
    assert_eq!(encoded, root.raw);
    let list = root.field("a").unwrap();
    assert_eq!(list.raw, b"li-2e2:\xff\x00e");
    let Bencode::List(items) = &list.kind else {
        panic!()
    };
    assert_eq!(items[0].kind, Bencode::Int(-2));
    assert_eq!(items[1].bytes().unwrap(), b"\xff\x00");
}

#[test]
fn invalid() {
    for s in ["i-0e", "i01e", "2:a", "le0:", "d1:ai1e1:ai2ee", "li1e"] {
        assert!(decode(s.as_bytes()).is_err());
    }
}
