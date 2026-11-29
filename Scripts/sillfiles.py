#!/usr/bin/env python3
"""FORK EXTENSION: a test device for file transfer (kinds 200–203; docs/file-transfer-plan.md), against a
synthetic loopback host only (SillHost --synthetic with SILL_TEST_LOOPBACK=1 and the rest; see
docs/BUILD-AND-RUN.md). It says `files` 1 in its hello, picks the Desktop (so frames flow beside the
chunks), and then:

  Scripts/sillfiles.py PORT send FILE          offer FILE, send it in 256 KiB chunks within the 2 MiB window
  Scripts/sillfiles.py PORT get OUTDIR         send kind 203; save each offered file into OUTDIR
  Scripts/sillfiles.py PORT offer NAME SIZE    offer a file and print the host's answer (hostile names, caps)
  Scripts/sillfiles.py PORT gap                accept-and-break: send a chunk at the wrong offset

Each prints one line per status and, for send and get, the SHA-256 of what went or came. Exit 1 on any
failure. Never anything but 127.0.0.1."""
import hashlib, json, os, socket, struct, sys, time

CHUNK, WINDOW, PROGRESS = 256 * 1024, 2 << 20, 1 << 20

def msg(kind, payload=b""):
    return struct.pack(">BdBI", kind, time.time(), 0, len(payload)) + payload

def read(s, timeout):
    s.settimeout(timeout)
    buf = b""
    try:
        while len(buf) < 14:
            c = s.recv(14 - len(buf))
            if not c: raise SystemExit("the host closed the connection")
            buf += c
    except socket.timeout:
        if not buf: return None
        s.settimeout(10); return read_rest(s, buf)
    s.settimeout(10)
    return read_rest(s, buf)

def read_rest(s, buf):
    while len(buf) < 14:
        buf += s.recv(14 - len(buf))
    kind, _, _, ln = struct.unpack(">BdBI", buf)
    payload = b""
    while len(payload) < ln:
        c = s.recv(ln - len(payload))
        if not c: raise SystemExit("the host closed the connection")
        payload += c
    return kind, payload

def status(s, fid, state, **kw):
    s.sendall(msg(202, json.dumps({"id": fid, "state": state, **kw}).encode()))

def connect(port):
    s = socket.create_connection(("127.0.0.1", port), timeout=5)
    s.sendall(msg(23, json.dumps({"appVersion": "9.9", "protocol": 1, "device": "sillfiles", "files": 1}).encode()))
    s.sendall(msg(6, json.dumps({"desktop": {}}).encode()))
    return s

def wait_list(s):
    end = time.time() + 10
    while time.time() < end:
        m = read(s, 0.5)
        if m and m[0] == 2:
            files = json.loads(m[1]).get("files")
            print(f"window list: files {files}")
            return files
    raise SystemExit("no window list")

def send(port, path):
    s = connect(port)
    if wait_list(s) != 1: raise SystemExit("the host does not take files")
    data = open(path, "rb").read()
    fid = 1
    s.sendall(msg(200, json.dumps({"id": fid, "name": os.path.basename(path), "size": len(data)}).encode()))
    sent, acked, accepted, frames, t0 = 0, 0, False, 0, time.time()
    while True:
        while accepted and sent < len(data) and sent - acked < WINDOW:
            n = min(CHUNK, len(data) - sent)
            s.sendall(msg(201, struct.pack(">IQ", fid, sent) + data[sent:sent + n])); sent += n
        m = read(s, 0.2)
        if time.time() - t0 > 120: raise SystemExit("timed out")
        if not m: continue
        if m[0] == 1: frames += 1
        if m[0] != 202: continue
        st = json.loads(m[1])
        print(f"status {st}")
        if st["state"] == "accept": accepted = True
        elif st["state"] == "progress": acked = max(acked, st["received"])
        elif st["state"] == "done":
            print(f"sent {len(data)} bytes in {time.time() - t0:.2f} s, {frames} frames meanwhile, sha256 {hashlib.sha256(data).hexdigest()}")
            return
        else: raise SystemExit(f"failed: {st}")

def get(port, outdir):
    s = connect(port)
    if wait_list(s) != 1: raise SystemExit("the host does not take files")
    s.sendall(msg(203, b"{}"))
    cur, got, frames, t0 = None, 0, 0, time.time()
    while True:
        m = read(s, 0.5)
        if time.time() - t0 > 120: raise SystemExit("timed out")
        if not m: continue
        kind, p = m
        if kind == 1: frames += 1
        elif kind == 200:
            offer = json.loads(p); print(f"offer {offer}")
            cur = {"offer": offer, "buf": bytearray(), "last": 0}
            status(s, offer["id"], "accept")
            if offer["size"] == 0: status(s, offer["id"], "done", received=0)
        elif kind == 201 and cur:
            fid, off = struct.unpack(">IQ", p[:12])
            if fid != cur["offer"]["id"] or off != len(cur["buf"]) or len(p) - 12 > CHUNK: raise SystemExit("a bad chunk")
            cur["buf"] += p[12:]
            n = len(cur["buf"])
            if n == cur["offer"]["size"]:
                name = os.path.basename(cur["offer"]["name"])
                open(os.path.join(outdir, name), "wb").write(cur["buf"])
                status(s, fid, "done", received=n)
                print(f"got {name}, {n} bytes in {time.time() - t0:.2f} s, {frames} frames meanwhile, sha256 {hashlib.sha256(cur['buf']).hexdigest()}")
                got += 1; cur = None
                # Wait a moment for a second offer (a multiple pick), then end.
                end = time.time() + 1.5
                while time.time() < end:
                    m = read(s, 0.3)
                    if m and m[0] == 200: kind, p = m; break
                else:
                    return
                offer = json.loads(p); print(f"offer {offer}"); cur = {"offer": offer, "buf": bytearray(), "last": 0}
                status(s, offer["id"], "accept")
            elif n - cur["last"] >= PROGRESS:
                cur["last"] = n; status(s, fid, "progress", received=n)
        elif kind == 202:
            st = json.loads(p); print(f"status {st}")
            if st["state"] in ("cancel", "error"):
                if got == 0: raise SystemExit(f"nothing came: {st}")
                return

def offer(port, name, size):
    s = connect(port)
    wait_list(s)
    s.sendall(msg(200, json.dumps({"id": 9, "name": name, "size": int(size)}).encode()))
    end = time.time() + 10
    while time.time() < end:
        m = read(s, 0.5)
        if m and m[0] == 202:
            st = json.loads(m[1]); print(f"status {st}")
            if st["state"] == "accept": status(s, 9, "cancel"); time.sleep(0.5)
            return
    raise SystemExit("no answer")

def gap(port):
    s = connect(port)
    wait_list(s)
    s.sendall(msg(200, json.dumps({"id": 3, "name": "gap.bin", "size": 1000}).encode()))
    end = time.time() + 10
    while time.time() < end:
        m = read(s, 0.5)
        if m and m[0] == 202:
            st = json.loads(m[1]); print(f"status {st}")
            if st["state"] == "accept": s.sendall(msg(201, struct.pack(">IQ", 3, 10) + b"x" * 10))
            else: return
    raise SystemExit("no answer")

if __name__ == "__main__":
    a = sys.argv[1:]
    if len(a) < 2: print(__doc__); sys.exit(2)
    port, cmd = int(a[0]), a[1]
    {"send": lambda: send(port, a[2]), "get": lambda: get(port, a[2]), "offer": lambda: offer(port, a[2], a[3]), "gap": lambda: gap(port)}[cmd]()
