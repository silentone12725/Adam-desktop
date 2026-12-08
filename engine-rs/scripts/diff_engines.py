#!/usr/bin/env python3
"""Differential harness: starts the Go engine and the Rust engine side by side, each in its own disjoint profile, sends the
same raw HTTP/1.1 bytes to both over TLS and compares what comes back.

    python3 -I scripts/diff_engines.py --go PATH --rust PATH [--only SUBSTRING] [--update-exceptions]

Volatile values (the Date header, each engine's own port) are normalised first; every other difference is a failure unless it
is listed in contract/parser-exceptions.json with a reason.
"""
import argparse, json, os, re, shutil, socket, ssl, subprocess, sys, tempfile, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
EXC = os.path.join(ROOT, "contract", "parser-exceptions.json")


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


class Engine:
    def __init__(self, name, binary, base, extra_env=None):
        self.name, self.binary = name, binary
        self.port = free_port()
        self.root = os.path.join(base, name)
        for d in ("home", "cfg", "cache", "data", "tmp", "work", "certs"):
            os.makedirs(os.path.join(self.root, d), exist_ok=True)
        r = self.root
        env = {
            "PATH": os.environ.get("PATH", ""),
            "HOME": f"{r}/home", "XDG_CONFIG_HOME": f"{r}/cfg", "XDG_CACHE_HOME": f"{r}/cache",
            "XDG_DATA_HOME": f"{r}/data", "TMPDIR": f"{r}/tmp", "ADAM_LOOPBACK_CERT_DIR": f"{r}/certs",
            "ADAM_EXIT_ON_STDIN_EOF": "1", "ADAM_EXPORT_ROOTS": f"{r}/home",
        }
        env.update(extra_env or {})
        self.proc = subprocess.Popen([binary, "--api", str(self.port)], cwd=f"{r}/work", env=env,
                                     stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=open(f"{r}/log", "wb"))
        deadline = time.time() + 20
        while time.time() < deadline:
            try:
                socket.create_connection(("127.0.0.1", self.port), 0.2).close()
                return
            except OSError:
                time.sleep(0.1)
        raise RuntimeError(f"{name} did not start; see {r}/log")

    def stop(self):
        try:
            self.proc.stdin.close()
            self.proc.wait(15)
        except Exception:
            self.proc.kill()


def tls_ctx():
    c = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    c.check_hostname = False
    c.verify_mode = ssl.CERT_NONE
    c.set_alpn_protocols(["http/1.1"])
    return c


def exchange(port, raw, wait=1.5, chunks=None):
    """Sends `raw` (or each of `chunks`, with a pause) and reads until the server closes or goes quiet."""
    s = socket.create_connection(("127.0.0.1", port), 5)
    t = tls_ctx().wrap_socket(s, server_hostname="localhost")
    t.settimeout(wait)
    try:
        for c in (chunks or [raw]):
            t.sendall(c)
            if chunks:
                time.sleep(0.05)
    except OSError:
        pass
    out, closed = b"", False
    end = time.time() + wait + 2
    while time.time() < end:
        try:
            d = t.recv(65536)
        except socket.timeout:
            break
        except (ssl.SSLError, OSError):
            closed = True
            break
        if not d:
            closed = True
            break
        out += d
    try:
        t.close()
    except OSError:
        pass
    return out, closed


def parse_responses(raw, port):
    """Splits what came back into responses (status, sorted lower-case headers without Date, body)."""
    out, rest = [], raw
    while rest:
        head, sep, after = rest.partition(b"\r\n\r\n")
        if not sep:
            out.append({"partial": rest.decode("latin1").replace(str(port), "<port>")})
            break
        lines = head.split(b"\r\n")
        status = lines[0].decode("latin1")
        hdrs = []
        for l in lines[1:]:
            k, _, v = l.decode("latin1").partition(":")
            k, v = k.strip().lower(), v.strip()
            # `Vary: Origin` is sent by the Rust engine only, on purpose (contract/README.md).
            if k != "date" and not (k == "vary" and v.lower() == "origin"):
                hdrs.append((k, v.replace(str(port), "<port>")))
        hd = dict(hdrs)
        code = status.split(" ")[1] if " " in status else ""
        if code.startswith("1"):
            body, rest = b"", after
        elif "content-length" in hd:
            n = int(hd["content-length"])
            body, rest = after[:n], after[n:]
        elif hd.get("transfer-encoding", "").lower() == "chunked":
            body, rest = b"", after
            while True:
                line, _, rest = rest.partition(b"\r\n")
                n = int(line.split(b";")[0] or b"0", 16)
                if n == 0:
                    rest = rest.partition(b"\r\n")[2]
                    break
                body, rest = body + rest[:n], rest[n + 2:]
        elif hd.get("connection", "") == "close" or status.startswith("HTTP/1.0"):
            body, rest = after, b""
        else:
            body, rest = after, b""
        out.append({"status": status, "headers": sorted(hdrs), "body": body.decode("latin1").replace(str(port), "<port>")})
    return out


