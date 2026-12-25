#!/usr/bin/env python3
"""Differential harness: starts the Go engine and the Rust engine side by side, each in its own disjoint profile, sends the
same requests to both and compares what comes back. See contract/README.md for exactly what is covered.

    python3 -I scripts/diff_engines.py --go PATH --rust PATH [--only SUBSTRING] [--skip parser,routes,...] [--slow]

Groups (each runs on a fresh pair of engines and ends with a comparison of the two profile directories):

  parser     raw HTTP/1.1 byte streams (Host, Origin, preflight, router, malformed heads and bodies; --fuzz N adds mutated ones)
  routes     every row of contract/routes.json (sample request, preflight, own-origin and HEAD variants), then the scenarios
             of the default group in contract/scenarios.json (identity token table, library, cache, fonts)
  identity-env, api-token    the same scenario language against engines started with ADAM_DEVICE_PROFILE / ADAM_API_TOKEN

Responses are compared as: status, headers by contract/header-classes.json (an unknown header fails the run), JSON bodies
structurally after the rules of contract/volatile-fields.json (a differing field without a rule fails the run), SSE event
by event, binary bodies by hash. After a group the engines are stopped and the profile trees are compared by
contract/state-classes.json (a path with no class fails the run).
"""
import argparse, base64, concurrent.futures, datetime, email.utils, fnmatch, hashlib, json, os, re, shutil, socket, ssl
import stat, subprocess, sys, tempfile, threading, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CONTRACT = os.path.join(ROOT, "contract")
REPO = os.path.dirname(ROOT)
EXC = os.path.join(CONTRACT, "parser-exceptions.json")
FIXTURE_TIME = 1700000000  # mtime given to the fonts fixture files

# ---------------------------------------------------------------------------------------------------------------- engines


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


class Engine:
    """One engine in its own complete profile. The binary is copied next to a fixture `fonts/` folder, so a rebuild of the
    original never disturbs a run and the executable-relative lookups (fonts, libdrm_client) stay inside the profile."""

    def __init__(self, name, binary, base, extra_env=None, drm_lib=None):
        self.name = name
        self.port = free_port()
        self.root = os.path.join(base, name)
        for d in ("home", "cfg", "cache", "data", "tmp", "work", "certs", "bin"):
            os.makedirs(os.path.join(self.root, d), exist_ok=True)
        r = self.root
        self.binary = os.path.join(r, "bin", os.path.basename(binary))
        shutil.copy2(binary, self.binary)
        lib = drm_lib or os.path.join(os.path.dirname(binary), "libdrm_client.so")
        if not os.path.exists(lib):
            lib = os.path.join(REPO, "drm", "libdrm_client.so")
        if os.path.exists(lib):
            shutil.copy2(lib, os.path.join(r, "bin", os.path.basename(lib)))
        make_fonts_fixture(os.path.join(r, "bin", "fonts"))
        env = {
            "PATH": os.environ.get("PATH", ""),
            "HOME": f"{r}/home", "XDG_CONFIG_HOME": f"{r}/cfg", "XDG_CACHE_HOME": f"{r}/cache",
            "XDG_DATA_HOME": f"{r}/data", "TMPDIR": f"{r}/tmp", "ADAM_LOOPBACK_CERT_DIR": f"{r}/certs",
            "ADAM_EXIT_ON_STDIN_EOF": "1", "ADAM_EXPORT_ROOTS": f"{r}/home",
        }
        for k in ("LD_LIBRARY_PATH", "VLC_PLUGIN_PATH", "LANG"):
            if k in os.environ:
                env[k] = os.environ[k]
        env.update(extra_env or {})
        self.env = env
        self.guard_profile()
        self.log = open(f"{r}/log", "wb")
        self.proc = subprocess.Popen([self.binary, "--api", str(self.port)], cwd=f"{r}/work", env=env,
                                     stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=self.log)
        self.exit_code = None
        deadline = time.time() + 30
        while time.time() < deadline:
            try:
                socket.create_connection(("127.0.0.1", self.port), 0.2).close()
                return
            except OSError:
                time.sleep(0.1)
        raise RuntimeError(f"{name} did not start; see {r}/log")

    def guard_profile(self):
        """Safety guard (a) and (c): every profile-bearing variable lies inside this engine's own subtree, and the subtree is
        nowhere near the real Adam profile."""
        r = os.path.realpath(self.root)
        for k in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "TMPDIR", "ADAM_LOOPBACK_CERT_DIR", "ADAM_EXPORT_ROOTS"):
            v = os.path.realpath(self.env[k])
            if not (v == r or v.startswith(r + os.sep)):
                raise RuntimeError(f"{self.name}: {k}={v} is outside {r}")
        for real in (os.path.expanduser("~/.config/adam"), os.path.expanduser("~/.cache/adam"), os.path.join(REPO, "drm", "files")):
            real = os.path.realpath(real)
            if r == real or r.startswith(real + os.sep) or real.startswith(r + os.sep):
                raise RuntimeError(f"{self.name}: profile {r} overlaps the real {real}")

    def audit_open_files(self):
        """Safety guard (b): after the run, no open file of the process lies in the real Adam profile and its cwd is its own."""
        bad = []
        pid = self.proc.pid
        try:
            if os.path.realpath(f"/proc/{pid}/cwd") != os.path.realpath(f"{self.root}/work"):
                bad.append("cwd " + os.path.realpath(f"/proc/{pid}/cwd"))
            real = [os.path.realpath(os.path.expanduser(p)) for p in ("~/.config/adam", "~/.cache/adam")] + [os.path.join(REPO, "drm", "files")]
            for fd in os.listdir(f"/proc/{pid}/fd"):
                try:
                    t = os.path.realpath(os.readlink(f"/proc/{pid}/fd/{fd}"))
                except OSError:
                    continue
                if any(t == x or t.startswith(x + os.sep) for x in real):
                    bad.append("fd " + t)
        except OSError:
            pass
        return bad

    def stop(self):
        try:
            self.proc.stdin.close()
            self.exit_code = self.proc.wait(20)
        except Exception:
            self.proc.kill()
            self.exit_code = "killed"


def make_fonts_fixture(d):
    """The `fonts/` folder next to every binary (identical bytes and mtimes in both profiles)."""
    files = {
        "a.woff2": b"wOF2" + bytes(range(256)) * 8,
        "b.txt": b"0123456789abcdef" * 4,
        "sub/index.html": b"<html>sub index</html>\n",
        "sub/c.css": b"body{}\n",
        "list/x y.txt": b"x",
        "list/<b>.txt": b"y",
        "index.html": b"<html>top index</html>\n",
    }
    for rel, data in files.items():
        p = os.path.join(d, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "wb") as f:
            f.write(data)
        os.utime(p, (FIXTURE_TIME, FIXTURE_TIME))
    for rel in ("sub", "list", ""):
        os.utime(os.path.join(d, rel) if rel else d, (FIXTURE_TIME, FIXTURE_TIME))


