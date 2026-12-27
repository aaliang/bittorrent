use anyhow::{Result, ensure};
use bittorrent::{download, metadata::Metadata};
use std::{env, path::Path};

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().collect();
    ensure!(
        matches!(args.len(), 2 | 3),
        "usage: bittorrent TORRENT [OUTPUT]"
    );
    let meta = Metadata::parse(&tokio::fs::read(&args[1]).await?)?;
    println!(
        "{}: {} bytes, {} pieces",
        meta.name,
        meta.length,
        meta.hashes.len()
    );
    if let Some(path) = args.get(2) {
        download(&meta, Path::new(path)).await?;
    }
    Ok(())
}
