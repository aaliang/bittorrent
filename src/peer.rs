use crate::bt_messages::{BLOCK, Message, Request};
use anyhow::{Context, Result, ensure};
use futures_util::StreamExt;
use std::{net::SocketAddrV4, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::mpsc,
    time::timeout,
};
use tokio_util::codec::LengthDelimitedCodec;

pub type Event = (usize, Result<Message>);

async fn connect(addr: SocketAddrV4, hash: [u8; 20], id: [u8; 20]) -> Result<TcpStream> {
    let mut socket = TcpStream::connect(addr).await?;
    let mut handshake = [0u8; 68];
    handshake[..20].copy_from_slice(b"\x13BitTorrent protocol");
    handshake[28..48].copy_from_slice(&hash);
    handshake[48..].copy_from_slice(&id);
    socket.write_all(&handshake).await?;
    socket.read_exact(&mut handshake).await?;
    ensure!(
        &handshake[..20] == b"\x13BitTorrent protocol"
            && handshake[28..48] == hash
            && handshake[48..] != id,
        "invalid handshake"
    );
    socket.write_all(&Message::Interested.encode()).await?;
    Ok(socket)
}

pub async fn run(
    key: usize,
    addr: SocketAddrV4,
    hash: [u8; 20],
    id: [u8; 20],
    bitfield_len: usize,
    mut requests: mpsc::Receiver<Request>,
    events: &mpsc::Sender<Event>,
) -> Result<()> {
    let mut socket = timeout(Duration::from_secs(10), connect(addr, hash, id)).await??;
    let (rx, mut tx) = socket.split();
    let mut frames = LengthDelimitedCodec::builder()
        .max_frame_length((BLOCK as usize + 9).max(bitfield_len + 1))
        .new_read(rx);
    let mut keepalive = tokio::time::interval(Duration::from_secs(90));
    keepalive.tick().await;
    loop {
        let outgoing = tokio::select! {
            frame = frames.next() => {
                let data = frame.context("peer disconnected")??;
                let msg = Message::decode(data.freeze())?;
                events.send((key, Ok(msg))).await?;
                continue;
            }
            req = requests.recv() => Message::Request(req.context("session closed")?),
            _ = keepalive.tick() => Message::KeepAlive,
        };
        timeout(Duration::from_secs(10), tx.write_all(&outgoing.encode())).await??;
    }
}