# ---------------------------------------------------------------------------------------------------------------- wire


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


class Resp:
    """One parsed response: status, header list (lower-case names), raw body and whether its framing finished."""

    def __init__(self):
        self.status, self.reason, self.headers, self.body, self.complete, self.error = 0, "", [], b"", False, None

    def h(self, name):
        return [v for k, v in self.headers if k == name]

    def h1(self, name):
        v = self.h(name)
        return v[0] if v else None


def dechunk(data):
    """Decodes a chunked body as far as it is complete; returns (body, finished)."""
    out, rest = b"", data
    while True:
        line, sep, rest2 = rest.partition(b"\r\n")
        if not sep:
            return out, False
        try:
            n = int(line.split(b";")[0] or b"0", 16)
        except ValueError:
            return out, False
        if n == 0:
            return out, True
        if len(rest2) < n + 2:
            out += rest2[:n]
            return out, False
        out, rest = out + rest2[:n], rest2[n + 2:]


def http_call(e, method, path, headers=(), body=None, stream_wait=1.5, timeout=20.0):
    """One request on a fresh HTTP/1.1 connection; reads exactly one response (a streaming one for `stream_wait` seconds)."""
    names = {k.lower() for k, _ in headers}
    lines = [f"{method} {path} HTTP/1.1"]
    if "host" not in names:
        lines.append(f"Host: 127.0.0.1:{e.port}")
    for k, v in headers:
        lines.append(f"{k}: {v}")
    data = body if isinstance(body, bytes) else (body or "").encode()
    if body is not None and "content-length" not in names and "transfer-encoding" not in names:
        lines.append(f"Content-Length: {len(data)}")
    raw = ("\r\n".join(lines) + "\r\n\r\n").encode() + data
    r = Resp()
    s = socket.create_connection(("127.0.0.1", e.port), 5)
    t = tls_ctx().wrap_socket(s, server_hostname="localhost")
    t.settimeout(0.25)
    try:
        t.sendall(raw)
        buf, deadline = b"", time.time() + timeout
        while b"\r\n\r\n" not in buf and time.time() < deadline:
            try:
                d = t.recv(65536)
            except socket.timeout:
                continue
            if not d:
                break
            buf += d
        head, _, rest = buf.partition(b"\r\n\r\n")
        hl = head.split(b"\r\n")
        parts = hl[0].decode("latin1").split(" ", 2)
        if len(parts) < 2 or not parts[1].isdigit():
            r.error = f"no response head: {buf[:200]!r}"
            return r
        r.status, r.reason = int(parts[1]), (parts[2] if len(parts) > 2 else "")
        for l in hl[1:]:
            k, _, v = l.decode("latin1").partition(":")
            r.headers.append((k.strip().lower(), v.strip()))
        cl, te = r.h1("content-length"), (r.h1("transfer-encoding") or "").lower()
        ct = (r.h1("content-type") or "").lower()
        bodyless = method == "HEAD" or r.status in (204, 304) or r.status < 200
        if bodyless:
            r.complete = True
            return r
        streaming = ct.startswith("text/event-stream")
        end = time.time() + (stream_wait if streaming else timeout)
        body = rest
        while time.time() < end:
            if cl is not None and len(body) >= int(cl):
                break
            if te == "chunked" and dechunk(body)[1]:
                break
            try:
                d = t.recv(65536)
            except socket.timeout:
                continue
            except (ssl.SSLError, OSError):
                break
            if not d:
                break
            body += d
        if cl is not None:
            r.body, r.complete = body[:int(cl)], len(body) >= int(cl)
        elif te == "chunked":
            r.body, r.complete = dechunk(body)
        else:
            r.body, r.complete = body, True
        return r
    except OSError as ex:
        r.error = repr(ex)
        return r
    finally:
        try:
            t.close()
        except OSError:
            pass


# ---------------------------------------------------------------------------------------------------------------- contract


def load(name, default=None):
    p = os.path.join(CONTRACT, name)
    if not os.path.exists(p):
        if default is not None:
            return default
        raise SystemExit(f"missing contract file {p}")
    with open(p) as f:
        return json.load(f)


class Num(str):
    """A JSON number kept as its text, so 1 and 1.0 are different."""


def jparse(b):
    return json.loads(b, parse_int=Num, parse_float=Num)


def plain(v):
    if isinstance(v, Num):
        return str(v)
    if isinstance(v, dict):
        return {k: plain(x) for k, x in v.items()}
    if isinstance(v, list):
        return [plain(x) for x in v]
    return v


class Contract:
    def __init__(self):
        self.routes = load("routes.json")
        self.debug = load("debug-routes.json")
        self.headers = load("header-classes.json")
        self.volatile = load("volatile-fields.json")
        self.state = load("state-classes.json")
        self.scenarios = load("scenarios.json")
        self.exceptions = load("parser-exceptions.json", {})
        self.validate()

    def validate(self):
        problems = []
        api = [r for r in self.routes if r["class"] == "api"]
        static = [r for r in self.routes if r["class"] == "static"]
        if len(api) != 69 or len(static) != 1 or static[0]["pattern"] != "/fonts/" or len(self.routes) != 70:
            problems.append(f"routes.json must hold 69 api routes and /fonts/ (has {len(api)} api, {len(static)} static)")
        pats = [r["pattern"] for r in self.routes]
        if len(set(pats)) != len(pats):
            problems.append("routes.json has a duplicate pattern")
        for r in self.routes:
            for k in ("pattern", "class", "kind", "mutating", "request", "expect"):
                if k not in r:
                    problems.append(f"{r.get('pattern')}: missing {k}")
        for r in self.volatile["rules"]:
            if not r.get("reason") or "rule" not in r or "route" not in r or "path" not in r:
                problems.append(f"volatile rule needs route, path, rule and reason: {r}")
        for r in self.state["rules"]:
            if not r.get("reason") or "class" not in r or "glob" not in r:
                problems.append(f"state rule needs glob, class and reason: {r}")
        names = [s["name"] for s in self.scenarios["scenarios"]]
        if len(set(names)) != len(names):
            problems.append("scenarios.json has a duplicate name")
        if problems:
            raise SystemExit("contract files are inconsistent:\n  " + "\n  ".join(problems))


