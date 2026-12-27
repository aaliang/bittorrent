use bittorrent::{download, metadata::Metadata};
use sha1::{Digest, Sha1};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{Duration, timeout},
};

#[test]
fn ubuntu_fixture() {
    let meta = Metadata::parse(include_bytes!(
        "../Ubuntu 15.04 Desktop %2864-bit%29.torrent"
    ))
    .unwrap();
    assert_eq!(meta.length, 1_150_844_928);
    assert_eq!(meta.hashes.len(), 2196);
}

async fn request(socket: &mut TcpStream, index: u32, offset: u32, len: u32) {
    assert_eq!(socket.read_u32().await.unwrap(), 13);
    assert_eq!(socket.read_u8().await.unwrap(), 6);
    for n in [index, offset, len] {
        assert_eq!(socket.read_u32().await.unwrap(), n);
    }
}

async fn send_block(socket: &mut TcpStream, index: u32, offset: u32, data: &[u8]) {
    socket.write_u32(data.len() as u32 + 9).await.unwrap();
    socket.write_u8(7).await.unwrap();
    socket.write_u32(index).await.unwrap();
    socket.write_u32(offset).await.unwrap();
    socket.write_all(data).await.unwrap();
}

#[tokio::test]
async fn local_download() {
    timeout(Duration::from_secs(10), async {
        let tracker = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/announce?token=test",
            tracker.local_addr().unwrap()
        );
        let first = vec![42; 16387];
        let mut info = b"d4:name4:test6:lengthi16390e12:piece lengthi16387e6:pieces40:".to_vec();
        info.extend(Sha1::digest(&first));
        info.extend(Sha1::digest(b"end"));
        info.push(b'e');
        let mut torrent = format!("d8:announce{}:{url}4:info", url.len()).into_bytes();
        torrent.extend(&info);
        torrent.push(b'e');
        let meta = Metadata::parse(&torrent).unwrap();
        let hash: [u8; 20] = Sha1::digest(&info).into();
        assert_eq!(meta.info_hash, hash);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out");
        let server = async {
            let (mut http, _) = tracker.accept().await.unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                header.push(http.read_u8().await.unwrap());
            }
            assert!(header.starts_with(b"GET /announce?token=test&info_hash="));
            let mut body = b"d5:peers6:\x7f\x00\x00\x01".to_vec();
            body.extend(peer.local_addr().unwrap().port().to_be_bytes());
            body.push(b'e');
            http.write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes(),
            )
            .await
            .unwrap();
            http.write_all(&body).await.unwrap();
            let (mut socket, _) = peer.accept().await.unwrap();
            let mut h = [0; 68];
            socket.read_exact(&mut h).await.unwrap();
            assert_eq!(h[28..48], hash);
            h[48..].fill(1);
            socket.write_all(&h[..8]).await.unwrap();
            tokio::task::yield_now().await;
            socket.write_all(&h[8..]).await.unwrap();
            let mut interested = [0; 5];
            socket.read_exact(&mut interested).await.unwrap();
            assert_eq!(interested, [0, 0, 0, 1, 2]);
            socket
                .write_all(&[0, 0, 0, 2, 5, 0xc0, 0, 0, 0, 1, 1])
                .await
                .unwrap();
            request(&mut socket, 0, 0, 16384).await;
            request(&mut socket, 0, 16384, 3).await;
            send_block(&mut socket, 0, 16384, &first[16384..]).await;
            send_block(&mut socket, 0, 0, &first[..16384]).await;
            request(&mut socket, 1, 0, 3).await;
            send_block(&mut socket, 1, 0, b"bad").await;
            request(&mut socket, 1, 0, 3).await;
            send_block(&mut socket, 1, 0, b"end").await;
        };
        let ((), result) = tokio::join!(server, download(&meta, &path));
        result.unwrap();
        assert!(download(&meta, &path).await.is_err());
        assert_eq!(
            tokio::fs::read(path).await.unwrap(),
            [first.as_slice(), b"end"].concat()
        );
    })
    .await
    .unwrap();
}