def normalise(raw, closed, port):
    return {"responses": parse_responses(raw, port), "closed": closed}


def case_list():
    H = "Host: 127.0.0.1:{port}\r\n"
    g = lambda path, extra="", host=H: f"GET {path} HTTP/1.1\r\n{host}{extra}\r\n".encode()
    cases = {}
    # Host rule
    for h in ["127.0.0.1", "localhost", "[::1]", "127.0.0.1:1", "evil.test", "127.0.0.1.evil.test", "localhost.evil.test:5", "127.0.0.2", "LOCALHOST", "[::2]"]:
        cases[f"host {h}"] = f"GET /api/v1/status HTTP/1.1\r\nHost: {h}\r\n\r\n".encode()
    # Origin rule
    for o in ["https://music.apple.com", "http://music.apple.com", "https://music.apple.com:8443", "https://music.apple.com.evil.test",
              "https://evilmusic.apple.com", "https://music.apple.com@evil.test", "https://music.apple.com/", "https://MUSIC.APPLE.COM",
              "https://sub.music.apple.com", "null", "file://", "ftp://127.0.0.1:{port}", "http://127.0.0.1:{port}", "https://localhost:{port}",
              "http://[::1]:{port}", "http://127.0.0.1:{port}/path", "http://localhost", "https://127.0.0.1", "http://127.0.0.1:9", "https://127.0.0.1@evil.test"]:
        cases[f"origin {o}"] = g("/api/v1/status", f"Origin: {o}\r\n")
    # Preflight
    for p in ["/api/v1/status", "/api/v1/playback", "/api/v1/drm/identity/apply", "/nope", "/fonts/x"]:
        cases[f"preflight {p}"] = f"OPTIONS {p} HTTP/1.1\r\n{H}Origin: https://music.apple.com\r\nAccess-Control-Request-Method: POST\r\nAccess-Control-Request-Private-Network: true\r\n\r\n".encode()
    cases["preflight bad origin"] = f"OPTIONS /api/v1/status HTTP/1.1\r\n{H}Origin: https://evil.test\r\n\r\n".encode()
    # Router
    for p, m in [("/api/v1/status", "POST"), ("/api/v1/nope", "GET"), ("//api/v1/status", "GET"), ("/api/v1/../v1/status", "GET"),
                 ("/api/v1/export", "PATCH"), ("/api/v1/jobs/x", "GET"), ("/api/v1/status", "HEAD"), ("/fonts", "GET"), ("/fonts/", "GET")]:
        cases[f"route {m} {p}"] = f"{m} {p} HTTP/1.1\r\n{H}\r\n".encode()
    # Plain API answers
    for p in ["/api/v1/status", "/api/v1/capabilities", "/api/v1/cache/stats", "/api/v1/cache/mv", "/api/v1/library/status",
              "/api/v1/drm/status", "/api/v1/export", "/api/v1/metrics", "/api/v1/library/playlists", "/api/v1/drm/identity",
              "/api/v1/catalog/albums/.x", "/api/v1/lyrics/1?type=a/b", "/api/v1/recommendations?limit=0", "/api/v1/vlc/time"]:
        cases[f"get {p}"] = g(p)
    body = lambda b: f"Content-Length: {len(b)}\r\n\r\n{b}".encode()
    for name, path, b in [("cache config bad", "/api/v1/cache/config", "nope"), ("cache config neg", "/api/v1/cache/config", '{"persistLimitMB":-1}'),
                          ("library token ok", "/api/v1/library/token", '{"musicUserToken":"m"}'), ("library token bad", "/api/v1/library/token", "x"),
                          ("playback bad", "/api/v1/playback", "{}"), ("playback unauth", "/api/v1/playback", '{"assetId":"1"}'),
                          ("export bad", "/api/v1/export", "{}"), ("drm auth bad", "/api/v1/drm/authenticate", "{}"),
                          ("identity save", "/api/v1/drm/identity/save", "{}"), ("library sync", "/api/v1/library/sync", "")]:
        verb = "PUT" if "config" in path else "POST"
        cases[f"{verb.lower()} {name}"] = (f"{verb} {path} HTTP/1.1\r\n{H}Content-Type: application/json\r\n").encode() + body(b)
    # Parser level
    cases["head no host"] = b"GET /api/v1/status HTTP/1.1\r\n\r\n"
    cases["head http10 no host"] = b"GET /api/v1/status HTTP/1.0\r\n\r\n"
    cases["head empty host"] = b"GET /api/v1/status HTTP/1.1\r\nHost: \r\n\r\n"
    cases["head userinfo host"] = b"GET /api/v1/status HTTP/1.1\r\nHost: user@127.0.0.1\r\n\r\n"
    cases["head space host"] = b"GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1 x\r\n\r\n"
    cases["head two hosts"] = b"GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\nHost: 127.0.0.1\r\n\r\n"
    cases["head ctl in header"] = b"GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\nX-A: a\x01b\r\n\r\n"
    cases["head bad header name"] = b"GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\nBad Name: x\r\n\r\n"
    cases["head no colon"] = b"GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\nnocolon\r\n\r\n"
    cases["head bad version"] = b"GET /api/v1/status HTTP/9.9\r\nHost: 127.0.0.1\r\n\r\n"
    cases["head garbage"] = b"\x16\x03\x01garbage\r\n\r\n"
    cases["head lf only"] = b"GET /api/v1/status HTTP/1.1\nHost: 127.0.0.1\n\n"
    cases["head lowercase method"] = b"get /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
    cases["head long uri"] = b"GET /" + b"a" * 70000 + b" HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
    cases["head long header"] = b"GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\nX-A: " + b"a" * 70000 + b"\r\n\r\n"
    cases["head many headers"] = b"GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\n" + b"".join(b"X-%d: a\r\n" % i for i in range(3000)) + b"\r\n"
    cases["body cl+te"] = b"POST /api/v1/library/token HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n"
    cases["body two cl differ"] = b"POST /api/v1/library/token HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\n{}"
    cases["body neg cl"] = b"POST /api/v1/library/token HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: -1\r\n\r\n"
    cases["body non-numeric cl"] = b"POST /api/v1/library/token HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: abc\r\n\r\n"
    cases["body chunked"] = b"POST /api/v1/library/token HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\n\r\n10\r\n{\"musicUserToken\"\r\n0\r\n\r\n"
    cases["body chunked bad size"] = b"POST /api/v1/library/token HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n{}\r\n0\r\n\r\n"
    cases["body te other"] = b"POST /api/v1/library/token HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: gzip\r\n\r\n"
    cases["body expect 100"] = b"POST /api/v1/library/token HTTP/1.1\r\nHost: 127.0.0.1\r\nExpect: 100-continue\r\nContent-Length: 2\r\n\r\n{}"
    cases["pipelined"] = b"GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\nGET /api/v1/capabilities HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    cases["pipelined bad second"] = b"GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\nGET /api/v1/status HTTP/1.1\r\nHost: evil.test\r\n\r\nGET /x HTTP/1.1\r\n\r\n"
    cases["conn close"] = b"GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    cases["range on json"] = b"GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=0-3\r\n\r\n"
    return cases


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--go", required=True)
    ap.add_argument("--rust", required=True)
    ap.add_argument("--only", default="")
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--update-exceptions", action="store_true")
    ap.add_argument("--fuzz", type=int, default=0, help="also send this many mutated streams (FuzzRequestStream)")
    ap.add_argument("--seed", type=int, default=1)
    a = ap.parse_args()
    base = tempfile.mkdtemp(prefix="adam-diff-")
    exceptions = json.load(open(EXC)) if os.path.exists(EXC) else {}
    go = rs = None
    try:
        go, rs = Engine("go", a.go, base), Engine("rust", a.rust, base)
        fails, passed = [], 0
        for name, tmpl in case_list().items():
            if a.only and a.only not in name:
                continue
            res = {}
            for e in (go, rs):
                raw = tmpl.replace(b"{port}", str(e.port).encode())
                # Host headers naming the engine's own port must name each engine's own.
                raw = raw.replace(b"127.0.0.1:%d" % go.port if e is rs else b"@@", b"127.0.0.1:%d" % e.port)
                out, closed = exchange(e.port, raw)
                res[e.name] = normalise(out, closed, e.port)
            if res["go"] == res["rust"] or name in exceptions:
                passed += 1
                continue
            fails.append((name, res))
        if a.fuzz:
            import random
            rnd = random.Random(a.seed)
            seeds = [v for k, v in case_list().items() if "head long" not in k and "many" not in k]
            words = [b"\r\n", b"\n", b"\r", b" ", b":", b"Host: ", b"Content-Length: ", b"Transfer-Encoding: chunked\r\n", b"Transfer-Encoding: ",
                     b"HTTP/1.1", b"HTTP/1.0", b"\x00", b"\xff", b"0\r\n\r\n", b"Connection: close\r\n", b"Expect: 100-continue\r\n",
                     b"Content-Length: 2\r\n", b"%", b"#", b"\t", b"GET ", b"POST ", b"chunked", b"-1", b"\r\n\r\n"]
            def mutate(b):
                b = bytearray(b)
                for _ in range(rnd.randint(1, 4)):
                    op = rnd.randrange(6)
                    pos = rnd.randrange(len(b) + 1)
                    if op == 0 and b: b[pos % len(b)] = rnd.randrange(256)
                    elif op == 1 and b: del b[pos % len(b): pos % len(b) + rnd.randint(1, 8)]
                    elif op == 2: b[pos:pos] = rnd.choice(words)
                    elif op == 3: b += rnd.choice(seeds)
                    elif op == 4 and b: b[pos % len(b):pos % len(b)] = b[: rnd.randint(1, 40)]
                    else: b = b[: pos]
                return bytes(b)
            for i in range(a.fuzz):
                raw0 = mutate(rnd.choice(seeds))
                chunks = None
                if rnd.random() < 0.3:
                    k = rnd.choice([1, 2, 3, 7, 16])
                    chunks = [raw0[j:j + k] for j in range(0, len(raw0), k)]
                res = {}
                for e in (go, rs):
                    raw = raw0.replace(b"{port}", str(e.port).encode())
                    ch = [c.replace(b"{port}", str(e.port).encode()) for c in chunks] if chunks else None
                    out, closed = exchange(e.port, raw, wait=0.6, chunks=ch)
                    res[e.name] = normalise(out, closed, e.port)
                if res["go"] != res["rust"]:
                    fails.append((f"fuzz#{i} seed={a.seed} chunks={'y' if chunks else 'n'} {raw0!r}", res))
                else:
                    passed += 1
        for name, res in fails:
            print(f"DIFF  {name}")
            if res["go"]["closed"] != res["rust"]["closed"]:
                print(f"   closed: go={res['go']['closed']} rust={res['rust']['closed']}")
            gr, rr = res["go"]["responses"], res["rust"]["responses"]
            if len(gr) != len(rr):
                print(f"   responses: go={len(gr)} rust={len(rr)}")
            for n, (g, r) in enumerate(zip(gr, rr)):
                for k in sorted(set(g) | set(r)):
                    if g.get(k) != r.get(k):
                        gv, rv = g.get(k), r.get(k)
                        if k == "headers":
                            gd, rd = set(map(tuple, gv)), set(map(tuple, rv))
                            gv, rv = sorted(gd - rd), sorted(rd - gd)
                        print(f"   #{n} {k}:\n     go  : {str(gv)[:300]!r}\n     rust: {str(rv)[:300]!r}")
        print(f"{passed} equal, {len(fails)} different, {len(exceptions)} excepted")
        if a.update_exceptions:
            json.dump({n: "unreviewed" for n, _ in fails}, open(EXC, "w"), indent=2)
        sys.exit(1 if fails else 0)
    finally:
        for e in (go, rs):
            if e:
                e.stop()
        if not a.keep:
            shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