# ---------------------------------------------------------------------------------------------------------------- report


class Report:
    def __init__(self):
        self.lines, self.fails, self.passed, self.notes, self.raw_diff = [], [], 0, [], set()
        self.lock = threading.Lock()

    def ok(self, what):
        with self.lock:
            self.passed += 1

    def fail(self, what, why):
        with self.lock:
            self.fails.append((what, why))

    def note(self, what):
        with self.lock:
            self.notes.append(what)


# ---------------------------------------------------------------------------------------------------------------- bodies


def jpath_get(doc, path):
    """`$.a.b[0].c` and `$.saved[label=X].id` -> the value, or KeyError."""
    cur = doc
    for tok in re.findall(r"\.([^.\[]+)|\[([^\]]*)\]", path[1:] if path.startswith("$") else path):
        key, idx = tok
        if key:
            cur = cur[key]
        elif "=" in idx:
            k, v = idx.split("=", 1)
            cur = next(x for x in cur if isinstance(x, dict) and str(plain(x.get(k))) == v)
        else:
            cur = cur[int(idx)]
    return cur


def rule_matches(doc, pattern):
    """Yields (parent, key, value, sibling-dict) for every node a rule path names: `$.a.*.b[].c`."""
    toks = re.findall(r"\.([^.\[]+)|\[(\])", pattern[1:])
    nodes = [(None, None, doc)]
    for key, arr in toks:
        nxt = []
        for parent, k, v in nodes:
            if arr:
                if isinstance(v, list):
                    nxt += [(v, i, x) for i, x in enumerate(v)]
            elif key == "*":
                if isinstance(v, dict):
                    nxt += [(v, kk, x) for kk, x in v.items()]
            elif isinstance(v, dict) and key in v:
                nxt.append((v, key, v[key]))
        nodes = nxt
    return nodes


class Ctx:
    """Per engine: its own root and port (normalised out of text), and the captured variables of a scenario."""

    def __init__(self, e):
        self.e, self.vars = e, {}

    def norm_text(self, s):
        return s.replace(self.e.root, "<root>").replace(str(self.e.port), "<port>")


RFC3339 = re.compile(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)$")


def check_rule(rule, value, ctx, sib):
    """Checks a volatile value's format; returns (ok, placeholder)."""
    kind = rule["rule"]
    if kind == "number":
        return isinstance(value, Num), "<number>"
    if kind == "bool":
        return isinstance(value, bool), "<bool>"
    if kind == "string":
        return isinstance(value, str), "<string>"
    if kind == "time-rfc3339":
        ok = isinstance(value, str) and bool(RFC3339.match(value))
        if ok and (rule.get("near_now") or rule.get("local")):
            dt = datetime.datetime.fromisoformat(value)
            if rule.get("near_now") and abs(dt.timestamp() - time.time()) > 30:
                ok = False
            # Go writes time.Now() in the local zone, so the offset is the machine's own
            if rule.get("local") and dt.utcoffset() != datetime.timedelta(seconds=time.localtime(dt.timestamp()).tm_gmtoff):
                ok = False
        return ok, "<time>"
    if kind == "unix-ms":
        if not isinstance(value, Num) or not re.fullmatch(r"\d{13}", str(value)):
            return False, "<unix-ms>"
        return abs(int(value) / 1000 - time.time()) < 5, "<unix-ms>"
    if kind == "hex":
        ok = isinstance(value, str) and re.fullmatch(r"[0-9a-f]{%d}" % rule["n"], value) is not None
        var = rule.get("var")
        if ok and var:
            var = re.sub(r"\{(\w+)\}", lambda m: str(plain((sib or {}).get(m.group(1), ""))), var)
            if var in ctx.vars and ctx.vars[var] != value:
                return False, f"<{var}>"
            ctx.vars[var] = value
            return True, f"<{var}>"
        return ok, "<hex>"
    if kind == "path":
        return isinstance(value, str), ctx.norm_text(value) if isinstance(value, str) else value
    if kind == "text":
        return isinstance(value, str), ctx.norm_text(value) if isinstance(value, str) else value
    if kind == "shape":
        return True, shape_of(value)
    raise SystemExit(f"unknown volatile rule {kind}")


def shape_of(v):
    if isinstance(v, dict):
        return {k: shape_of(x) for k, x in v.items()}
    if isinstance(v, list):
        return ["<n items>"] if v and False else [shape_of(x) for x in v[:1]] + ([] if len(v) <= 1 else ["..."])
    if isinstance(v, bool):
        return "<bool>"
    if isinstance(v, Num):
        return "<number>"
    if v is None:
        return None
    return "<string>"


def apply_rules(doc, route, rules, ctx, problems):
    """Sorts, format-checks and replaces the volatile values of `doc` in place; format failures go to `problems`."""
    mine = [r for r in rules if r["route"] in (route, "*")]
    for r in mine:  # canonical order first
        if r["rule"] == "sort-by":
            for parent, k, v in rule_matches(doc, r["path"]):
                if isinstance(v, list):
                    v.sort(key=lambda x: tuple(str(plain(x.get(f, ""))) for f in r["fields"]))
    for r in mine:
        if r["rule"] == "sort-by":
            continue
        for parent, k, v in rule_matches(doc, r["path"]):
            sib = parent if isinstance(parent, dict) else None
            ok, repl = check_rule(r, v, ctx, sib)
            if not ok:
                problems.append(f"{ctx.e.name}: {r['path']} = {str(plain(v))[:60]!r} fails rule {r['rule']}")
            parent[k] = repl
    return doc


def diff_json(a, b, path="$"):
    out = []
    if isinstance(a, dict) and isinstance(b, dict):
        for k in sorted(set(a) | set(b)):
            if k not in a:
                out.append(f"{path}.{k}: only in rust = {json.dumps(plain(b[k]))[:80]}")
            elif k not in b:
                out.append(f"{path}.{k}: only in go = {json.dumps(plain(a[k]))[:80]}")
            else:
                out += diff_json(a[k], b[k], f"{path}.{k}")
    elif isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b):
            out.append(f"{path}: list length go={len(a)} rust={len(b)}")
        for i, (x, y) in enumerate(zip(a, b)):
            out += diff_json(x, y, f"{path}[{i}]")
    elif type(a) is not type(b) or a != b:
        out.append(f"{path}: go={json.dumps(plain(a))[:80]} rust={json.dumps(plain(b))[:80]}")
    return out


