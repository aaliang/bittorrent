# bittorrent

A from-scratch BitTorrent v1 downloader in Rust 2024 and Tokio. The [original Rust 1.3 prototype](https://github.com/aaliang/bittorrent/tree/736b31f) and its [thread diagram](components.JPG) date to 2015.

## Run

Use current stable Rust. One argument inspects metadata locally. A second argument starts a download to a **new** file you name:

```sh
cargo run -- Ubuntu*.torrent
cargo run --release -- example.torrent ./example.iso.part
```

The client never derives a destination from the torrent name or overwrites an existing file. A successful exit means all pieces passed SHA-1 verification and the file was flushed. On interruption or failure the output may contain only a verified prefix. Move or remove it before retrying; resume is not implemented.

## Design

- The standalone `src/bencode` crate decodes borrowed byte slices. Metadata hashes the original `info` bytes, not a reconstruction.
- A session owns availability, outstanding requests and the current piece. Each Tokio peer task owns one TCP connection. Bounded channels carry commands and events instead of sharing sockets or mutable state behind locks.
- The session requests one piece at a time with up to eight 16 KiB blocks outstanding per eligible peer. It accepts out-of-order blocks, reassigns work on choke or disconnect and drops peers with overdue requests. Verification runs on the blocking pool; only verified pieces are written, in order.

## Scope

Single-file downloads, one HTTP(S) tracker announce, compact IPv4 responses and outbound TCP. Up to 50 peers, 64 MiB maximum piece size. Multi-file torrents can be inspected but not downloaded. No seeding, incoming connections, tracker refresh, UDP, magnets, DHT or PEX yet. A stalled swarm can fail the download.

## Check

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
```

Tests use the historical Ubuntu metadata fixture and a loopback tracker and peer; no public swarm is required.

### Smoke test with Transmission

If you have Rust, Python 3.9+, `transmission-daemon` and `transmission-create` on your `PATH`:

```sh
cargo build --locked
python3 tests/transmission_smoke.py ./target/debug/bittorrent
```

Or run from the repo root with Docker, without installing Rust or Transmission on the host:

```sh
docker run --rm -v "$PWD:/app:ro" -w /app -e CARGO_TARGET_DIR=/tmp/target rust:slim \
  sh -ec 'apt-get update; apt-get install -y --no-install-recommends python3 transmission-daemon transmission-cli; cargo build --locked; python3 tests/transmission_smoke.py /tmp/target/debug/bittorrent'
```

The script generates a private torrent, waits for Transmission to announce to a loopback tracker, downloads with our CLI, and compares the two files byte-for-byte. Look for `Verified 524301 bytes from Transmission`. The script stops its daemon and removes its temporary files when it exits.
