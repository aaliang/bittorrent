use crate::{
    bt_messages::{BLOCK, Message, Request},
    metadata::Metadata,
    peer, tracker,
};
use anyhow::{Context, Result, ensure};
use sha1::{Digest, Sha1};
use std::{path::Path, time::Duration};
use tokio::{
    fs::File,
    io::AsyncWriteExt,
    sync::mpsc,
    task::{AbortHandle, JoinSet},
    time::Instant,
};

const WINDOW: usize = 8;
struct Peer {
    bits: Vec<u8>,
    choked: bool,
    requests: mpsc::Sender<Request>,
    task: AbortHandle,
}

#[derive(Clone, Copy)]
enum Block {
    Missing,
    Pending(usize, Instant),
    Received,
}

struct Piece {
    index: u32,
    data: Vec<u8>,
    blocks: Vec<Block>,
    remaining: usize,
}
impl Piece {
    fn new(index: u32, len: usize) -> Self {
        let remaining = len.div_ceil(BLOCK as usize);
        Self {
            index,
            data: vec![0; len],
            blocks: vec![Block::Missing; remaining],
            remaining,
        }
    }
    fn release(&mut self, key: usize) {
        for b in &mut self.blocks {
            if matches!(b, Block::Pending(owner,_) if *owner==key) {
                *b = Block::Missing;
            }
        }
    }
    fn schedule(&mut self, peers: &[Option<Peer>]) {
        let i = self.index as usize;
        let mut candidates = 0..self.blocks.len();
        for (key, p) in peers.iter().enumerate() {
            let Some(p) = p else { continue };
            if p.choked || p.bits[i / 8] & (128 >> (i % 8)) == 0 {
                continue;
            }
            let active = self
                .blocks
                .iter()
                .filter(|b| matches!(b,Block::Pending(owner,_) if *owner==key))
                .count();
            for _ in active..WINDOW {
                let Some(j) = candidates.find(|&j| matches!(self.blocks[j], Block::Missing)) else {
                    return;
                };
                let begin = j as u32 * BLOCK;
                let length = BLOCK.min(self.data.len() as u32 - begin);
                if p.requests
                    .try_send(Request {
                        index: self.index,
                        begin,
                        length,
                    })
                    .is_err()
                {
                    break;
                }
                self.blocks[j] = Block::Pending(key, Instant::now());
            }
        }
    }
    fn handle(&mut self, key: usize, p: &mut Peer, msg: Message, count: usize) -> Result<bool> {
        match msg {
            Message::Bitfield(bits) => {
                ensure!(bits.len() == p.bits.len(), "wrong bitfield length");
                p.bits.copy_from_slice(&bits);
            }
            Message::Have(i) => {
                let i = i as usize;
                ensure!(i < count, "invalid HAVE");
                p.bits[i / 8] |= 128 >> (i % 8);
            }
            Message::Choke => {
                p.choked = true;
                self.release(key);
            }
            Message::Unchoke => p.choked = false,
            Message::Piece {
                index,
                begin,
                block,
            } => {
                let j = (begin / BLOCK) as usize;
                if index != self.index
                    || !matches!(self.blocks.get(j),Some(Block::Pending(owner,_)) if *owner==key)
                {
                    return Ok(false);
                }
                let start = begin as usize;
                ensure!(
                    begin % BLOCK == 0
                        && block.len() == (self.data.len() - start).min(BLOCK as usize),
                    "wrong block boundaries"
                );
                self.data[start..start + block.len()].copy_from_slice(&block);
                self.blocks[j] = Block::Received;
                self.remaining -= 1;
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }
}

fn disconnect(peers: &mut [Option<Peer>], piece: &mut Piece, key: usize) {
    if let Some(p) = peers[key].take() {
        p.task.abort();
        piece.release(key);
    }
}

#[tokio::test]
async fn choke_reassigns_blocks_and_ignores_late_replies() {
    let mut tasks = JoinSet::new();
    let mut peers = Vec::new();
    let mut receivers = Vec::new();
    for _ in 0..2 {
        let (requests, rx) = mpsc::channel(WINDOW);
        receivers.push(rx);
        peers.push(Some(Peer {
            bits: vec![0; 2],
            choked: true,
            requests,
            task: tasks.spawn(std::future::pending::<()>()),
        }));
    }
    let mut piece = Piece::new(9, 3);
    for (key, peer) in peers.iter_mut().enumerate() {
        piece
            .handle(key, peer.as_mut().unwrap(), Message::Have(9), 10)
            .unwrap();
    }
    piece.schedule(&peers);
    assert!(receivers[0].try_recv().is_err());
    for peer in peers.iter_mut().flatten() {
        peer.choked = false;
    }
    piece.schedule(&peers);
    let request = receivers[0].try_recv().unwrap();
    assert!(receivers[1].try_recv().is_err());
    piece
        .handle(0, peers[0].as_mut().unwrap(), Message::Choke, 10)
        .unwrap();
    piece.schedule(&peers);
    assert_eq!(receivers[1].try_recv().unwrap(), request);
    let reply = || Message::Piece {
        index: 9,
        begin: 0,
        block: bytes::Bytes::from_static(b"abc"),
    };
    assert!(
        !piece
            .handle(0, peers[0].as_mut().unwrap(), reply(), 10)
            .unwrap()
    );
    assert!(
        piece
            .handle(1, peers[1].as_mut().unwrap(), reply(), 10)
            .unwrap()
    );
    assert_eq!(piece.remaining, 0);
}

pub async fn download(meta: &Metadata, path: &Path) -> Result<()> {
    ensure!(!meta.multi_file, "only single-file downloads are supported");
    ensure!(meta.hashes.len() <= u32::MAX as usize, "too many pieces");
    let mut file = File::create_new(path)
        .await
        .context("creating output (will not overwrite)")?;
    if meta.length == 0 {
        return Ok(());
    }
    let id = rand::random();
    let addresses = tracker::announce(meta, &id).await?;
    let mut tasks = JoinSet::new();
    let mut peers = Vec::new();
    let (events, mut rx) = mpsc::channel(128);
    let bitfield_len = meta.hashes.len().div_ceil(8);
    for (key, addr) in addresses.into_iter().enumerate() {
        let (requests, commands) = mpsc::channel(WINDOW);
        let events = events.clone();
        let hash = meta.info_hash;
        let task = tasks.spawn(async move {
            if let Err(e) = peer::run(key, addr, hash, id, bitfield_len, commands, &events).await {
                let _ = events.send((key, Err(e.context(addr.to_string())))).await;
            }
        });
        peers.push(Some(Peer {
            bits: vec![0; bitfield_len],
            choked: true,
            requests,
            task,
        }));
    }
    drop(events);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    for (i, expected) in meta.hashes.iter().enumerate() {
        let left = meta.length - i as u64 * meta.piece_length as u64;
        let len = left.min(meta.piece_length as u64) as usize;
        let mut failures = 0;
        loop {
            let mut piece = Piece::new(i as u32, len);
            let mut progress = Instant::now();
            while piece.remaining > 0 {
                ensure!(
                    peers.iter().any(Option::is_some),
                    "all peers disconnected at piece {i}"
                );
                ensure!(
                    progress.elapsed() < Duration::from_secs(60),
                    "stalled at piece {i}"
                );
                piece.schedule(&peers);
                tokio::select! {
                    event = rx.recv() => {
                        let (key, msg) = event.context("no peer tasks left")?;
                        let Some(peer) = &mut peers[key] else { continue };
                        match msg.and_then(|m| piece.handle(key, peer, m, meta.hashes.len())) {
                            Ok(true) => progress = Instant::now(),
                            Ok(false) => {},
                            Err(e) => {
                                eprintln!("peer {key}: {e:#}");
                                disconnect(&mut peers, &mut piece, key);
                            }
                        }
                    }
                    _ = tick.tick() => {
                        for j in 0..piece.blocks.len() {
                            if let Block::Pending(key, sent) = piece.blocks[j]
                                && sent.elapsed() >= Duration::from_secs(20)
                            {
                                disconnect(&mut peers, &mut piece, key);
                            }
                        }
                    }
                }
            }
            let (digest, data) = tokio::task::spawn_blocking(move || {
                let digest: [u8; 20] = Sha1::digest(&piece.data).into();
                (digest, piece.data)
            })
            .await?;
            if digest == *expected {
                file.write_all(&data).await?;
                eprintln!("verified {}/{}", i + 1, meta.hashes.len());
                break;
            }
            failures += 1;
            ensure!(failures < 3, "piece {i} failed verification three times");
        }
    }
    file.flush().await?;
    Ok(())
}