def parse_sse(body):
    """Events of an SSE body: (id, event, data) with the ping events counted apart."""
    evs, pings = [], 0
    for blk in body.decode("utf-8", "replace").replace("\r\n", "\n").split("\n\n"):
        if not blk.strip():
            continue
        f = {"id": None, "event": "message", "data": []}
        for ln in blk.split("\n"):
            if ln.startswith(":"):
                f.setdefault("comment", []).append(ln)
                continue
            k, _, v = ln.partition(":")
            v = v[1:] if v.startswith(" ") else v
            if k == "data":
                f["data"].append(v)
            elif k in ("id", "event"):
                f[k] = v
        if f["event"] == "ping":
            pings += 1
        else:
            evs.append(f)
    return evs, pings


def compare_bodies(route, rg, rr, cg, cr, rules, problems, ct_expected=None):
    """Appends differences between the two bodies to `problems`."""
    ct = (rg.h1("content-type") or "").split(";")[0].strip().lower()
    if rg.body == rr.body and not (ct in ("application/json", "text/event-stream") and rules):
        return
    if ct == "application/json" or (rr.h1("content-type") or "").startswith("application/json"):
        try:
            dg, dr = jparse(rg.body), jparse(rr.body)
        except ValueError as ex:
            problems.append(f"body is not JSON in one engine: {ex}; go={rg.body[:80]!r} rust={rr.body[:80]!r}")
            return
        pg, pr = [], []
        dg, dr = apply_rules(dg, route, rules, cg, pg), apply_rules(dr, route, rules, cr, pr)
        problems += pg + pr
        problems += ["body " + d for d in diff_json(dg, dr)]
    elif ct == "text/event-stream":
        eg, pg = parse_sse(rg.body)
        er, pr = parse_sse(rr.body)
        if len(eg) != len(er):
            problems.append(f"sse event count go={len(eg)} rust={len(er)}")
        for i, (x, y) in enumerate(zip(eg, er)):
            if x["event"] != y["event"] or x["id"] != y["id"]:
                problems.append(f"sse event #{i}: go={x['event']}/{x['id']} rust={y['event']}/{y['id']}")
                continue
            try:
                dx, dy = jparse("\n".join(x["data"])), jparse("\n".join(y["data"]))
            except ValueError:
                problems.append(f"sse event #{i} {x['event']}: data is not JSON")
                continue
            pg, pr = [], []
            dx, dy = apply_rules(dx, route, rules, cg, pg), apply_rules(dy, route, rules, cr, pr)
            problems += pg + pr
            problems += [f"sse #{i} {x['event']} " + d for d in diff_json(dx, dy)]
    elif ct.startswith("text/") or ct in ("application/x-ndjson", ""):
        tg, tr = cg.norm_text(rg.body.decode("utf-8", "replace")), cr.norm_text(rr.body.decode("utf-8", "replace"))
        if tg != tr:
            problems.append(f"text body differs: go={tg[:120]!r} rust={tr[:120]!r}")
    elif ct == "application/zip":
        # entry names and every JSON entry (salt, nonce and times are volatile); stored sizes and compression may differ
        import zipfile, io
        docs = []
        for ctx, r in ((cg, rg), (cr, rr)):
            try:
                z = zipfile.ZipFile(io.BytesIO(r.body))
                names = [i.filename for i in z.infolist()]
                docs.append({"entries": names, "json": {n.replace(".", "_"): jparse(z.read(n)) for n in names if n.endswith(".json")}})
            except Exception as ex:
                problems.append(f"{ctx.e.name}: not a readable zip: {ex}")
                return
        pg, pr = [], []
        dg, dr = apply_rules(docs[0], route, rules, cg, pg), apply_rules(docs[1], route, rules, cr, pr)
        problems += pg + pr
        problems += ["zip " + d for d in diff_json(dg, dr)]
    else:
        hg, hr = hashlib.sha256(rg.body).hexdigest(), hashlib.sha256(rr.body).hexdigest()
        if hg != hr:
            problems.append(f"binary body differs: go sha256={hg[:16]} ({len(rg.body)} bytes) rust sha256={hr[:16]} ({len(rr.body)} bytes)")


# ---------------------------------------------------------------------------------------------------------------- headers

BODYLESS = (204, 205, 304)


def compare_headers(hc, row_key, kind, method, status_ok, req_origin, rg, rr, eg, er, problems, same_body=True):
    """Applies contract/header-classes.json to the two responses."""
    classes = {}
    for cls in ("exact", "ignored", "derived", "must_be_absent"):
        for n in hc[cls]:
            classes[n] = cls
    for n in hc["per_engine"]:
        classes[n] = "per_engine"
    for n in hc["generated"]:
        classes[n] = "generated"
    hg = {}
    hr = {}
    for src, dst in ((rg, hg), (rr, hr)):
        for k, v in src.headers:
            dst.setdefault(k, []).append(v)
    # approved Rust-only values (contract/README.md): removed from the Rust side after checking they come with CORS headers
    for name, vals in hc["rust_only"].items():
        got = hr.get(name)
        if got is None:
            if "access-control-allow-origin" in hr:
                problems.append(f"rust lacks the approved {name}: {vals} on a response with CORS headers")
            continue
        rest = [x for x in got if x not in vals]
        if len(rest) == len(got):
            problems.append(f"rust {name} = {got} is not the approved {vals}")
        if rest:
            hr[name] = rest
        else:
            del hr[name]
        if name in hg and all(x in vals for x in hg[name]):
            pass
    for who, hd, resp in (("go", hg, rg), ("rust", hr, rr)):
        for name in hd:
            if name not in classes:
                problems.append(f"{who} sends header {name!r} = {hd[name]} that is in no class of header-classes.json")
    for name in sorted(set(hg) | set(hr)):
        cls = classes.get(name)
        if cls is None or cls == "ignored":
            continue
        if cls == "must_be_absent":
            problems.append(f"{name} must be absent: go={hg.get(name)} rust={hr.get(name)}")
        elif cls == "exact":
            if hg.get(name) != hr.get(name):
                problems.append(f"header {name}: go={hg.get(name)} rust={hr.get(name)}")
        elif cls == "per_engine":
            for who, hd, e in (("go", hg, eg), ("rust", hr, er)):
                want = expected_per_engine(name, req_origin, e)
                if hd.get(name) != ([want] if want else None):
                    problems.append(f"{who} header {name} = {hd.get(name)}, expected {want!r}")
        elif cls == "generated":
            for who, hd in (("go", hg), ("rust", hr)):
                for v in hd.get(name, []):
                    try:
                        t = email.utils.parsedate_to_datetime(v)
                        ok = abs(t.timestamp() - time.time()) < 5 and v.endswith(" GMT") and re.fullmatch(r"\w{3}, \d\d \w{3} \d{4} \d\d:\d\d:\d\d GMT", v)
                    except Exception:
                        ok = False
                    if not ok:
                        problems.append(f"{who} header {name} = {v!r} is not a current IMF-fixdate")
            if (name in hg) != (name in hr):
                problems.append(f"header {name} only in {'go' if name in hg else 'rust'}")
        elif cls == "derived":
            pass
    # derived: framing
    for who, resp in (("go", rg), ("rust", rr)):
        cl, te = resp.h1("content-length"), resp.h1("transfer-encoding")
        if cl is not None and te is not None:
            problems.append(f"{who} sends both Content-Length and Transfer-Encoding")
        if (resp.status in BODYLESS or resp.status < 200) and (cl not in (None,) and resp.status != 205) :
            problems.append(f"{who} sends Content-Length {cl} on a bodyless status {resp.status}")
        if cl is not None and method != "HEAD" and resp.status not in BODYLESS and resp.complete and int(cl) != len(resp.body):
            problems.append(f"{who} Content-Length {cl} != body {len(resp.body)}")
    cg, cr = rg.h1("content-length"), rr.h1("content-length")
    if method == "HEAD" or rg.status in BODYLESS:
        if cg != cr and same_body:
            problems.append(f"Content-Length on {method} {rg.status}: go={cg} rust={cr}")
    elif kind in ("sse",):
        pass
    elif cg is not None and cr is not None and cg != cr and same_body:
        problems.append(f"Content-Length: go={cg} rust={cr}")
    # required headers (present in both, for successful answers)
    req = list(hc["required"].get("all", []))
    if rg.status in (200, 206) and method != "OPTIONS":
        req += list(hc["required"].get(kind, []))
    for name in req:
        for who, hd in (("go", hg), ("rust", hr)):
            if name not in hd:
                problems.append(f"{who} lacks required header {name} ({kind})")
    for name, want in (hc["required_by_route"].get(row_key, {}).items() if rg.status == 200 and method != "OPTIONS" else []):
        for who, hd in (("go", hg), ("rust", hr)):
            if hd.get(name) != [want]:
                problems.append(f"{who} header {name} = {hd.get(name)}, route requires {want!r}")


