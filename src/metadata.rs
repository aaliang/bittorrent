use anyhow::{Context, Result, ensure};
use bencode::Bencode;
use sha1::{Digest, Sha1};

#[derive(Debug)]
pub struct Metadata {
    pub announce: String,
    pub name: String,
    pub info_hash: [u8; 20],
    pub length: u64,
    pub multi_file: bool,
    pub piece_length: u32,
    pub hashes: Vec<[u8; 20]>,
}

impl Metadata {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let root = bencode::decode(bytes)?;
        let info = root.field("info")?;
        let files = info.get("files");
        let length = if let Some(files) = files {
            ensure!(info.get("length").is_none(), "ambiguous file mode");
            let Bencode::List(list) = &files.kind else {
                anyhow::bail!("expected file list")
            };
            let mut total = 0u64;
            for file in list {
                total = total
                    .checked_add(file.field("length")?.unsigned()?)
                    .context("torrent length overflow")?;
            }
            total
        } else {
            info.field("length")?.unsigned()?
        };
        let piece_length = info.field("piece length")?.unsigned()?;
        ensure!(
            (1..=64 * 1024 * 1024).contains(&piece_length),
            "unsupported piece length"
        );
        let (pieces, trailing) = info.field("pieces")?.bytes()?.as_chunks::<20>();
        ensure!(
            trailing.is_empty() && pieces.len() as u64 == length.div_ceil(piece_length),
            "wrong piece hash count"
        );
        Ok(Self {
            announce: std::str::from_utf8(root.field("announce")?.bytes()?)?.into(),
            name: std::str::from_utf8(info.field("name")?.bytes()?)?.into(),
            info_hash: Sha1::digest(info.raw).into(),
            length,
            multi_file: files.is_some(),
            piece_length: piece_length as u32,
            hashes: pieces.to_vec(),
        })
    }
}
