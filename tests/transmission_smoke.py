"""Download a private, loopback-only torrent from a real Transmission seed."""

import argparse
import json
import os
import random
import socket
import struct
import subprocess
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import parse_qs, urlsplit


def smoke(binary, work):
    seed, watch, config = (work / name for name in ("seed", "watch", "config"))
    for path in (seed, watch, config):
        path.mkdir()
    payload = random.Random(0).randbytes(512 * 1024 + 13)
    (seed / "fixture.bin").write_bytes(payload)

    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        peer_port = sock.getsockname()[1]
    endpoint = socket.inet_aton("127.0.0.1") + struct.pack("!H", peer_port)
    ready = threading.Event()
    served = threading.Event()
    seed_hash = None

    class Tracker(BaseHTTPRequestHandler):
        def do_GET(self):
            nonlocal seed_hash
            uri = urlsplit(self.path)
            args = parse_qs(uri.query, encoding="latin-1")
            info_hash = args.get("info_hash", [""])[0]
            if uri.path != "/announce" or len(info_hash) != 20:
                self.send_error(400)
                return
            peers = b""
            if args.get("port") == [str(peer_port)] and args.get("left") == ["0"]:
                if args.get("event") != ["stopped"]:
                    seed_hash = info_hash
                    ready.set()
            elif info_hash == seed_hash:
                peers = endpoint
                served.set()
            body = b"d8:intervali1800e5:peers" + str(len(peers)).encode() + b":" + peers + b"e"
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    with HTTPServer(("127.0.0.1", 0), Tracker) as tracker:
        torrent = work / "fixture.torrent"
        announce = f"http://127.0.0.1:{tracker.server_port}/announce"
        subprocess.run(
            ["transmission-create", "-p", "-t", announce, "-s", "32", "-o",
             torrent, seed / "fixture.bin"],
            check=True, timeout=15,
        )
        (watch / torrent.name).write_bytes(torrent.read_bytes())
        (config / "settings.json").write_text(json.dumps({
            "rpc-enabled": False,
            "pex-enabled": False,
        }))
        thread = threading.Thread(target=tracker.serve_forever, daemon=True)
        thread.start()
        env = {**os.environ, "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1"}
        try:
            log_path = work / "transmission.log"
            with log_path.open("w") as log, subprocess.Popen(
                ["transmission-daemon", "-f", "-g", config, "-w", seed, "-c", watch,
                 "-O", "-Y", "-M", "-i", "127.0.0.1", "-I", "::1", "-P", str(peer_port)],
                stdout=log, stderr=subprocess.STDOUT, env=env,
            ) as daemon:
                try:
                    if not ready.wait(timeout=30):
                        raise RuntimeError("Transmission did not announce a complete seed")
                    output = work / "download.bin"
                    subprocess.run([binary, torrent, output], check=True, timeout=30, env=env)
                    if not served.is_set():
                        raise RuntimeError("tracker did not return the Transmission seed")
                    if output.read_bytes() != payload:
                        raise RuntimeError("download differs from seeded file")
                    print(f"Verified {len(payload)} bytes from Transmission")
                except Exception:
                    print(log_path.read_text(), flush=True)
                    raise
                finally:
                    if daemon.poll() is None:
                        daemon.terminate()
                        try:
                            daemon.wait(timeout=10)
                        except subprocess.TimeoutExpired:
                            daemon.kill()
        finally:
            tracker.shutdown()
            thread.join()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="path to the built bittorrent binary")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="bt-transmission-") as work:
        smoke(args.binary.resolve(strict=True), Path(work))