def expected_per_engine(name, req_origin, e):
    if name == "access-control-allow-origin":
        if not req_origin or req_origin == "https://music.apple.com":
            return "https://music.apple.com"
        return req_origin.replace("{port}", str(e.port))
    return None


# ---------------------------------------------------------------------------------------------------------------- one pair of responses


def compare_exchange(c, label, row_key, kind, req, eg, er, cg, cr, rg, rr, rep, expect=None):
    """Compares the two responses of one request under every policy; records pass or the problems."""
    problems = []
    for who, r in (("go", rg), ("rust", rr)):
        if r.error:
            problems.append(f"{who}: {r.error}")
    if problems:
        rep.fail(label, "; ".join(problems))
        return False
    if rg.status != rr.status:
        problems.append(f"status go={rg.status} rust={rr.status}")
    if expect is not None:
        for who, r in (("go", rg), ("rust", rr)):
            if "status" in expect and r.status != expect["status"]:
                problems.append(f"{who} status {r.status}, contract expects {expect['status']}")
    req_origin = next((v for k, v in req.get("headers", {}).items() if k.lower() == "origin"), None)
    compare_headers(c.headers, row_key, kind, req["method"], rg.status < 400, req_origin, rg, rr, eg, er, problems,
                    same_body=(row_key not in rep.raw_diff if req["method"] == "HEAD" else rg.body == rr.body))
    if req["method"] != "HEAD" and rg.body != rr.body:
        rep.raw_diff.add(row_key)
    if req["method"] != "HEAD" and rg.status not in BODYLESS:
        compare_bodies(row_key, rg, rr, cg, cr, c.volatile["rules"], problems)
    if problems:
        rep.fail(label, "; ".join(problems))
        return False
    rep.ok(label)
    return True


def build_req(e, c, req, vars_=None, other=None):
    """Request fields with {port}, {origin} and ${var} filled in for engine `e`."""
    def sub(s):
        s = s.replace("{port}", str(e.port))
        def var(m):
            n = m.group(1)
            if n.startswith("other:"):
                return str((other or {}).get(n[6:], ""))
            return str((vars_ or {}).get(n, ""))
        return re.sub(r"\$\{([^}]+)\}", var, s)
    hdrs = [(k, sub(v)) for k, v in (req.get("headers") or {}).items()]
    body = req.get("body")
    if isinstance(body, dict):
        if "repeat" in body:
            body = body["repeat"][0] * body["repeat"][1]
        elif "json" in body:
            body = json.dumps(body["json"])
    elif isinstance(body, str):
        body = sub(body)
    return sub(req["path"]), hdrs, body


# ---------------------------------------------------------------------------------------------------------------- route gate


def run_routes(c, go, rs, cg, cr, rep, only):
    for row in c.routes:
        key = row["pattern"] if row["class"] == "static" else row["pattern"]
        if only and only not in key:
            continue
        req = row["request"]
        variants = [("sample", req)]
        variants.append(("preflight", {"method": "OPTIONS", "path": req["path"], "headers": {"Origin": "https://music.apple.com", "Access-Control-Request-Method": req["method"]}}))
        if req["method"] == "GET" and row["kind"] != "sse":
            variants.append(("own-origin", dict(req, headers={**(req.get("headers") or {}), "Origin": "http://127.0.0.1:{port}"})))
            variants.append(("head", dict(req, method="HEAD")))
        for vname, vreq in variants:
            label = f"{key} [{vname}]"
            if row["kind"] == "vlc" and vname == "sample" and cr.vlc_differs:
                rep.note(f"{label}: environment exception: {cr.vlc_differs}")
                continue
            rs_ = []
            for e in (go, rs):
                path, hdrs, body = build_req(e, c, vreq)
                rs_.append(http_call(e, vreq["method"], path, hdrs, body, stream_wait=1.0))
            exp = row["expect"] if vname == "sample" else (
                {"status": 204} if vname == "preflight" else None)
            hdrs_for_policy = dict(vreq, headers={k: v for k, v in (vreq.get("headers") or {}).items()})
            compare_exchange(c, label, key, row["kind"] if vname != "preflight" else "preflight", hdrs_for_policy, go, rs, cg, cr, rs_[0], rs_[1], rep, exp)
            if vname == "sample" and rs_[0].status and exp and "class" in exp:
                for who, r in (("go", rs_[0]), ("rust", rs_[1])):
                    if f"{r.status // 100}xx" != exp["class"]:
                        rep.fail(label + " class", f"{who} status {r.status} is not {exp['class']}")


