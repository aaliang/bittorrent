use crate::metadata::Metadata;
use anyhow::{Result, bail, ensure};
use percent_encoding::{NON_ALPHANUMERIC, percent_encode};
use std::{net::SocketAddrV4, time::Duration};

pub async fn announce(meta: &Metadata, id: &[u8; 20]) -> Result<Vec<SocketAddrV4>> {
    let mut url = reqwest::Url::parse(&meta.announce)?;
    let hash = percent_encode(&meta.info_hash, NON_ALPHANUMERIC);
    let id = percent_encode(id, NON_ALPHANUMERIC);
    let query = format!(
        "info_hash={hash}&peer_id={id}&port=6887&uploaded=0&downloaded=0&left={}&compact=1&event=started&numwant=50",
        meta.length
    );
    let query = match url.query() {
        Some(q) => format!("{q}&{query}"),
        None => query,
    };
    url.set_query(Some(&query));
    let mut response = reqwest::Client::new()
        .get(url)
        .timeout(Duration::from_secs(20))
        .send()
        .await?
        .error_for_status()?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            body.len() + chunk.len() <= 1024 * 1024,
            "tracker response too large"
        );
        body.extend_from_slice(&chunk);
    }
    let root = bencode::decode(&body)?;
    if let Some(reason) = root.get("failure reason") {
        bail!("tracker: {}", String::from_utf8_lossy(reason.bytes()?));
    }
    let peers = root.field("peers")?.bytes()?;
    ensure!(peers.len() % 6 == 0, "incomplete compact peer");
    let mut addresses = Vec::new();
    for p in peers.as_chunks::<6>().0 {
        let addr = SocketAddrV4::new(
            [p[0], p[1], p[2], p[3]].into(),
            u16::from_be_bytes([p[4], p[5]]),
        );
        if !addresses.contains(&addr) {
            addresses.push(addr);
        }
        if addresses.len() == 50 {
            break;
        }
    }
    ensure!(!addresses.is_empty(), "no peers returned");
    Ok(addresses)
}
