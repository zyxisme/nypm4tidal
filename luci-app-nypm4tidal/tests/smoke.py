"""Offline integration check for the standalone daemon. No real MPD or account."""
import json
import os
import secrets
import socket
import subprocess
import tempfile
import threading
import time
from contextlib import ExitStack
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from socketserver import StreamRequestHandler, ThreadingTCPServer
from urllib.parse import urlsplit


HOST = socket.gethostbyname("localhost")
BINARY = Path(__file__).resolve().parents[1] / "proxy/target/debug/nypm4tidal-luci-proxy"


def address(pair):
    return "{}:{}".format(*pair)


def request(pair, path, method="GET", data=None, headers=None):
    connection = HTTPConnection(*pair, timeout=5)
    try:
        body = json.dumps(data) if data is not None else None
        connection.request(method, path, body, headers or {})
        response = connection.getresponse()
        return response.status, response.headers, response.read()
    finally:
        connection.close()


class Music(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        if urlsplit(self.path).path == "/prefix/api/playback":
            payload = json.dumps({"kind": self.server.kind, "url": self.server.path}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
        elif self.path == "/prefix" + self.server.path:
            payload = self.server.audio
            if self.headers.get("Range") == "bytes=1-":
                self.send_response(206)
                self.send_header("Content-Range", f"bytes 1-{len(payload)-1}/{len(payload)}")
                payload = payload[1:]
            else:
                self.send_response(200)
            self.send_header("Content-Type", "audio/flac")
        else:
            self.send_error(404)
            return
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


class Mpd(StreamRequestHandler):
    def handle(self):
        self.wfile.write(b"OK MPD\n")
        for line in self.rfile:
            command, _, value = line.decode().strip().partition(" ")
            self.server.commands.append(command)
            if command == "add":
                self.server.source = value.strip(chr(34))
            if command == "status":
                self.wfile.write(b"state: play\ntime: 1:3\nelapsed: 1.5\nduration: 3\n")
            if command == "play" and self.server.reject:
                self.wfile.write(b"ACK\n")
            else:
                self.wfile.write(b"OK\n")


def check():
    with ExitStack() as stack:
        def serve(cls, handler):
            server = stack.enter_context(cls((HOST, 0), handler))
            threading.Thread(target=server.serve_forever, daemon=True).start()
            stack.callback(server.shutdown)
            return server

        upstream = serve(ThreadingHTTPServer, Music)
        upstream.kind = "file"
        upstream.path = "/api/media?url=" + secrets.token_hex() + "%2B%2F%3D"
        upstream.audio = secrets.token_bytes(64)
        mpd = serve(ThreadingTCPServer, Mpd)
        mpd.commands = []
        mpd.reject = False
        directory = stack.enter_context(tempfile.TemporaryDirectory())
        config = Path(directory) / "config.json"
        key = secrets.token_hex()
        with socket.socket() as sock:
            sock.bind((HOST, 0))
            listen = sock.getsockname()
        env = dict(PATH=os.environ["PATH"], NYPM_PROXY_LISTEN=address(listen),
                   NYPM_PROXY_PUBLIC_URL="", NYPM_PROXY_CONFIG=str(config),
                   NYPM_PROXY_MPD_ADDRESS=address(mpd.server_address), NYPM_PROXY_TOKEN=key)
        process = subprocess.Popen([BINARY], env=env, stdout=subprocess.DEVNULL,
                                   stderr=subprocess.DEVNULL)
        stack.callback(process.wait, timeout=5)
        stack.callback(process.terminate)
        for _ in range(100):
            if process.poll() is not None:
                raise RuntimeError()
            try:
                if request(listen, "/api/health")[0] == 200:
                    break
            except OSError:
                time.sleep(0.05)
        else:
            raise TimeoutError()

        def api(path, data=None, expected=200):
            status, _, body = request(listen, "/api/" + path, "POST" if data else "GET",
                                      data, {"Content-Type": "application/json",
                                             "X-Nypm4tidal-Token": key})
            assert status == expected and key.encode() not in body
            return json.loads(body)

        assert request(listen, "/api/config")[0] == 401
        assert request(listen, "/api/status")[0] == 401
        status, headers, _ = request(listen, "/api/play", "OPTIONS")
        assert status == 204
        assert "x-nypm4tidal-token" in headers["Access-Control-Allow-Headers"].lower()
        assert not api("config")["configured"]
        api("connect", {"serverUrl": ""}, 400)
        server = "http://" + address(upstream.server_address) + "/prefix/"
        api("connect", {"serverUrl": server + "?"}, 400)
        api("connect", {"serverUrl": server})
        assert api("config")["configured"] and key not in config.read_text()
        play = {"trackId": secrets.randbelow(1000) + 1}
        assert api("play", play) == {"playing": True}
        assert mpd.commands == ["clear", "add", "play"]
        stream = urlsplit(mpd.source)
        assert stream.netloc == address(listen) and not stream.query
        assert request(listen, stream.path)[2] == upstream.audio
        code, headers, data = request(listen, stream.path, headers={"Range": "bytes=1-"})
        assert code == 206 and headers["Content-Range"] and data == upstream.audio[1:]
        assert api("status")["mpd"]["elapsed"] == 1.5
        for action in ("pause", "play", "seek", "volume", "stop"):
            assert api("control", {"action": action, "value": 0.5})["ok"]
        assert mpd.commands[-5:] == ["pause", "play", "seekcur", "setvol", "stop"]
        assert request(listen, stream.path)[0] == 404
        assert api("status")["currentTrack"] is None
        upstream.kind = "dash"
        api("play", play, 502)
        upstream.kind = "file"
        mpd.reject = True
        api("play", play, 502)
        assert api("status")["currentTrack"] is None
        assert request(listen, urlsplit(mpd.source).path)[0] == 404
        assert not api("disconnect", {"unused": False})["connected"]
        assert not api("config")["configured"]


if __name__ == "__main__":
    try:
        check()
    except Exception as error:
        import traceback
        print("代理检查失败", type(error).__name__, traceback.extract_tb(error.__traceback__)[-1].lineno)
        raise SystemExit(1)
    print("代理检查通过")