# ---------------------------------------------------------------------------------------------------------------- scenarios


def run_scenario(c, sc, go, rs, cg, cr, rep, only):
    if only and only not in sc["name"]:
        return
    name = sc["name"]
    for i, st in enumerate(sc["steps"]):
        label = f"scenario {name} step {i + 1}: {st.get('note', st.get('path', st['do']))}"
        do = st["do"]
        if do == "forget":
            for ctx in (cg, cr):
                ctx.vars.pop(st["var"], None)
            continue
        if do == "chmod":
            for e in (go, rs):
                target = os.path.join(e.root, st["path"].replace("{uid}", str(os.getuid())))
                if os.path.exists(target):
                    os.chmod(target, int(st["mode"], 8))
                else:
                    rep.fail(label, f"{e.name}: {target} does not exist")
            continue
        if do == "sleep":
            time.sleep(st["seconds"])
            continue
        if do != "request":
            raise SystemExit(f"unknown step {do}")
        res = []
        for e, ctx, o in ((go, cg, cr), (rs, cr, cg)):
            path, hdrs, body = build_req(e, c, st, ctx.vars, o.vars)
            res.append(http_call(e, st["method"], path, hdrs, body, stream_wait=st.get("wait", 1.0)))
        key = st.get("route") or f"{st['method']} {st['path'].split('?')[0]}"
        exp = {"status": st["expect"]} if "expect" in st else None
        if st.get("differs"):  # an approved difference: each engine is held to its own recorded status, and nothing else is compared
            d = st["differs"]
            for who, r in (("go", res[0]), ("rust", res[1])):
                if r.error or r.status != d[who]:
                    rep.fail(label, f"{who} answered {r.error or r.status}, the approved difference records {d[who]} ({d['why']})")
                    break
            else:
                rep.ok(label)
                rep.note(f"{label}: approved difference, go {d['go']} / rust {d['rust']}: {d['why']}")
            continue
        compare_exchange(c, label, key, st.get("kind", "json"), dict(st, headers=st.get("headers") or {}), go, rs, cg, cr, res[0], res[1], rep, exp)
        for var, jp in (st.get("save") or {}).items():
            for ctx, r in ((cg, res[0]), (cr, res[1])):
                try:
                    ctx.vars[var] = str(plain(jpath_get(jparse(r.body), jp)))
                except Exception as ex:
                    rep.fail(label, f"{ctx.e.name}: cannot save {var} from {jp}: {ex}")
        for var in (st.get("save-body-b64") or []):
            for ctx, r in ((cg, res[0]), (cr, res[1])):
                ctx.vars[var] = base64.b64encode(r.body).decode()


# ---------------------------------------------------------------------------------------------------------------- state


def glob_re(g):
    out, i = "", 0
    while i < len(g):
        if g.startswith("**/", i):
            out += "(?:.*/)?"
            i += 3
        elif g.startswith("**", i):
            out += ".*"
            i += 2
        elif g[i] == "*":
            out += "[^/]*"
            i += 1
        elif g[i] == "?":
            out += "[^/]"
            i += 1
        else:
            out += re.escape(g[i])
            i += 1
    return re.compile("^" + out + "$")


def walk_profile(root):
    """{relative path: (kind, mode)} for every file, directory and symlink under `root`; the `bin/` folder is the copy of the
    binary and the fixtures, not state."""
    out = {}
    for dp, dns, fns in os.walk(root, followlinks=False):
        rel = os.path.relpath(dp, root)
        if rel == "bin":
            dns[:] = []
            continue
        for n in dns + fns:
            p = os.path.join(dp, n)
            r = os.path.relpath(p, root)
            if r == "bin" or r == "log":
                continue
            st = os.lstat(p)
            kind = "dir" if stat.S_ISDIR(st.st_mode) else "link" if stat.S_ISLNK(st.st_mode) else "file"
            out[r] = (kind, stat.S_IMODE(st.st_mode))
    return out


def walk_paired(root):
    """walk_profile with every saved identity folder (`identities/<16 hex>`, a random name) renamed to `identities/@<label>`,
    so the two profiles are compared by label, as the plan requires. Returns (tree, {paired path: real path})."""
    tree = walk_profile(root)
    real = {p: p for p in tree}
    out = {}
    names = {}
    for p in list(tree):
        m = re.fullmatch(r"(.*/identities)/([0-9a-f]{16})", p)
        if m and tree[p][0] == "dir":
            try:
                label = json.load(open(os.path.join(root, p, "meta.json")))["label"].lower()
            except Exception:
                label = "?" + m.group(2)  # unreadable: it can pair with nothing
            names[p] = f"{m.group(1)}/@{label}"
    for p, v in tree.items():
        np_ = p
        for old, new in names.items():
            if p == old or p.startswith(old + "/"):
                np_ = new + p[len(old):]
                break
        out[np_] = v
        real[np_] = p
    return out, real


def canon_json_bytes(b, drop):
    d = json.loads(b)
    def strip(v):
        if isinstance(v, dict):
            return {k: strip(x) for k, x in v.items() if k not in drop}
        if isinstance(v, list):
            return [strip(x) for x in v]
        return v
    return strip(d)


def decrypt_library(root, rule, data):
    """library.enc = 12-byte nonce + AES-256-GCM(ciphertext+tag), key in library.key (contract/README.md)."""
    try:
        from cryptography.hazmat.primitives.ciphers.aead import AESGCM
        key = open(os.path.join(root, rule["key"]), "rb").read()
        return AESGCM(key).decrypt(data[:12], data[12:], None)
    except ImportError:
        return None


def check_cert(root, rule, rep, label):
    """The loopback CA: fingerprint file = SHA-256 of the DER, name constraints, path length 0."""
    bad = []
    pem = open(os.path.join(root, rule["pem"]), "rb").read()
    fp = open(os.path.join(root, rule["glob"]), "rb").read()
    try:
        from cryptography import x509
        from cryptography.hazmat.primitives import hashes, serialization
        cert = x509.load_pem_x509_certificate(pem)
        der = cert.public_bytes(serialization.Encoding.DER)
        if hashlib.sha256(der).hexdigest().encode() + b"\n" != fp:
            bad.append("fingerprint is not the SHA-256 of the DER")
        bc = cert.extensions.get_extension_for_class(x509.BasicConstraints).value
        if not bc.ca or bc.path_length != 0:
            bad.append(f"basic constraints ca={bc.ca} path_length={bc.path_length}")
        nc = cert.extensions.get_extension_for_class(x509.NameConstraints).value
        dns = [g.value for g in nc.permitted_subtrees if isinstance(g, x509.DNSName)]
        ips = [str(g.value) for g in nc.permitted_subtrees if isinstance(g, x509.IPAddress)]
        if dns != ["localhost"] or sorted(ips) != ["127.0.0.0/8", "::1/128"]:
            bad.append(f"name constraints dns={dns} ips={ips}")
    except ImportError:
        rep.note(f"{label}: certificate not parsed (python 'cryptography' missing)")
    except Exception as ex:
        bad.append(f"certificate check failed: {ex!r}")
    return bad


def compare_state(c, go, rs, rep, group):
    """Compares the two profile trees after the engines have stopped."""
    (tg, real_g), (tr, real_r) = walk_paired(go.root), walk_paired(rs.root)
    rules = [(glob_re(r["glob"]), r) for r in c.state["rules"]]  # first match wins
    seen = {}
    for p in sorted(set(tg) | set(tr)):
        label = f"state [{group}] {p}"
        rule = next((r for g, r in rules if g.match(p)), None)
        if rule is None:
            rep.fail(label, "unclassified path (add a rule to state-classes.json); exists in " + ("both" if p in tg and p in tr else "go" if p in tg else "rust"))
            continue
        seen[rule["glob"]] = seen.get(rule["glob"], 0) + 1
        cls = rule["class"]
        if cls == "excluded":
            continue
        if cls == "must_be_absent":
            rep.fail(label, f"must be absent after a clean shutdown (in {'both' if p in tg and p in tr else 'go' if p in tg else 'rust'})")
            continue
        if (p in tg) != (p in tr):
            if rule.get("optional"):
                continue
            rep.fail(label, f"exists only in {'go' if p in tg else 'rust'} ({cls})")
            continue
        kg, mg = tg[p]
        kr, mr = tr[p]
        if kg != kr:
            rep.fail(label, f"kind go={kg} rust={kr}")
            continue
        if kg == "dir":
            if "mode" in rule and (mg != int(rule["mode"], 8) or mr != int(rule["mode"], 8)):
                rep.fail(label, f"mode go={oct(mg)} rust={oct(mr)}, want {rule['mode']}")
            elif not rule.get("any_mode") and "mode" not in rule and mg != mr:
                rep.fail(label, f"dir mode go={oct(mg)} rust={oct(mr)}")
            else:
                rep.ok(label)
            continue
        if "mode" in rule and (mg != int(rule["mode"], 8) or mr != int(rule["mode"], 8)):
            rep.fail(label, f"mode go={oct(mg)} rust={oct(mr)}, want {rule['mode']}")
            continue
        if "mode" not in rule and not rule.get("any_mode") and mg != mr:
            rep.fail(label, f"mode go={oct(mg)} rust={oct(mr)}")
            continue
        if cls == "presence":
            bad = []
            if rule.get("unlocked"):
                import fcntl
                for e in (go, rs):
                    with open(os.path.join(e.root, (real_g if e is go else real_r)[p]), "rb") as f:
                        try:
                            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        except OSError:
                            bad.append(f"{e.name} lock is still held after shutdown")
            (rep.fail(label, "; ".join(bad)) if bad else rep.ok(label))
            continue
        bg, br = open(os.path.join(go.root, real_g[p]), "rb").read(), open(os.path.join(rs.root, real_r[p]), "rb").read()
        if rule.get("decrypt") == "library":
            bg, br = decrypt_library(go.root, rule, bg), decrypt_library(rs.root, rule, br)
            if bg is None or br is None:
                rep.note(f"{label}: not decrypted (python 'cryptography' missing or key unreadable); only its presence was compared")
                rep.ok(label)
                continue
        if cls == "deterministic":
            if bg != br:
                rep.fail(label, f"bytes differ: go={bg[:60]!r} ({len(bg)}) rust={br[:60]!r} ({len(br)})")
                continue
        elif cls == "canonicalized":
            try:
                a, b = canon_json_bytes(bg, rule.get("drop", [])), canon_json_bytes(br, rule.get("drop", []))
            except ValueError as ex:
                rep.fail(label, f"not JSON: {ex}")
                continue
            if a != b:
                rep.fail(label, "canonical JSON differs: " + "; ".join(diff_json(jparse(json.dumps(a)), jparse(json.dumps(b)))[:5]))
                continue
        elif cls in ("random", "time_dependent"):
            bad = []
            for who, data in (("go", bg), ("rust", br)):
                if "regex" in rule and not re.fullmatch(rule["regex"].encode(), data, re.S):
                    bad.append(f"{who} content does not match {rule['regex']}")
                if "size" in rule and len(data) != rule["size"]:
                    bad.append(f"{who} size {len(data)} != {rule['size']}")
                if "min_size" in rule and len(data) < rule["min_size"]:
                    bad.append(f"{who} size {len(data)} < {rule['min_size']}")
                if "pem" in rule and not (data.startswith(b"-----BEGIN ") and b"-----END " in data):
                    bad.append(f"{who} is not PEM")
            if rule.get("pem_for_fingerprint"):
                for e in (go, rs):
                    bad += [f"{e.name}: {m}" for m in check_cert(e.root, dict(rule, pem=rule["pem_for_fingerprint"]), rep, label)]
            if rule.get("same_size") and len(bg) != len(br):
                bad.append(f"sizes differ go={len(bg)} rust={len(br)}")
            if bad:
                rep.fail(label, "; ".join(bad))
                continue
        else:
            rep.fail(label, f"unknown class {cls}")
            continue
        rep.ok(label)
    return seen


# ---------------------------------------------------------------------------------------------------------------- parser cases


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
              "/api/v1/drm/status", "/api/v1/export", "/api/v1/metrics", "/api/v1/library/playlists", "/api/v1/tools",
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


def run_parser(a, go, rs, rep, exceptions):
    fails = []

    def one(item):
        name, tmpl = item
        res = {}
        for e in (go, rs):
            raw = tmpl.replace(b"{port}", str(e.port).encode())
            # Host headers naming the engine's own port must name each engine's own.
            raw = raw.replace(b"127.0.0.1:%d" % go.port if e is rs else b"@@", b"127.0.0.1:%d" % e.port)
            out, closed = exchange(e.port, raw)
            res[e.name] = normalise(out, closed, e.port)
        return name, res

    items = [(n, t) for n, t in case_list().items() if not a.only or a.only in n]
    with concurrent.futures.ThreadPoolExecutor(8) as ex:
        for name, res in ex.map(one, items):
            if res["go"] == res["rust"] or name in exceptions:
                rep.ok("parser " + name)
            else:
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
                ch = [x.replace(b"{port}", str(e.port).encode()) for x in chunks] if chunks else None
                out, closed = exchange(e.port, raw, wait=0.6, chunks=ch)
                res[e.name] = normalise(out, closed, e.port)
            if res["go"] != res["rust"]:
                fails.append((f"fuzz#{i} seed={a.seed} chunks={'y' if chunks else 'n'} {raw0!r}", res))
            else:
                rep.ok("fuzz")
    for name, res in fails:
        lines = []
        if res["go"]["closed"] != res["rust"]["closed"]:
            lines.append(f"closed: go={res['go']['closed']} rust={res['rust']['closed']}")
        gr, rr = res["go"]["responses"], res["rust"]["responses"]
        if len(gr) != len(rr):
            lines.append(f"responses: go={len(gr)} rust={len(rr)}")
        for n, (g, r) in enumerate(zip(gr, rr)):
            for k in sorted(set(g) | set(r)):
                if g.get(k) != r.get(k):
                    gv, rv = g.get(k), r.get(k)
                    if k == "headers":
                        gd, rd = set(map(tuple, gv)), set(map(tuple, rv))
                        gv, rv = sorted(gd - rd), sorted(rd - gd)
                    lines.append(f"#{n} {k}: go={str(gv)[:300]!r} rust={str(rv)[:300]!r}")
        rep.fail("parser " + name, " | ".join(lines))


# ---------------------------------------------------------------------------------------------------------------- driver


def probe_vlc(go, rs):
    """The libvlc availability of each engine, from `GET /vlc/time` (503/501 style answer when there is no libvlc)."""
    st = {}
    for e in (go, rs):
        r = http_call(e, "GET", "/api/v1/diagnostics")
        try:
            d = json.loads(r.body)
        except ValueError:
            d = {}
        st[e.name] = json.dumps(d.get("capabilities", {}).get("vlc"))
    return st


class PairCtx:
    def __init__(self, ctx):
        self.ctx = ctx
        self.vars = ctx.vars
        self.vlc_differs = None


def start_pair(a, base, group, env=None):
    go = Engine(f"go-{group}", a.go, base, env, a.drm_lib)
    try:
        rs = Engine(f"rust-{group}", a.rust, base, env, a.drm_lib)
    except Exception:
        go.stop()
        raise
    go.name, rs.name = "go", "rust"
    return go, rs


def stop_pair(go, rs, rep, group):
    for e in (go, rs):
        for b in e.audit_open_files():
            rep.fail(f"safety [{group}] {e.name}", f"touches the real profile: {b}")
    for e in (go, rs):
        e.stop()
    for e in (go, rs):
        if e.exit_code != 0:
            rep.fail(f"shutdown [{group}] {e.name}", f"exit code {e.exit_code} after closing stdin (log: {e.root}/log)")
        else:
            rep.ok(f"shutdown [{group}] {e.name}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--go", required=True)
    ap.add_argument("--rust", required=True)
    ap.add_argument("--drm-lib", default=None, help="libdrm_client.so copied next to both binaries (default: next to --go, else drm/)")
    ap.add_argument("--only", default="")
    ap.add_argument("--skip", default="", help="comma list of groups to skip: parser, routes, identity-env, api-token")
    ap.add_argument("--slow", action="store_true", help="also run the scenarios that need the 10-minute identity token rotation (about 21 minutes)")
    ap.add_argument("--group", default="", help="run only this group (identity-rotation also needs no --slow when named)")
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--update-exceptions", action="store_true")
    ap.add_argument("--fuzz", type=int, default=0, help="also send this many mutated streams (FuzzRequestStream)")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--verbose", action="store_true")
    a = ap.parse_args()
    skip = set(filter(None, a.skip.split(",")))
    c = Contract()
    base = tempfile.mkdtemp(prefix="adam-diff-")
    rep = Report()
    seen_state = {}
    try:
        groups = [("parser", None), ("routes", {}), ("identity-env", {"ADAM_DEVICE_PROFILE": "samsung-s9"}),
                  ("api-token", {"ADAM_API_TOKEN": "s3cret-token"}), ("identity-rotation", {})]
        for group, env in groups:
            if group in skip or (a.group and group != a.group):
                continue
            if group == "identity-rotation" and not a.slow and a.group != group:
                rep.note("group identity-rotation: not run without --slow (two 10-minute token rotations, about 21 minutes)")
                continue
            go, rs = start_pair(a, base, group, env)
            try:
                if group == "parser":
                    run_parser(a, go, rs, rep, c.exceptions)
                else:
                    cg, cr = Ctx(go), Ctx(rs)
                    pc = PairCtx(cr)
                    cr.vlc_differs = None
                    v = probe_vlc(go, rs)
                    if v["go"] != v["rust"] and group == "routes":
                        cr.vlc_differs = f"libvlc availability differs between the engines under test (diagnostics.capabilities.vlc: go={v['go']} rust={v['rust']})"
                    if group == "routes":
                        run_routes(c, go, rs, cg, cr, rep, a.only)
                    for sc in c.scenarios["scenarios"]:
                        if sc.get("group", "routes") != group:
                            continue
                        run_scenario(c, sc, go, rs, cg, cr, rep, a.only)
            finally:
                stop_pair(go, rs, rep, group)
            if group != "parser" or True:
                seen = compare_state(c, go, rs, rep, group)
                for k, v in seen.items():
                    seen_state[k] = seen_state.get(k, 0) + v
        # a stale rule in state-classes.json is reported, not failed
        for r in c.state["rules"]:
            if r["glob"] not in seen_state and not r.get("may_be_unused"):
                rep.note(f"state rule never matched: {r['glob']}")
        for what, why in rep.fails:
            print(f"DIFF  {what}\n      {why}")
        for n in rep.notes:
            print(f"NOTE  {n}")
        print(f"{rep.passed} equal, {len(rep.fails)} different, {len(c.exceptions)} excepted, {len(rep.notes)} notes")
        if a.update_exceptions:
            json.dump({w[len('parser '):]: "unreviewed" for w, _ in rep.fails if w.startswith("parser ")}, open(EXC, "w"), indent=2)
        sys.exit(1 if rep.fails else 0)
    finally:
        if a.keep:
            print("profiles kept in", base)
        else:
            shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
