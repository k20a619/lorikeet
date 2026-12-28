#!/usr/bin/env python3
"""End-to-end checks against a throwaway Dovecot server holding invented mail.

Scenarios use separate mailboxes and engine processes, so they run at the same time.
Needs Docker and an engine built with:  cargo build --profile quick --features testing
"""
import base64, concurrent.futures as cf, email, email.policy, email.utils, hashlib, http.server, imaplib, json, os, random, shutil, socket
import socketserver, ssl, statistics, subprocess, sys, tempfile, threading, time, traceback, urllib.error, urllib.parse, urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ENGINE = ROOT / "engine/target/quick/lorikeet-engine"
IMAGE = "dovecot/dovecot:latest"
WORK = Path(tempfile.mkdtemp(prefix="lorikeet-it-", dir=os.environ.get("LORIKEET_TEST_TMP")))
BIG = int(os.environ.get("LORIKEET_TEST_BIG", "10000"))
CTX = ssl._create_unverified_context()
WORDS = "invoice garden meeting train coffee budget holiday photo ticket parcel update design server lunch".split()


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Outgoing:
    """A small mail-sending server that records what it gets and can misbehave on request."""

    def __init__(self, password="right", starttls=False):
        """An empty password means any will do."""
        self.got, self.mode, outer = [], "", self
        key, crt = WORK / "smtp.key", WORK / "smtp.crt"
        with Outgoing.lock:
            if not crt.exists():
                subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=localhost", "-days", "2",
                                "-keyout", key, "-out", crt], check=True, capture_output=True)
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(crt, key)

        class Handler(socketserver.BaseRequestHandler):
            def handle(self):
                try:
                    s = self.request
                    if starttls:
                        s.sendall(b"220 test\r\n")
                        assert s.recv(999).startswith(b"EHLO")
                        s.sendall(b"250-test\r\n250 STARTTLS\r\n")
                        assert s.recv(999).startswith(b"STARTTLS")
                        s.sendall(b"220 go\r\n")
                    s = ctx.wrap_socket(s, server_side=True)
                    f = s.makefile("rwb")
                    say = lambda t: (f.write(t.encode() + b"\r\n"), f.flush())
                    if not starttls:
                        say("220 test")
                    rcpt = []
                    while line := f.readline().decode().strip():
                        word = line.split()[0].upper()
                        if word == "EHLO":
                            say("250-test")
                            say("250 AUTH PLAIN")
                        elif word == "AUTH":
                            time.sleep(outer.slow)
                            say("235 ok" if base64.b64decode(line.split()[2]).endswith(b"\0" + password.encode()) or not password else "535 no")
                        elif word == "RCPT":
                            if "refused@" in line:
                                say("550 No such person")
                            else:
                                rcpt.append(line.split("<")[1].split(">")[0])
                                say("250 ok")
                        elif word == "DATA":
                            if outer.mode == "drop-early":
                                outer.mode = ""
                                return
                            say("354 go")
                            raw = b""
                            while (l := f.readline()) != b".\r\n":
                                raw += l[1:] if l.startswith(b"..") else l
                            outer.got.append((rcpt, email.message_from_bytes(raw, policy=email.policy.default), raw))
                            if outer.mode == "drop-late":
                                outer.mode = ""
                                return
                            say("250 ok")
                        elif word == "QUIT":
                            say("221 bye")
                            return
                        else:
                            say("250 ok")
                except (OSError, ssl.SSLError):
                    pass
        self.srv = socketserver.ThreadingTCPServer(("127.0.0.1", 0), Handler)
        self.srv.daemon_threads = True
        self.port = self.srv.server_address[1]
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    lock = threading.Lock()
    slow = 0

    def subjects(self):
        return [m["Subject"] for _, m, _ in self.got]


class Server:
    def __init__(self, name, password="right"):
        self.name, self.port, self.password = f"lorikeet-it-{os.getpid()}-{name}", free_port(), password
        (WORK / "fts.conf").write_text("mail_fsync = never\n")
        self.up(password)

    def up(self, password):
        subprocess.run(["docker", "run", "-d", "--name", self.name, "-e", f"USER_PASSWORD={{PLAIN}}{password}",
                        "-v", f"{self.name}:/srv/vmail", "-v", f"{WORK}/fts.conf:/etc/dovecot/conf.d/fts.conf:ro",
                        "-p", f"127.0.0.1:{self.port}:31993", IMAGE], check=True, stdout=subprocess.DEVNULL)
        self.password = password
        for _ in range(100):
            try:
                self.box("probe@test.local").logout()
                return
            except Exception:
                time.sleep(0.1)
        raise RuntimeError("test server did not start")

    def down(self):
        # Stopped first, because a killed server leaves locks behind that hold up the next one.
        subprocess.run(["docker", "stop", "-t", "5", self.name], stdout=subprocess.DEVNULL)
        subprocess.run(["docker", "rm", "-f", self.name], stdout=subprocess.DEVNULL)

    def close(self):
        self.down()
        subprocess.run(["docker", "volume", "rm", "-f", self.name], stdout=subprocess.DEVNULL)

    def box(self, user):
        m = imaplib.IMAP4_SSL("127.0.0.1", self.port, ssl_context=CTX)
        m.login(user, self.password)
        return m


def mail(subject, body="Hello from the test.", when=None, html=None, extra=b""):
    when = when or time.time()
    head = (f"From: Test Sender <sender@example.com>\r\nTo: me@test.local\r\nSubject: {subject}\r\n"
            f"Date: {email.utils.formatdate(when)}\r\nMessage-ID: {email.utils.make_msgid()}\r\nMIME-Version: 1.0\r\n")
    kind = "html" if html else "plain"
    return head.encode() + f"Content-Type: text/{kind}; charset=utf-8\r\n\r\n{html or body}\r\n".encode() + extra


def append(box, raw, folder="INBOX", when=None, flags=None):
    ok, info = box.append(folder, flags, imaplib.Time2Internaldate(when or time.time()), raw)
    assert ok == "OK", info


def append_many(box, folder, items):
    """Loads many messages with one command; items are (raw, when, flags)."""
    tag = box._new_tag()
    out = [tag + b" APPEND " + folder.encode()]
    for raw, when, flags in items:
        out.append(f" ({flags or ''}) {imaplib.Time2Internaldate(when)} {{{len(raw)}+}}\r\n".encode() + raw)
    box.send(b"".join(out) + b"\r\n")
    while not (line := box.readline()).startswith(tag):
        assert line, "server closed while loading mail"
    assert b" OK" in line, line


class Engine:
    running = []

    def __init__(self, name, env={}):
        self.env = env
        self.dir = WORK / name
        self.dir.mkdir()
        # Socket paths are limited to 107 characters, so this cannot live in the work folder.
        self.sock_path = f"{os.environ['XDG_RUNTIME_DIR']}/lorikeet-it-{os.getpid()}-{name}"
        self.events, self.replies, self.cv, self.n = [], {}, threading.Condition(), 0
        self.start()

    def start(self):
        # On some machines Dovecot now and then fails to announce new mail. A renewed connection picks it up.
        env = {**os.environ, "LORIKEET_TEST_IDLE": "8", "LORIKEET_DATA_DIR": str(self.dir), "LORIKEET_SOCKET": self.sock_path,
               "LORIKEET_NO_NOTIFY": "1", "LORIKEET_DOWNLOADS": str(self.dir), **self.env}
        self.log = open(self.dir / "log", "a")
        self.proc = subprocess.Popen([ENGINE], env=env, stderr=self.log)
        Engine.running.append(self.proc)
        for _ in range(200):
            try:
                self.sock = socket.socket(socket.AF_UNIX)
                self.sock.connect(self.sock_path)
                break
            except OSError:
                assert self.proc.poll() is None, "engine stopped:\n" + (self.dir / "log").read_text()
                time.sleep(0.01)
        threading.Thread(target=self.read, args=(self.sock.makefile(),), daemon=True).start()

    def stop(self):
        self.proc.kill()
        self.proc.wait()
        self.sock.close()

    def read(self, f):
        try:
            for line in f:
                o = json.loads(line)
                with self.cv:
                    if "id" in o and "event" not in o:
                        self.replies[o["id"]] = o
                    else:
                        self.events.append((time.perf_counter(), o))
                    self.cv.notify_all()
        except (OSError, ValueError):
            pass

    def ask(self, cmd, timeout=30, **q):
        self.n += 1
        n = self.n
        self.sock.sendall((json.dumps(dict(q, cmd=cmd, id=n)) + "\n").encode())
        with self.cv:
            assert self.cv.wait_for(lambda: n in self.replies, timeout), f"no reply to {cmd}"
            return self.replies.pop(n)

    def ok(self, cmd, **q):
        r = self.ask(cmd, **q)
        assert "ok" in r, r
        return r["ok"]

    def add(self, server, user, password=None, smtp=None, **q):
        if smtp is None:
            smtp = Engine.anyone.port
        return self.ask("add_account", kind="imap", name="Test Person", email=user, password=password or server.password,
                        host="127.0.0.1", port=server.port, smtpHost="127.0.0.1", smtpPort=smtp, **q)

    def find(self, subject, **q):
        return next((r for r in self.ok("list", **q) if r["subject"] == subject), None)

    def act(self, action, subject, **q):
        return self.ok("act", action=action, convs=[self.find(subject, folder=q.get("folder", -1))["conv"]], **q)["batch"]

    def state(self):
        return self.ok("state")["accounts"][0]["state"]

    def until(self, what, test, timeout=30):
        end = time.time() + timeout
        while time.time() < end:
            if got := test():
                return got
            time.sleep(0.02)
        raise AssertionError(f"timed out waiting until {what}\n" + (self.dir / "log").read_text()[-800:])

    def rss(self):
        t = Path(f"/proc/{self.proc.pid}/status").read_text()
        return int(t.split("VmRSS:")[1].split()[0]) // 1024


class Forgetful:
    """Stands in front of a mail server and holds back news of new mail until the client stops waiting for it."""

    def __init__(self, server):
        self.password, self.held, outer = server.password, 0, self
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(WORK / "smtp.crt", WORK / "smtp.key")  # made by the first Outgoing

        class Handler(socketserver.BaseRequestHandler):
            def handle(self):
                try:
                    client = ctx.wrap_socket(self.request, server_side=True)
                    back = CTX.wrap_socket(socket.create_connection(("127.0.0.1", server.port)))
                except OSError:
                    return
                idling, late, guard = [False], [], threading.Lock()

                def down():
                    try:
                        for line in back.makefile("rb"):
                            with guard:
                                if idling[0] and (b" EXISTS" in line or b" RECENT" in line):
                                    late.append(line)
                                    outer.held += 1
                                else:
                                    client.sendall(line)
                    except OSError:
                        pass
                    client.close()
                threading.Thread(target=down, daemon=True).start()
                try:
                    for line in client.makefile("rb"):
                        with guard:
                            idling[0] = line.rstrip().endswith(b" IDLE")
                            client.sendall(b"".join(late))
                            late.clear()
                        back.sendall(line)
                except OSError:
                    pass
                back.close()

        self.srv = socketserver.ThreadingTCPServer(("127.0.0.1", 0), Handler)
        self.srv.daemon_threads = True
        self.port = self.srv.server_address[1]
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()


def missed_news(server):
    """A server that forgets to announce new mail."""
    user, front = "missed@test.local", Forgetful(server)
    box = server.box(user)
    append(box, mail("Before"))
    e = Engine("missed", {"LORIKEET_TEST_IDLE": "3"})
    assert "ok" in e.add(front, user)
    e.until("the inbox is live", lambda: e.state() == "live" and e.find("Before"))
    time.sleep(1)
    for n in ("one", "two"):
        append(box, mail(n))
        e.until(f"message {n} turns up at the next renewal", lambda: e.find(n), 10)
    assert front.held > 0, "the announcements really were held back"
    e.stop()
    return "mail the server never announced turned up when the connection was renewed"


def everyday(server):
    """New mail, flags, deletion, big messages, attachments and leaving the server untouched."""
    user, box = "daily@test.local", server.box("daily@test.local")
    for i in range(30):
        append(box, mail(f"Old {i}", when=time.time() - 9000 + i), when=time.time() - 9000 + i)
    e = Engine("everyday")
    assert "error" in e.add(server, user, "wrong"), "a wrong password must be refused"
    assert e.ok("state")["accounts"] == [], "a refused account must not be saved"
    strict = Outgoing("other")
    said = e.add(server, user, smtp=strict.port)["error"]
    assert "Incoming mail works" in said and "refused" in said, said
    said = e.add(server, user, smtp=1)["error"]
    assert "outgoing" in said and "port 1" in said, said
    slow = Outgoing("")
    slow.slow = 1
    with cf.ThreadPoolExecutor() as ex:
        r = ex.submit(e.add, server, user, smtp=slow.port, attempt=7)
        time.sleep(0.4)
        e.ok("cancel_sign_in", attempt=7)
        assert "cancelled" in r.result(9)["error"]
    assert e.ok("state")["accounts"] == [], "a cancelled account must not be saved"
    assert not list(e.dir.glob("test-secret-*")), "and neither must its password"
    assert "ok" in e.add(server, user, attempt=8)
    e.until("the inbox is live", lambda: e.state() == "live")
    e.until("text is stored", lambda: len(r := e.ok("list")) == 30 and all(x["snippet"] for x in r))
    assert len(e.ok("list")) == 30

    times = []
    for i in range(15):
        subject = f"Push {i}"
        t = time.perf_counter()
        append(box, mail(subject))
        with e.cv:
            seen = lambda: [a for a, o in e.events if o["event"] == "new" and any(m["subject"] == subject for m in o["messages"])]
            assert e.cv.wait_for(seen, 20), "new mail was not pushed"
            times.append((seen()[0] - t) * 1000)
        time.sleep(random.uniform(0.2, 0.6))
    assert statistics.median(times) < 2000, f"new mail is pushed, not found later: {times}"
    news = [m["subject"] for _, o in e.events if o["event"] == "new" for m in o["messages"]]
    assert len(news) == len(set(news)) == 15, f"each new message is announced exactly once: {news}"

    top = e.ok("list")[0]
    box.select("INBOX")
    uid = box.uid("search", None, "ALL")[1][0].split()[-1].decode()
    row = lambda: next((r for r in e.ok("list") if r["id"] == top["id"]), None)
    box.uid("store", uid, "+FLAGS", r"(\Seen \Flagged)")
    e.until("read and star changes arrive", lambda: row()["seen"] and row()["flagged"], 10)
    box.uid("store", uid, "+FLAGS", r"(\Deleted)")
    box.expunge()
    e.until("a deletion arrives", lambda: row() is None, 10)
    e.until("a deleted message leaves search", lambda: not any(r["id"] == top["id"] for r in e.ok("search", query=top["subject"])), 15)

    data = os.urandom(1_500_000)
    raw = (b"From: a@b.c\r\nSubject: Big one\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=q\r\n\r\n--q\r\n"
           b"Content-Type: text/plain\r\n\r\nSee file\r\n--q\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; "
           b"filename=\"../../plan.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\n" + base64.encodebytes(data).replace(b"\n", b"\r\n") + b"--q--\r\n")
    append(box, raw)
    e.until("the big message is listed", lambda: e.ok("list")[0]["subject"] == "Big one")
    big = e.ok("list")[0]["id"]
    m = e.ok("message", message=big)
    assert m["text"].strip() == "See file" and m["files"][0]["size"] == len(data), m["files"]
    for _ in range(2):
        p = Path(e.ok("save", message=big, index=m["files"][0]["index"])["path"])
        assert p.parent == e.dir and p.read_bytes() == data, p

    before = sum(1 for r in e.ok("list") if not r["seen"])
    for r in e.ok("list"):
        e.ok("message", message=r["id"])
    box.select("INBOX", readonly=True)
    unseen = len(box.uid("search", None, "UNSEEN")[1][0].split())
    assert unseen == before == 45, f"reading must not change the server: {unseen}, {before}"
    late = Outgoing(starttls=True)
    assert "ok" in e.add(server, "alias@test.local", smtp=late.port, smtpStarttls=True, login=user), "a separate user name works"
    alias = next(a for a in e.ok("state")["accounts"] if a["email"] == "alias@test.local")
    assert alias["servers"]["login"] == user and alias["servers"]["smtpStarttls"] and not alias["servers"]["starttls"], alias
    e.until("the other name reaches the same mailbox", lambda: any(r["account"] == alias["id"] for r in e.ok("list")))
    e.stop()
    times.sort()
    return f"new mail reached the app in {statistics.median(times):.0f} ms (median), {times[-1]:.0f} ms (slowest of 15)"


def sign_in_sticks():
    """Restarts, a locked wallet, outages and a rejected password."""
    server = Server("auth")
    try:
        user, box = "stay@test.local", server.box("stay@test.local")
        append(box, mail("First"))
        e = Engine("auth")
        assert "ok" in e.add(server, user)
        e.until("live", lambda: e.state() == "live")
        e.stop()
        (e.dir / "wallet-locked").touch()
        e.start()
        e.until("it waits for the wallet", lambda: e.state() == "waiting")
        assert len(e.ok("list")) == 1, "saved mail works while the wallet is locked"
        (e.dir / "wallet-locked").unlink()
        e.ok("retry")
        e.until("it signs in by itself", lambda: e.state() == "live")

        server.down()
        e.until("it notices the outage", lambda: e.state() == "offline")
        server.up("right")
        append(server.box(user), mail("Sent during outage"))
        e.until("it reconnects and catches up", lambda: e.state() == "live" and len(e.ok("list")) == 2, 40)
        assert not any(a["state"] == "reconnect" for _, o in e.events if o["event"] == "state" for a in o["accounts"]), \
            "an outage must never ask for a sign-in"

        server.down()
        server.up("changed")
        e.until("a cancelled sign-in asks once", lambda: (e.ok("retry"), e.state() == "reconnect")[1], 60)
        assert len(e.ok("list")) == 2, "saved mail stays readable"
        assert "ok" in e.add(server, user)
        e.until("live again after signing in", lambda: e.state() == "live")
        assert len(e.ok("list")) == 2 and len(e.ok("state")["accounts"]) == 1
        e.stop()
        return "survived restart, locked wallet and outage without asking; asked once when the password was changed"
    finally:
        server.close()


BUILT_IN = "0f0f0f0f-1a2b-1a2b-1a2b-1a2b3c4d5e6f"


class Microsoft:
    """Stands in for Microsoft: the sign-in page, tokens, sending, and an inbox that only takes tokens."""

    def __init__(self, server, user):
        self.server, self.user, self.valid, self.refresh, self.n = server, user, {}, "", 0
        self.asked, self.contacts_allowed = [], False
        self.got, self.renewals, self.ended, self.busy, self.challenge, self.mailbox_off = [], 0, False, False, "", False
        Outgoing()  # makes the certificate
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(WORK / "smtp.crt", WORK / "smtp.key")
        me = self

        class Web(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                body = self.rfile.read(int(self.headers["Content-Length"]))
                code, out = me.tokens(dict(urllib.parse.parse_qsl(body.decode()))) if self.path.endswith("/token") else me.send(self.headers, body)
                raw = json.dumps(out).encode()
                self.send_response(code)
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def do_GET(self):
                me.asked.append(self.path)
                fine = me.valid.get(self.headers["Authorization"].removeprefix("Bearer ")) == "contacts"
                page = [{"displayName": "Zoe Adler", "emailAddresses": [{"address": "Zoe@adler.example"}]}, {"displayName": "No Mail", "emailAddresses": []}]
                more = {"@odata.nextLink": f"https://127.0.0.1:{me.web.server_port}/v1.0/me/contacts?$skip=2"}
                raw = json.dumps(dict({"value": page}, **more) if "skip" not in self.path else {"value": [{"displayName": "Yan", "emailAddresses": [{"address": "yan@x.example"}]}]}).encode()
                self.send_response(200 if fine else 403)
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def log_message(self, *_):
                pass

        class Imap(socketserver.BaseRequestHandler):
            def handle(self):
                try:
                    s = ctx.wrap_socket(self.request, server_side=True)
                    up = CTX.wrap_socket(socket.create_connection(("127.0.0.1", server.port)))
                    f, uf = s.makefile("rwb", 0), up.makefile("rwb", 0)
                    f.write(uf.readline())
                    tag, verb, kind, token = f.readline().decode().split()
                    assert (verb, kind) == ("AUTHENTICATE", "XOAUTH2")
                    who, bearer = base64.b64decode(token).decode().split("\x01")[:2]
                    if me.mailbox_off or who != f"user={user}" or me.valid.get(bearer.removeprefix("auth=Bearer ")) != "mail":
                        f.write(b"+ eyJzdGF0dXMiOiI0MDAifQ==\r\n")
                        assert f.readline() == b"\r\n"
                        f.write(f"{tag} NO AUTHENTICATE failed.\r\n".encode())
                        return
                    uf.write(f'{tag} LOGIN "{user}" "{server.password}"\r\n'.encode())

                    def pump(a, b):
                        try:
                            while d := a.recv(65536):
                                b.sendall(d)
                        except OSError:
                            pass
                        for x in (a, b):
                            try:
                                x.shutdown(socket.SHUT_RDWR)
                            except OSError:
                                pass
                    threading.Thread(target=pump, args=(s, up), daemon=True).start()
                    pump(up, s)
                except (OSError, ValueError):
                    pass
        self.web = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Web)
        self.web.socket = ctx.wrap_socket(self.web.socket, server_side=True)
        self.imap = socketserver.ThreadingTCPServer(("127.0.0.1", 0), Imap)
        self.imap.daemon_threads = True
        for s in (self.web, self.imap):
            threading.Thread(target=s.serve_forever, daemon=True).start()
        self.env = {"LORIKEET_TEST_APP_ID": BUILT_IN, "LORIKEET_TEST_MICROSOFT": f"https://127.0.0.1:{self.web.server_port}", "LORIKEET_TEST_OUTLOOK_IMAP": str(self.imap.server_address[1])}

    def tokens(self, q):
        assert "graph.microsoft.com" not in q["scope"] or "outlook.office.com" not in q["scope"], "one service per token"
        if q["grant_type"] == "authorization_code":
            proof = base64.urlsafe_b64encode(hashlib.sha256(q["code_verifier"].encode()).digest()).rstrip(b"=").decode()
            if q["code"] != "good/code" or proof != self.challenge:
                return 400, {"error": "invalid_grant", "error_description": "bad code"}
        else:
            self.renewals += 1
            if self.busy:
                return 503, {}
            if self.ended or q["refresh_token"] != self.refresh:
                return 400, {"error": "invalid_grant", "error_description": "AADSTS700082: expired"}
        if "Contacts" in q["scope"] and not self.contacts_allowed:
            return 400, {"error": "invalid_grant", "error_description": "AADSTS65001: no consent"}
        self.n += 1
        self.refresh = f"refresh-{self.n}"
        self.valid[f"access-{self.n}"] = "contacts" if "Contacts" in q["scope"] else "graph" if "graph" in q["scope"] else "mail"
        who = base64.urlsafe_b64encode(json.dumps({"email": self.user}).encode()).rstrip(b"=").decode()
        return 200, {"access_token": f"access-{self.n}", "refresh_token": self.refresh, "expires_in": 3600, "id_token": f"x.{who}.y"}

    def send(self, headers, body):
        if self.valid.get(headers["Authorization"].removeprefix("Bearer ")) != "graph":
            return 401, {}
        self.got.append(email.message_from_bytes(base64.b64decode(body, validate=True), policy=email.policy.default))
        return 202, {}

    def sign_in(self, e, answer="code=good%2Fcode", expect="", state=None, app="1a2b3c4d-1a2b-1a2b-1a2b-1a2b3c4d5e6f"):
        """Plays the browser: opens the page, then comes back to the app."""
        url = e.ok("microsoft_start", clientId=app, email=expect)["url"]
        q = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(url).query))
        assert q["client_id"] == (app or BUILT_IN)
        assert q["code_challenge_method"] == "S256" and "offline_access" in q["scope"]
        self.challenge = q["code_challenge"]
        with cf.ThreadPoolExecutor() as ex:
            result = ex.submit(e.ask, "add_account", kind="outlook", email=expect, name="Test Person")
            time.sleep(0.2)
            get = lambda query: urllib.request.urlopen(f"{q['redirect_uri']}/?{query}", timeout=5).read().decode()
            try:
                get("code=evil&state=wrong")
                raise AssertionError("a forged answer was accepted")
            except urllib.error.HTTPError as err:
                assert err.code == 404
            page = get(f"{answer}&state={q['state']}")
            assert "Lorikeet" in page and "good" not in page
            return result.result(30)


def outlook(server):
    """Sign in with Microsoft, renewal, sending, outages and a withdrawn sign-in."""
    user, box = "office@test.local", server.box("office@test.local")
    append(box, mail("Hello Outlook"))
    ms = Microsoft(server, user)
    e = Engine("outlook", ms.env)
    e.ok("save_settings", values={"undoSeconds": 0})
    assert "error" in e.ask("microsoft_start", clientId="nonsense")
    assert "allow" in ms.sign_in(e, "error=access_denied")["error"]
    assert "but this account is" in ms.sign_in(e, expect="someone@else.org")["error"]
    ms.mailbox_off = True
    assert "IMAP" in ms.sign_in(e)["error"], "it explains the switch in Outlook's settings"
    ms.mailbox_off = False
    assert not e.ok("state")["accounts"], "a failed sign-in adds nothing"
    e.ok("microsoft_start", clientId="1a2b3c4d-1a2b-1a2b-1a2b-1a2b3c4d5e6f")
    with cf.ThreadPoolExecutor() as ex:
        r = ex.submit(e.ask, "add_account", kind="outlook")
        time.sleep(0.2)
        e.ok("microsoft_cancel")
        assert "cancelled" in r.result(5)["error"]
    r = ms.sign_in(e, app="")
    assert "ok" in r, r
    s = e.ok("settings")
    assert s["microsoftReady"] and not s.get("microsoftAppId"), "nobody has to register anything"
    assert BUILT_IN in (e.dir / f"test-secret-{user}").read_text(), "renewals use the same ID"
    e.until("live", lambda: e.state() == "live" and e.find("Hello Outlook"))
    account = e.ok("state")["accounts"][0]["id"]
    append(box, mail("Pushed"))
    e.until("new mail is pushed", lambda: e.find("Pushed"), 5)
    e.act("read", "Hello Outlook")
    e.until("changes reach the server", lambda: "Seen" in on_server(box, "INBOX")["Hello Outlook"], 10)

    e.ok("send", draft={"account": account, "to": "bob@example.com", "bcc": "Hidden <hidden@example.com>", "subject": "Via Graph", "body": "hi"})
    e.until("it is sent", lambda: ms.got, 10)
    m = ms.got[0]
    assert m["Subject"] == "Via Graph" and m["To"].addresses[0].addr_spec == "bob@example.com" and "hidden@example.com" in m["Bcc"], m
    e.until("the outbox is empty", lambda: not e.ok("list", folder=-3), 10)

    url = e.ok("outlook_contacts", account=account)["url"]
    q = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(url).query))
    assert "Contacts.Read" in q["scope"] and q["login_hint"] == user, "reading contacts is asked for separately"
    ms.challenge = q["code_challenge"]
    with cf.ThreadPoolExecutor() as ex:
        r = ex.submit(e.ask, "outlook_contacts", account=account, finish=True)
        time.sleep(0.2)
        ms.contacts_allowed = True
        urllib.request.urlopen(f"{q['redirect_uri']}/?code=good%2Fcode&state={q['state']}", timeout=5).read()
        assert r.result(20)["ok"] == {"count": 2, "new": 2}, r.result()
    assert e.ok("contacts", typed="zoe") == [{"addr": "zoe@adler.example", "name": "Zoe Adler"}] and e.ok("contacts", typed="yan")
    assert e.ok("outlook_contacts", account=account)["new"] == 0, "the second time needs no browser"

    e.stop()
    ms.valid.clear()
    e.start()
    e.until("it renews by itself after a restart", lambda: e.state() == "live", 15)
    secret = (e.dir / f"test-secret-{user}").read_text()
    assert ms.refresh in secret and "access-" not in secret, "only the newest renewal token is kept"
    log = (e.dir / "log").read_text()
    assert "refresh-" not in log and "access-" not in log, "no tokens in the log"

    ms.busy = True
    e.stop()
    e.start()
    e.until("a Microsoft outage is only an outage", lambda: e.state() == "offline")
    for _ in range(5):
        e.ok("retry")
        time.sleep(0.2)
    assert e.state() != "reconnect"
    ms.busy = False
    e.until("back after the outage", lambda: (e.ok("retry"), e.state() == "live")[1], 20)
    e.stop()
    ms.ended = True
    e.start()
    e.until("a withdrawn sign-in asks once", lambda: (e.ok("retry"), e.state() == "reconnect")[1], 30)
    assert e.find("Pushed"), "saved mail stays readable"
    ms.ended = False
    assert "ok" in ms.sign_in(e, expect=user)
    e.until("live again", lambda: e.state() == "live")
    assert len(e.ok("state")["accounts"]) == 1 and len(ms.got) == 1
    e.stop()
    return "signed in through the browser, renewed by itself, sent once, and asked again only when Microsoft withdrew access"


def on_server(box, folder):
    ok, count = box.select(folder, readonly=True)
    if ok != "OK" or count == [b"0"]:
        return {}
    out = {}
    for part in box.fetch("1:*", "(FLAGS BODY.PEEK[HEADER.FIELDS (SUBJECT)])")[1]:
        if isinstance(part, tuple):
            out[part[1].decode().split(":", 1)[1].strip()] = part[0].decode()
    return out


def actions():
    """Archive, delete, spam, star, undo and snooze, online and offline."""
    server = Server("act")
    try:
        user, box = "act@test.local", server.box("act@test.local")
        box.create("Project")  # there is no Archive folder yet, so the first archive has to create it
        for n in ("arch", "undone", "bin", "junk", "star", "label", "off1", "off2", "nap", "last"):
            append(box, mail(n))
        e = Engine("actions")
        e.ok("save_settings", values={"undoSeconds": 1})
        assert "ok" in e.add(server, user)
        e.until("live with text", lambda: e.state() == "live" and len(r := e.ok("list")) == 10 and all(x["snippet"] for x in r))
        e.until("folders are known", lambda: any(f["name"] == "Project" for f in e.ok("folders")))
        old = e.find("arch")["id"]
        e.act("archive", "arch")
        assert not e.find("arch"), "it leaves the list at once"
        e.ok("save_settings", values={"undoSeconds": 20})
        b = e.act("trash", "undone")
        e.ok("undo", batch=b)
        assert e.find("undone"), "undo brings it back at once"
        e.ok("save_settings", values={"undoSeconds": 1})
        e.act("trash", "bin")
        e.act("spam", "junk")
        e.act("star", "star")
        e.act("read", "star")
        e.act("move", "label", dest=next(f["id"] for f in e.ok("folders") if f["name"] == "Project"))
        e.until("the server matches", lambda: "arch" in on_server(box, "Archive") and "bin" in on_server(box, "Trash")
                and "junk" in on_server(box, "Junk") and "label" in on_server(box, "Project"), 15)
        inbox = on_server(box, "INBOX")
        assert "undone" in inbox and not {"arch", "bin", "junk", "label"} & set(inbox), inbox
        assert "Seen" in inbox["star"] and "Flagged" in inbox["star"] and "Seen" not in inbox["last"], inbox
        archive = e.until("the new archive is listed", lambda: next((f["id"] for f in e.ok("folders") if f["role"] == "archive"), None), 10)
        e.until("the archive shows it", lambda: e.find("arch", folder=archive), 15)
        assert e.find("arch", folder=archive)["id"] == old, "a moved message keeps its text and identity"
        assert e.ask("undo", batch=b).get("error"), "undo reports when it is too late"
        e.act("inbox", "arch", folder=archive)
        e.until("it can come back", lambda: e.find("arch"), 15)

        server.down()
        e.until("offline", lambda: e.state() == "offline")
        e.act("archive", "off1")
        e.act("read", "off2")
        assert not e.find("off1") and e.find("off2")["seen"], "actions work offline"
        e.stop()
        e.start()
        assert not e.find("off1"), "waiting actions survive a restart"
        server.up("right")
        box = server.box(user)
        e.ok("retry")

        def caught_up():
            assert not e.find("off1"), "an archived message must not flash back"
            return e.state() == "live" and "off1" in on_server(box, "Archive") and "Seen" in on_server(box, "INBOX")["off2"]
        e.until("offline actions reach the server", caught_up, 45)

        e.ok("snooze", convs=[e.find("nap")["conv"]], until=int(time.time()) + 3)
        assert not e.find("nap") and e.find("nap", folder=-2)
        e.until("it wakes on top", lambda: e.ok("list")[0]["subject"] == "nap", 8)
        assert "nap" in on_server(box, "INBOX")
        e.stop()
        return "archive, delete, spam, move, star, undo and snooze all matched the server, including changes made offline"
    finally:
        server.close()


def folders(server):
    """Create, rename, nest, mark read, empty and delete folders; the server has to agree each time."""
    user, box = "folders@test.local", server.box("folders@test.local")
    for n in ("one", "two", "three"):
        append(box, mail(n))
    box.create("Trash")
    append_many(box, "Trash", [(mail(f"old {n}"), time.time() - n, None) for n in range(1200)])
    e = Engine("folders")
    e.ok("save_settings", values={"undoSeconds": 2})
    assert "ok" in e.add(server, user)
    e.until("live", lambda: e.state() == "live" and len(e.ok("list")) == 3)
    account = e.ok("state")["accounts"][0]
    assert account["separator"] in ("/", "."), account
    by = lambda name: next((f for f in e.ok("folders") if f["name"] == name), None)
    names = lambda: [f["name"] for f in e.ok("folders")]
    on_box = lambda: [l.decode().rsplit(" ", 1)[1].strip('"') for l in box.list()[1]]
    change = lambda cmd, **q: e.ask(cmd, account=account["id"], **q)
    sep = account["separator"]

    assert "ok" in change("create_folder", name="  Café & co ") and by("Café & co")
    assert "Caf&AOk- &- co" in "".join(l.decode() for l in box.list()[1])
    assert "ok" in change("create_folder", name="Inside", folder=by("Café & co")["id"])
    for bad in ("", " ", f"a{sep}b", "x*", "Trash"):
        assert "error" in change("create_folder", name=bad), bad
    assert "error" in change("rename_folder", folder=by("Trash")["id"], name="Bin"), "folders with a job stay"
    assert "error" in change("delete_folder", folder=by("Inbox")["id"])

    cafe = by("Café & co")["id"]
    e.act("move", "one", dest=cafe)
    assert "error" in change("delete_folder", folder=cafe), "not while mail is on its way or folders are inside"
    e.until("it moved", lambda: e.find("one", folder=cafe), 15)
    assert "ok" in change("rename_folder", folder=cafe, name="Work")
    assert by("Work")["id"] == cafe and by(f"Work{sep}Inside") and not by("Café & co"), names()
    assert e.find("one", folder=cafe), "mail stays in a renamed folder"
    assert {"Work", f"Work{sep}Inside"} <= set(on_box()), on_box()
    assert "inside" in change("delete_folder", folder=cafe)["error"]
    assert "ok" in change("delete_folder", folder=by(f"Work{sep}Inside")["id"])
    assert "ok" in change("delete_folder", folder=cafe), "a folder with mail"
    assert not by("Work") and "Work" not in on_box()
    trash = by("Trash")["id"]
    e.until("its mail is safe in Trash", lambda: e.find("one", folder=trash), 20)

    e.until("Trash is complete", lambda: by("Trash")["unread"] == 1201, 20)
    assert e.ok("read_all", folder=trash)["count"] == 1201 and by("Trash")["unread"] == 0
    e.until("the server knows it's read", lambda: box.select("Trash", readonly=True) and box.search(None, "UNSEEN")[1] == [b""], 20)
    assert "error" in e.ask("empty_folder", folder=by("Inbox")["id"])
    b = e.ok("empty_folder", folder=trash)["batch"]
    assert not e.ok("list", folder=trash)
    e.ok("undo", batch=b)
    assert len(e.ok("list", folder=trash, limit=2000)) == 1201, "undo brings it all back"
    e.ok("empty_folder", folder=trash)
    append(box, mail("late"), folder="Trash")
    e.until("the server emptied it", lambda: list(on_server(box, "Trash")) == ["late"], 20)
    assert sorted(on_server(box, "INBOX")) == ["three", "two"], "nothing else was touched"
    append(box, mail("checked"), folder="Trash")
    e.ok("check")
    e.until("asking finds mail in other folders", lambda: e.find("checked", folder=trash), 20)
    e.stop()
    return "created, renamed, nested and deleted folders; emptied 1,201 messages with undo; mail in a deleted folder went to Trash"


def sending(server):
    """Send, undo, reply, attachments, refusals and dropped connections."""
    out = Outgoing()
    user, box = "send@test.local", server.box("send@test.local")
    append(box, mail("Dinner?").replace(b"To: me@test.local", b"To: send@test.local, Ann <ann@example.com>\r\n"
                                       b"List-Unsubscribe: <mailto:off@list.example?subject=stop>"))
    e = Engine("sending")
    e.ok("save_settings", values={"undoSeconds": 1})
    assert "ok" in e.add(server, user, smtp=out.port)
    e.until("live", lambda: e.state() == "live" and e.find("Dinner?"))
    account = e.ok("state")["accounts"][0]["id"]
    draft = lambda **d: dict({"account": account, "to": "bob@example.com", "subject": "x", "body": "hi"}, **d)

    assert "error" in e.ask("send", draft=draft(to="bob"))
    r = e.ok("send", draft=draft(subject="taken back"))
    e.ok("cancel_send", draftId=r["draftId"])
    assert "error" in e.ask("send", draft=draft(to="")), "no recipient"

    note = e.dir / "note.txt"
    note.write_text("file text")
    full = dict(subject="With file", to="Bob <bob@example.com>", bcc="hidden@example.com", body="Hello **Bob**\n.dot line\ncafé")
    d = e.ok("save_draft", draft=draft(files=[str(note)], **full))
    note.write_text("changed later")
    e.ok("send", draftId=d["draftId"], draft=draft(files=d["files"], **full))
    e.until("it is sent", lambda: "With file" in out.subjects(), 10)
    rcpt, m, raw = out.got[0]
    assert rcpt == ["bob@example.com", "hidden@example.com"] and b"hidden@" not in raw
    text = m.get_body(("plain",)).get_content()
    assert "\n.dot line" in text.replace("\r", "") and "café" in text and "<b>Bob</b>" in m.get_body(("html",)).get_content()
    assert [a.get_content() for a in m.iter_attachments()] == ["file text"]
    assert m["From"] == "Test Person <send@test.local>", m["From"]
    e.until("a copy is in Sent", lambda: "With file" in on_server(box, "Sent"), 10)
    assert not (e.dir / "outbox" / str(d["draftId"])).exists(), "sent attachments are cleaned up"

    r = e.ok("reply", message=e.find("Dinner?")["id"], mode="all")["draft"]
    assert "sender@example.com" in r["to"] and "ann@example.com" in r["cc"] and user not in r["cc"], r
    assert r["subject"] == "Re: Dinner?" and "> Hello from the test." in r["quote"] and r["body"] == "", r
    e.ok("send", draft=r)
    e.until("the reply is sent", lambda: "Re: Dinner?" in out.subjects(), 10)
    assert out.got[-1][1]["In-Reply-To"] in out.got[-1][1]["References"]
    e.until("the reply joins its conversation", lambda: e.find("Dinner?")["count"] == 2, 15)
    e.until("people you write to are suggested", lambda: e.ok("contacts", typed="bo")[:1] and e.ok("contacts", typed="bo")[0]["addr"] == "bob@example.com", 10)

    e.ok("send", draft=draft(subject="refused", to="refused@example.com"))
    outbox = lambda s: e.find(s, folder=-3)
    e.until("a refusal is reported", lambda: (outbox("refused") or {}).get("state") == "failed", 10)
    out.mode = "drop-late"
    e.ok("send", draft=draft(subject="maybe"))
    e.until("an uncertain send is flagged", lambda: (outbox("maybe") or {}).get("state") == "unsure", 10)
    out.mode = "drop-early"
    e.ok("send", draft=draft(subject="retry me"))
    e.until("a dropped connection is retried", lambda: "retry me" in out.subjects(), 30)
    e.ok("unsubscribe", message=e.find("Dinner?")["id"])
    e.until("unsubscribing by mail works", lambda: "stop" in out.subjects(), 10)
    time.sleep(2)
    got = out.subjects()
    assert sorted(got) == sorted(["With file", "Re: Dinner?", "maybe", "retry me", "stop"]), f"each message goes out once: {got}"
    e.stop()
    return "sent, undone, replied, retried and refused correctly; nothing was sent twice"


def big_mailbox(server):
    """Speed with a large mailbox."""
    user = "big@test.local"
    server.box(user).create("Archive")
    e = Engine("big")
    now, rng = time.time(), random.Random(1)
    lots = {"INBOX": [], "Archive": []}
    for i in range(BIG):
        when = now - 600 - i * 300
        text = " ".join(rng.choices(WORDS, k=60)) + (" needleword" if i % 1000 == 1 else "")
        raw = mail(f"{rng.choice(WORDS)} {rng.choice(WORDS)} {i}", text, when)
        lots["INBOX" if i % 2 else "Archive"].append((raw, when, r"\Seen" if i % 5 else None))

    def seed(folder):
        box = server.box(user)
        for i in range(0, len(lots[folder]), 500):
            append_many(box, folder, lots[folder][i:i + 500])
    a = time.perf_counter()
    with cf.ThreadPoolExecutor(2) as ex:
        list(ex.map(seed, lots))
    print(f"      (loaded {BIG} test messages in {time.perf_counter() - a:.0f} s)", flush=True)
    t = time.perf_counter()
    assert "ok" in e.add(server, user)
    e.until("first page", lambda: len(e.ok("list", limit=100)) == 100)
    first = time.perf_counter() - t
    e.until("all inbox headers", lambda: e.state() == "live", 60)
    inbox = time.perf_counter() - t
    e.until("text is searchable", lambda: len(e.ok("search", query="needleword")) == BIG // 1000, 90)

    def timed(cmd, **q):
        out = []
        for _ in range(30):
            a = time.perf_counter()
            e.ok(cmd, **q)
            out.append((time.perf_counter() - a) * 1000)
        return statistics.median(out)
    page, common, rare = timed("list", limit=100), timed("search", query="inv gard"), timed("search", query="needleword")
    seen, before = set(), {}
    while rows := e.ok("list", limit=1000, **before):
        seen |= {r["id"] for r in rows}
        before = {"beforeDate": rows[-1]["date"], "beforeId": rows[-1]["id"]}
    assert len(seen) == BIG // 2, f"paging reaches every message once: {len(seen)}"
    rss = e.rss()
    e.stop()
    t = time.perf_counter()
    e.start()
    e.ok("list", limit=100)
    cold = (time.perf_counter() - t) * 1000
    e.stop()
    return (f"{BIG} messages: first page after {first:.1f} s, whole inbox list after {inbox:.1f} s; page {page:.1f} ms, "
            f"search {rare:.1f} to {common:.1f} ms, restart to list {cold:.0f} ms, memory {rss} MB")


def window(server):
    """Drives the real window off screen: keys, search, paging, and what an email can leak."""
    hits = []

    class Tracker(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            hits.append(self.path)
            self.send_response(200)
            self.send_header("Content-Type", "image/svg+xml")
            self.end_headers()
            self.wfile.write(b'<svg xmlns="http://www.w3.org/2000/svg" width="560" height="90"><rect width="560" height="90" fill="#1f6f78"/></svg>')

        def log_message(self, *_):
            pass
    web = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Tracker)
    threading.Thread(target=web.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{web.server_port}"
    hostile = (f"<html><head><meta http-equiv=refresh content='0;url={base}/refresh'><link rel=stylesheet href='{base}/css'>"
               f"<link rel=prefetch href='{base}/prefetch'><style>@import url('{base}/import');"
               f"@font-face{{font-family:x;src:url('{base}/font')}}p{{font-family:x}}</style></head>"
               f"<body background='{base}/bg'><img src='{base}/pixel.png' width=560><h2>Your December order is on its way</h2>"
               f"<p>Thanks for shopping with us. Your parcel should arrive on Tuesday.</p><p><a href='https://example.com'>Track your parcel</a></p>"
               f"<script>document.body.innerHTML='SCRIPT RAN';fetch('{base}/fetch')</script><iframe src='{base}/frame'></iframe>"
               f"<form action='{base}/form'><input autofocus onfocus=\"location='{base}/js'\"></form></body></html>")
    user, now = "window@test.local", time.time()
    box = server.box(user)
    people = [("Priya Nair", "Lunch on Friday?"), ("Harbour Dental", "Your appointment is confirmed"), ("Sam Okafor", "Notes from the design review"),
              ("City Library", "Two items are due soon"), ("Mei Tanaka", "Re: photos from the coast"), ("Northline Energy", "Your December statement")]
    box.create("Receipts")
    # A narrow column beside a greedy one, as in GitHub's mail. The window test measures the icon.
    hostile += ('<table style="width:100%"><tr><th style="width:24px">Status</th><th style="width:100%">Job</th></tr><tr><td><img width="24" height="24" src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z/AfAAQAAf8iCjrwAAAAAElFTkSuQmCC"></td><td>Build</td></tr></table>')
    items = []
    for i in range(260):
        who, what = people[i % 6]
        when = now - 4000 - i * 7000
        raw = mail(what if i < 6 else f"{what} ({i})", "Hi there,\r\n\r\nJust following up on this. Let me know what suits you and I'll book it in.\r\n\r\nThanks!", when)
        items.append((raw.replace(b"Test Sender <sender@", f"{who} <{who.split()[0].lower()}@".encode()), when, r"\Seen" if i > 3 else None))
    append_many(box, "INBOX", items)
    chat = [("Lena Ortiz", "Weekend plans", "Shall we take the ferry on Saturday? The weather looks good."),
            ("Tom Reyes", "Re: Weekend plans", "Yes! The 9:30 one. Can you book the tickets by Thursday?"),
            ("Lena Ortiz", "Re: Weekend plans", "Happy to. Please bring the picnic rug, and tell me if Ana is coming.")]
    for n, (who, what, text) in enumerate(chat):
        raw = mail(what, text, now - 900 + n * 200).replace(b"Test Sender <sender@", f"{who} <{who.split()[0].lower()}@".encode())
        head, rest = raw.split(b"Message-ID: ", 1)
        ids = b"Message-ID: <w%d@x>\r\n" % n + (b"References: " + b" ".join(b"<w%d@x>" % i for i in range(n)) + b"\r\n" if n else b"")
        append(box, head + ids + rest.split(b"\r\n", 1)[1], when=now - 900 + n * 200)
    append(box, mail("Your order has shipped", html=hostile, when=now).replace(b"Test Sender", b"Corner Store").replace(
        b"To: me@test.local", b"To: me@test.local, " + b",\r\n ".join(b"Person %d <person%d@example.org>" % (i, i) for i in range(40))), when=now)
    out = Outgoing()
    e = Engine("window", {"LORIKEET_TEST_APP_ID": BUILT_IN})
    e.ok("save_settings", values={"undoSeconds": 3, "templates": [{"name": "ty", "text": "Thank you, talk soon."}]})
    assert "ok" in e.add(server, user, smtp=out.port)
    e.until("text is stored", lambda: len(r := e.ok("list")) == 100 and all(x["snippet"] for x in r))
    shots = Path(os.environ.get("LORIKEET_SHOTS", e.dir))
    env = dict(os.environ, LORIKEET_SOCKET=e.sock_path, QT_QPA_PLATFORM="offscreen", QT_QUICK_BACKEND="software",
               QTWEBENGINE_CHROMIUM_FLAGS="--disable-gpu", QT_FORCE_STDERR_LOGGING="1", LORIKEET_SHOTS=str(shots), XDG_STATE_HOME=str(e.dir / "state"))
    p = subprocess.Popen([ROOT / "ui/build-test/ui-test"], env=env, stdout=subprocess.PIPE, stderr=open(e.dir / "ui.log", "w"), text=True)
    timer = threading.Timer(120, p.kill)
    timer.start()
    said = []
    for line in p.stdout:
        said.append(line.strip())
        if line.startswith("BLOCKED"):
            blocked = list(hits)
        if line.startswith("OUTAGE"):
            e.stop()
            time.sleep(4)
            e.start()
        if line.startswith("ACCOUNTS"):
            news = mail("Second hello", "Hello from the other account. " * 30, time.time() + 5).replace(b"Subject:", b"List-Unsubscribe: <https://127.0.0.1/none>\r\nSubject:", 1)
            append(server.box("second@test.local"), news, when=time.time() + 5)
            assert "ok" in e.add(server, "second@test.local")
            spare = Server("spare")
            try:
                assert "ok" in e.add(spare, "third@test.local")
                time.sleep(2)
            finally:
                spare.close()
    timer.cancel()
    log = "\n".join(l for l in (e.dir / "ui.log").read_text().splitlines() if ".qml" in l or "qml:" in l or "rror" in l and "js:" not in l and "Fontconfig" not in l)
    assert p.wait() == 0, "\n".join(said) + "\n" + log
    saved = "".join(f.read_text() for f in (e.dir / "state").rglob("window.ini"))
    assert "width=820" in saved and "folders=" in saved, f"the window size is remembered: {saved}"
    assert blocked == [], f"an unopened gate leaked: {blocked}"
    assert set(hits) <= {"/pixel.png", "/bg"} and "/pixel.png" in hits, f"only images may load after asking: {hits}"
    # Qt 6.8 complains about pictures in the text although it shows them.
    bad = [l for l in log.splitlines() if ".qml" in l and "Cannot read resource" not in l]
    assert not bad, "\n".join(bad)
    e.until("the message written in the window is sent", lambda: "From the window" in out.subjects(), 10)
    assert box.select("Bills")[0] == "OK", "the folder was renamed on the server"
    page = out.got[0][1].get_body(("html",)).get_content()
    assert "<b>bold</b> plain <i>leaning</i>" in page and "<li>inner</li>" in page, page
    parts = list(out.got[0][1].walk())
    picture = [p for p in parts if p.get_content_type() == "image/png"]
    assert len(picture) == 1 and "cid:" + picture[0]["Content-ID"].strip("<>") in page and picture[0].get_content().startswith(b"\x89PNG"), page
    assert [p.get_content().strip() for p in parts if (p.get_filename() or "").startswith("lorikeet-")] == ["hello"]
    assert "Thank you, talk soon." in out.got[0][1].get_body(("plain",)).get_content()
    e.stop()
    return "; ".join(s for s in said if not s.startswith("BLOCKED"))


def rc4(key, data):
    s, j, out = list(range(256)), 0, bytearray()
    for i in range(256):
        j = (j + s[i] + key[i % len(key)]) % 256
        s[i], s[j] = s[j], s[i]
    i = j = 0
    for b in data:
        i = (i + 1) % 256
        j = (j + s[i]) % 256
        s[i], s[j] = s[j], s[i]
        out.append(b ^ s[(s[i] + s[j]) % 256])
    return bytes(out)


def pdf_file(password=b"", extra=b""):
    """Three pages, each filled with its own colour, with anything extra drawn first."""
    md5 = lambda b: hashlib.md5(b).digest()
    fill = bytes.fromhex("28bf4e5e4e758a4164004e56fffa01082e2e00b6d0683e802f0ca9fe6453697a")
    owner = rc4(md5(fill)[:5], (password + fill)[:32])
    key = md5((password + fill)[:32] + owner + b"\xfc\xff\xff\xff" + b"0123456789abcdef")[:5]
    parts = [b"<</Type/Catalog/Pages 2 0 R>>", b"<</Type/Pages/Kids[3 0 R 5 0 R 7 0 R]/Count 3>>"]
    for i, colour in enumerate((b"0 0.6 0.2", b"0.8 0.2 0", b"0.4 0 0.6")):
        draw = extra + colour + b" rg 0 0 595 842 re f"
        if password:
            draw = rc4(md5(key + bytes([4 + 2 * i, 0, 0, 0, 0]))[:10], draw)
        parts += [b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents %d 0 R>>" % (4 + 2 * i),
                  b"<</Length %d>>stream\n%s\nendstream" % (len(draw), draw)]
    if password:
        parts.append(b"<</Filter/Standard/V 1/R 2/P -4/O<%s>/U<%s>>>" % (owner.hex().encode(), rc4(key, fill).hex().encode()))
    lock = b"/Encrypt 9 0 R/ID[<%s><%s>]" % ((b"0123456789abcdef".hex().encode(),) * 2) if password else b""
    out, at = b"%PDF-1.4\n", []
    for i, p in enumerate(parts):
        at.append(len(out))
        out += b"%d 0 obj%s endobj\n" % (i + 1, p)
    table = b"".join(b"%010d 00000 n \n" % a for a in at)
    return out + b"xref\n0 %d\n0000000000 65535 f \n%strailer<</Size %d/Root 1 0 R%s>>\nstartxref\n%d\n%%%%EOF" % (len(at) + 1, table, len(at) + 1, lock, len(out))


def window_new(server):
    """The newer parts of the window, in a process of its own."""
    user, now = "new@test.local", time.time()
    box = server.box(user)
    box.create("Receipts")
    names = [("Lena Ortiz", f"Note {i}") for i in range(5)] + [("Priya Nair", "Chatter")]
    for i, (who, what) in enumerate(names):
        append(box, mail(what, "Nothing special.", now - 9000 - i * 60).replace(b"Test Sender <sender@", f"{who} <{who.split()[0].lower()}@".encode()), when=now - 9000 - i * 60, flags=r"(\Seen)")
    append(box, mail("Plain words", "A needle here, and see (https://example.org/a_b).\r\n" + "Another line of text.\r\n" * 80 + "The second Needle.", now - 8000), when=now - 8000, flags=r"(\Seen)")
    append(box, mail("Long page", html="<p>First line</p>" + "<p>More to read</p>" * 60 + "<p>Last line</p>", when=now - 8500), when=now - 8500, flags=r"(\Seen)")
    from email.message import EmailMessage
    m = EmailMessage()
    m["Subject"], m["From"], m["To"], m["Message-ID"], m["Date"] = "Files for you", "Sam Okafor <sam@example.com>", user, "<files@x>", email.utils.formatdate(now - 100)
    m.set_content("paint")
    m.add_alternative("<h2>Paint colours</h2><p>The paint is dry. More paint is coming.</p>", subtype="html")
    m.add_attachment("remember the milk", filename="notes.txt", cte="base64")
    import struct
    import zlib
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 300, 200, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress((b"\0" + b"\x00\x66\xcc" * 300) * 200)) + chunk(b"IEND", b"")
    m.add_attachment(png, maintype="image", subtype="png", filename="sky.png")
    m.add_attachment(b"#!/bin/sh\necho hi\n", maintype="application", subtype="x-sh", filename="setup.sh")
    # Named as a PDF but labelled as plain data, as many companies send them.
    m.add_attachment(pdf_file(), maintype="application", subtype="octet-stream", filename="bill #1.pdf")
    m.add_attachment(pdf_file(b"open"), maintype="application", subtype="pdf", filename="locked.pdf")
    m.add_attachment(b"%PDF-1.4 cut short", maintype="application", subtype="pdf", filename="broken.pdf")
    append(box, m.as_bytes(policy=email.policy.SMTP), when=now - 100)
    bad = mail("Your account is locked", html="<p>Sign in: <a href='https://evil.example/login'>www.mybank.com</a> or <a href='https://example.org/ok'>example.org</a></p>", when=now - 200)
    append(box, b"Authentication-Results: mx.test.local; dmarc=fail header.from=example.com\r\n" + bad, when=now - 200)
    shop = mail("Shop news", html="<p>Sale</p><img src='http://127.0.0.1:9/x.png'>", when=now - 300).replace(b"Test Sender <sender@", b"Corner Shop <news@")
    append(box, shop, when=now - 300)
    ics = ("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:walk@x\r\nSUMMARY:Harbour walk\r\nLOCATION:Circular Quay\r\n"
           "DTSTART;TZID=AUS Eastern Standard Time:20270105T120000\r\nDTEND;TZID=AUS Eastern Standard Time:20270105T133000\r\n"
           f"ORGANIZER;CN=Lena Ortiz:mailto:lena@example.com\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:{user}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
    i = EmailMessage()
    i["Subject"], i["From"], i["To"], i["Message-ID"], i["Date"] = "Invitation: Harbour walk", "Lena Ortiz <lena@example.com>", user, "<walk@x>", email.utils.formatdate(now - 400)
    i.set_content("Shall we walk?")
    i.add_alternative(ics, subtype="calendar", params={"method": "REQUEST"})
    append(box, i.as_bytes(policy=email.policy.SMTP), when=now - 400)
    out = Outgoing()
    saves = WORK / "new-downloads"
    saves.mkdir()
    e = Engine("windownew", {"LORIKEET_DOWNLOADS": str(saves)})
    e.ok("save_settings", values={"undoSeconds": 3, "syncDrafts": False})
    assert "ok" in e.add(server, user, smtp=out.port)
    e.until("text is stored", lambda: len(r := e.ok("list")) == 12 and all(x["snippet"] for x in r))
    append(box, mail("Newest", "Last one in.", now), when=now)
    e.until("all of it", lambda: len(e.ok("list")) == 13)
    shots = Path(os.environ.get("LORIKEET_SHOTS", e.dir))
    # Slow to draw, for closing it halfway.
    slow = b"".join(b"%d %d m %d %d %d %d %d %d c f\n" % tuple(random.randrange(800) for _ in range(8)) for _ in range(3000))
    (WORK / "slow.pdf").write_bytes(pdf_file(extra=slow))
    fake = WORK / "fake-bin"
    fake.mkdir()
    (fake / "xdg-open").write_text('#!/bin/sh\necho "$1" >> "$LORIKEET_OPENED"\n')
    (fake / "xdg-open").chmod(0o755)
    env = dict(os.environ, LORIKEET_SOCKET=e.sock_path, QT_QPA_PLATFORM="offscreen", QT_QUICK_BACKEND="software", LORIKEET_PART="new", LORIKEET_DOWNLOADS=str(saves),
               PATH=f"{fake}:{os.environ['PATH']}", LORIKEET_OPENED=str(WORK / "opened"), LORIKEET_SLOW_PDF=str(WORK / "slow.pdf"),
               QTWEBENGINE_CHROMIUM_FLAGS="--disable-gpu", QT_FORCE_STDERR_LOGGING="1", LORIKEET_SHOTS=str(shots), XDG_STATE_HOME=str(e.dir / "state"),
               DBUS_SESSION_BUS_ADDRESS="unix:path=/nonexistent", LC_ALL="en_AU.UTF-8", TZ="Australia/Sydney")
    p = subprocess.run([ROOT / "ui/build-test/ui-test"], env=env, capture_output=True, text=True, timeout=110)
    log = "\n".join(l for l in p.stderr.splitlines() if ".qml" in l)
    assert p.returncode == 0 and not log, p.stdout + "\n" + log
    e.until("the answer goes out", lambda: "Accepted: Harbour walk" in out.subjects(), 15)
    answer = next(g[1] for g in out.got if g[1]["Subject"].startswith("Accepted"))
    assert len(out.subjects()) == 1 and any("PARTSTAT=ACCEPTED" in part.get_content() for part in answer.walk() if part.get_content_type() == "text/calendar"), answer
    e.stop()
    return p.stdout.strip().splitlines()[-1]


def keeping():
    """How much stays on this PC, saved attachments, and the order of accounts."""
    server = Server("keep")
    try:
        user, box, now, day = "keep@test.local", server.box("keep@test.local"), time.time(), 86400
        file = os.urandom(1_400_000)
        with_file = (b"From: a@b.c\r\nSubject: Has a file\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=q\r\n\r\n--q\r\n"
                     b"Content-Type: text/plain\r\n\r\nzebrafile inside\r\n--q\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; "
                     b"filename=plan.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\n" + base64.encodebytes(file).replace(b"\n", b"\r\n") + b"--q--\r\n")
        for i, age in enumerate((1, 30, 200, 300, 700, 900)):
            append(box, mail(f"Age {age}", f"zebra{age} " * 300, now - age * day), when=now - age * day)
        append(box, with_file, when=now - 2 * day)
        e = Engine("keep", {"LORIKEET_TEST_DAILY": "5000000"})
        assert "ok" in e.add(server, user)
        me = e.ok("state")["accounts"][0]["id"]
        store = lambda: e.ok("storage", account=me)
        found = lambda word: len(e.ok("search", query=word))
        e.until("small messages are saved", lambda: store()["withText"] == 6 and store()["left"] == 0)
        assert store()["messages"] == 7 and store()["files"] == 0 and found("zebra900") == 1 and found("zebrafile") == 0, store()
        full = store()["textBytes"]

        e.ok("keep", account=me, keep="3months")
        e.until("old text is cleared", lambda: store()["withText"] == 2)
        assert store()["textBytes"] < full / 2 and found("zebra900") == 0 and found("Age 900") == 1, "old mail stays listed and findable by subject"
        old = e.find("Age 900")["id"]
        assert "zebra900" in e.ok("message", message=old)["text"], "old mail still opens"
        e.ok("keep", account=me, keep="year")
        e.until("a year is filled in again", lambda: found("zebra300") == 1 and store()["left"] == 0)
        assert found("zebra900") == 0, "beyond a year is cleared"

        e.ok("keep", account=me, keep="all", files=True)
        e.until("everything is saved", lambda: store()["withText"] == 7 and store()["files"] == 1 and store()["left"] == 0)
        assert store()["fileBytes"] > 1_400_000 and found("zebrafile") == 1 and found("zebra900") == 1
        assert (e.dir / "mail").stat().st_mode & 0o77 == 0
        server.down()
        e.until("offline", lambda: e.state() == "offline")
        big = e.find("Has a file")["id"]
        at = e.ok("message", message=big)["files"][0]["index"]
        assert Path(e.ok("save", message=big, index=at)["path"]).read_bytes() == file, "a saved attachment opens offline"
        e.ok("keep", account=me, files=False)
        e.until("saved attachments are cleared", lambda: store()["files"] == 0)
        assert store()["withText"] == 7, "without losing the text"
        server.up("right")
        e.until("back", lambda: (e.ok("retry"), e.state() == "live")[1], 40)

        with_limit = [append(server.box(user), with_file.replace(b"Has a file", b"File %d" % i), when=now - 3 * day) for i in range(6)]
        e.ok("check")
        e.until("catching up stops at the daily limit", lambda: store()["tomorrow"] and 0 < store()["left"] < len(with_limit))

        for n in ("b", "c"):
            assert "ok" in e.add(server, f"{n}@test.local")
        order = lambda: [a["email"][0] for a in e.ok("state")["accounts"]]
        ids = {a["email"][0]: a["id"] for a in e.ok("state")["accounts"]}
        assert order() == ["k", "b", "c"]
        e.ok("save_settings", values={"accountOrder": [ids["c"], ids["k"]]})
        assert order() == ["c", "k", "b"], "an account that was never moved goes last"
        assert any(o["event"] == "state" and [a["id"] for a in o["accounts"]][0] == ids["c"] for _, o in e.events), "the window hears about it"
        e.ok("keep", account=ids["b"], keep="all", files=True)
        e.ok("remove_account", account=ids["b"])
        assert str(ids["b"]) not in e.ok("settings")["keep"], "a removed account leaves no choices behind"
        e.stop()
        e.start()
        assert order() == ["c", "k"], "the order is remembered"
        e.stop()
        return "3 months, a year and everything; old text cleared and fetched again; attachments offline; daily limit; account order"
    finally:
        server.close()


def sorting(server):
    """Rules, blocked senders, muted and pinned conversations, and the folders they end up in."""
    user, box = "sorting@test.local", server.box("sorting@test.local")
    for f in ("Bills", "Junk", "Archive"):
        box.create(f)
    from_ = lambda who, raw: raw.replace(b"sender@example.com", who.encode())
    first = mail("Old thread").replace(b"Message-ID: ", b"Message-ID: <t1@x>\r\nX-Old: ")
    append(box, first, when=time.time() - 900)
    append(box, from_("pest@spam.example", mail("Earlier pest")))
    append(box, mail("Plain"), when=time.time() - 9000)
    e = Engine("sorting")
    e.ok("save_settings", values={"undoSeconds": 0})
    assert "ok" in e.add(server, user)
    e.until("live", lambda: e.state() == "live" and len(e.ok("list")) == 3 and len(e.ok("folders")) >= 4)
    account = e.ok("state")["accounts"][0]["id"]
    news = lambda: [m["subject"] for _, o in e.events if o.get("event") == "new" for m in o["messages"]]

    e.ok("save_settings", values={"rules": [
        {"field": "subject", "text": "invoice", "action": "move", "folder": "Bills", "account": account},
        {"field": "from", "text": "boss@", "action": "star"}, {"field": "from", "text": "robot@", "action": "read"}]})
    r = e.ok("block", addr="Pest@spam.example")
    assert r["convs"] and not e.find("Earlier pest"), "what they sent before goes too"
    assert "error" in e.ask("block", addr=user), "nobody can block themselves"
    e.ok("mute", convs=[e.find("Old thread")["conv"]])
    for raw in (from_("pest@spam.example", mail("Win a prize")), mail("Your INVOICE 12"), from_("boss@work.example", mail("Meeting")),
                from_("robot@ci.example", mail("Build done")), mail("Re: Old thread").replace(b"MIME-Version", b"References: <t1@x>\r\nMIME-Version"), mail("Hello there")):
        append(box, raw)
    e.until("mail is sorted on the server", lambda: "Win a prize" in on_server(box, "Junk") and "Earlier pest" in on_server(box, "Junk")
            and "Your INVOICE 12" in on_server(box, "Bills") and "Re: Old thread" in on_server(box, "Archive"), 25)
    e.until("flags too", lambda: "Flagged" in on_server(box, "INBOX").get("Meeting", "") and "Seen" in on_server(box, "INBOX").get("Build done", ""), 15)
    assert set(on_server(box, "INBOX")) == {"Old thread", "Plain", "Meeting", "Build done", "Hello there"}, on_server(box, "INBOX")
    e.until("the rest is announced", lambda: "Hello there" in news(), 10)
    assert not {"Win a prize", "Build done", "Re: Old thread"} & set(news()), news()

    e.ok("pin", convs=[e.find("Plain")["conv"]])
    top = e.ok("list")[0]
    assert top["subject"] == "Plain" and top["pinned"], "pinned stays on top of newer mail"
    e.ok("pin", convs=[top["conv"]], on=False)
    assert e.ok("list")[-1]["subject"] == "Plain"
    e.ok("save_settings", values={"rules": [{"field": "subject", "text": "plain", "action": "archive"}]})
    assert e.ok("run_rules")["count"] == 1 and not e.find("Plain")
    e.ok("rename_folder", account=account, folder=next(f["id"] for f in e.ok("folders") if f["name"] == "Bills"), name="Money")
    e.stop()
    return "rules, blocking and muting sorted new mail on the server without announcing it; pins stayed on top"


def syncing_drafts(server):
    """Drafts reach the server, follow changes from elsewhere, and leave when they are sent or deleted."""
    out = Outgoing()
    user, box = "drafts@test.local", server.box("drafts@test.local")
    append(box, mail("Hi"))
    box.create("Drafts")
    e = Engine("drafts")
    e.ok("save_settings", values={"undoSeconds": 0})
    assert "ok" in e.add(server, user, smtp=out.port)
    e.until("live", lambda: e.state() == "live" and e.find("Hi") and any(f["role"] == "drafts" for f in e.ok("folders")))
    account = e.ok("state")["accounts"][0]["id"]
    folder = next(f["id"] for f in e.ok("folders") if f["role"] == "drafts")
    e.ok("save_settings", values={"aliases": {str(account): [{"name": "The Shop", "addr": "shop@test.local"}]}})
    note = e.dir / "note.txt"
    note.write_text("file text")
    d = {"account": account, "from": "shop@test.local", "to": "bob@example.com", "bcc": "z@example.com", "subject": "Plan A", "body": "one", "html": "<p>one</p>", "files": [str(note)]}
    saved = e.ok("save_draft", draft=d)
    e.ok("draft_open", draftId=saved["draftId"])
    time.sleep(12)
    assert not on_server(box, "Drafts"), "nothing is sent while it's being written"
    e.ok("draft_open", draftId=saved["draftId"], open=False)
    e.until("it reaches the server", lambda: "Draft" in on_server(box, "Drafts").get("Plan A", ""), 20)
    raw = lambda: box.select("Drafts", readonly=True) and email.message_from_bytes(box.fetch("1", "(BODY.PEEK[])")[1][0][1], policy=email.policy.default)
    m = raw()
    assert "shop@test.local" in m["From"] and "z@example.com" in m["Bcc"] and [a.get_content() for a in m.iter_attachments()] == ["file text"], m
    d.update(subject="Plan B", files=saved["files"])
    e.ok("save_draft", draftId=saved["draftId"], draft=d)
    e.until("a change replaces it", lambda: list(on_server(box, "Drafts")) == ["Plan B"], 25)
    e.until("it's listed here", lambda: e.find("Plan B", folder=folder), 15)
    assert e.ok("edit_draft", message=e.find("Plan B", folder=folder)["id"])["draftId"] == saved["draftId"], "both lists open the same draft"
    e.ok("send", draftId=saved["draftId"], draft=d)
    e.until("sending removes it everywhere", lambda: "Plan B" in out.subjects() and not on_server(box, "Drafts"), 20)
    rcpt, m, _ = out.got[0]
    assert m["From"] == "The Shop <shop@test.local>" and "z@example.com" in rcpt and not m["Bcc"], m
    assert "error" in e.ask("send", draft=dict(d, **{"from": "boss@test.local", "files": []})), "only addresses that were added"

    append(box, mail("From my phone", html="<p>half <b>done</b></p>").replace(b"To: me@test.local", b"To: ann@example.com"), folder="Drafts", flags=r"(\Draft \Seen)")
    e.ok("check")
    e.until("a draft from elsewhere arrives", lambda: e.find("From my phone", folder=folder), 20)
    mine = e.ok("edit_draft", message=e.find("From my phone", folder=folder)["id"])["draftId"]
    got = e.ok("draft", draftId=mine)["draft"]
    assert (got["to"], got["subject"]) == ("ann@example.com", "From my phone") and "<b>done</b>" in got["html"], got
    e.ok("save_draft", draftId=mine, draft=dict(got, subject="Finished here"))
    e.until("the phone's copy is replaced", lambda: sorted(on_server(box, "Drafts")) == ["Finished here", "Plan B"], 25)
    # The message that was refused is still a draft, and it doesn't hold up the others.
    e.ok("delete_draft", draftId=-next(r["conv"] for r in e.ok("list", folder=-3) if r["subject"] == "Plan B"))
    e.ok("delete_draft", draftId=mine)
    e.until("deleting removes it there", lambda: not on_server(box, "Drafts"), 20)
    e.stop()
    return "drafts reached the server after a pause, were replaced when changed, and left when sent or deleted"


def attachments(server):
    """Opening, previewing, saving, exporting and importing; invitations; and warnings about senders."""
    out = Outgoing()
    user, box = "files@test.local", server.box("files@test.local")
    m = email.message.EmailMessage()
    m["From"], m["To"], m["Subject"], m["Message-ID"], m["Date"] = '"help@bank.example" <x@evil.example>', user, "Files", "<files@x>", email.utils.formatdate()
    m["Authentication-Results"] = "mx.test; spf=pass; dmarc=fail header.from=evil.example"
    m.set_content("see files")
    m.add_alternative('<a href="https://evil.example/x">www.bank.example</a>', subtype="html")
    m.add_attachment(b"%PDF-1.4", maintype="application", subtype="pdf", filename="bill.pdf")
    m.add_attachment("<b>notes</b>", filename="notes.txt")
    m.add_attachment(b"[Desktop Entry]\nExec=evil", maintype="application", subtype="octet-stream", filename="photo.desktop")
    append(box, m.as_bytes(policy=email.policy.SMTP))
    ics = ("BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:u1\r\nSUMMARY:Lunch\r\nDTSTART:20270105T010000Z\r\nDTEND:20270105T020000Z\r\n"
           f"ORGANIZER:mailto:sam@example.com\r\nATTENDEE:mailto:{user}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
    i = email.message.EmailMessage()
    i["From"], i["To"], i["Subject"], i["Message-ID"] = "Sam <sam@example.com>", user, "Invitation: Lunch", "<inv@x>"
    i.set_content("You're invited")
    i.add_alternative(ics, subtype="calendar", params={"method": "REQUEST"})
    append(box, i.as_bytes(policy=email.policy.SMTP))
    box.create('"Old mail"')  # quoted here, because Python before 3.14 doesn't
    e = Engine("attachments")
    e.ok("save_settings", values={"undoSeconds": 0})
    assert "ok" in e.add(server, user, smtp=out.port)
    e.until("the account is live", lambda: e.state() == "live")
    e.until("the message with files is listed", lambda: e.find("Files"))
    e.until("the invitation is listed", lambda: e.find("Invitation: Lunch"))
    e.until("the folder is listed", lambda: any(f["name"] == "Old mail" for f in e.ok("folders")))
    account, files = e.ok("state")["accounts"][0]["id"], e.find("Files")["id"]
    msg = e.ok("message", message=files)
    assert [w["kind"] for w in msg["warnings"]] == ["forged", "name"] and msg["falseLinks"][0]["opens"] == "evil.example", msg
    at = {f["name"]: f["index"] for f in msg["files"]}
    p = Path(e.ok("open_file", message=files, index=at["bill.pdf"])["path"])
    assert p.read_bytes() == b"%PDF-1.4" and p.name == "bill.pdf" and p.stat().st_mode & 0o777 == 0o400 and p.parent.stat().st_mode & 0o777 == 0o700
    assert e.ok("open_file", message=files, index=at["photo.desktop"]) == {"unsafe": True, "name": "photo.desktop"}
    assert "&lt;b&gt;notes" in e.ok("preview", message=files, index=at["notes.txt"])["html"] and Path(e.ok("preview", message=files, index=at["bill.pdf"])["pdf"]).read_bytes() == b"%PDF-1.4"
    r = e.ok("save_all", message=files)
    assert r["count"] == 3 and (e.dir / "bill.pdf").exists() and (e.dir / "notes.txt").exists()
    assert e.ok("save", message=files, index=at["bill.pdf"])["path"].endswith("bill (1).pdf"), "nothing is overwritten"
    assert Path(e.ok("save", message=files, index=at["bill.pdf"], path=str(e.dir / "mine.pdf"))["path"]).read_bytes() == b"%PDF-1.4"
    assert "dmarc=fail" in e.ok("headers", message=files)["text"] and "see files" not in e.ok("headers", message=files)["text"]
    e.ok("export", message=files, path=str(e.dir / "copy.eml"))
    old = next(f["id"] for f in e.ok("folders") if f["name"] == "Old mail")
    (e.dir / "unix.eml").write_text("From: a@example.com\nSubject: From a file\nDate: Tue, 5 Jan 2021 10:00:00 +0000\nMessage-ID: <f@x>\n\nhello\nthere\n")
    assert e.ok("import", account=account, folder=old, paths=[str(e.dir / "copy.eml"), str(e.dir / "unix.eml")])["count"] == 2
    assert "error" in e.ask("import", account=account, folder=old, paths=[str(e.dir / "notes.txt")]), "not an email"
    e.until("imported mail is listed", lambda: e.find("From a file", folder=old) and e.find("Files", folder=old), 20)
    assert e.find("From a file", folder=old)["date"] == 1609840800, "it keeps its date"

    lunch = e.find("Invitation: Lunch")["id"]
    v = e.ok("invite", message=lunch)
    assert v["canAnswer"] and v["title"] == "Lunch" and not v["answered"], v
    e.ok("answer_invite", message=lunch, answer="ACCEPTED")
    e.until("the answer is sent", lambda: out.got, 10)
    rcpt, m, _ = out.got[0]
    reply = next(p for p in m.walk() if p.get_content_type() == "text/calendar")
    assert rcpt == ["sam@example.com"] and reply.get_param("method") == "REPLY" and f"PARTSTAT=ACCEPTED;CN=\"Test Person\":mailto:{user}" in reply.get_content().replace("\r\n ", ""), m
    assert e.ok("invite", message=lunch)["answered"] == "ACCEPTED" and Path(e.ok("invite_file", message=lunch)["path"]).read_text().startswith("BEGIN:VCALENDAR")
    (e.dir / "c.vcf").write_text("BEGIN:VCARD\nFN:Vera Card\nEMAIL:vera@card.example\nEND:VCARD\n")
    assert e.ok("import_contacts", path=str(e.dir / "c.vcf")) == {"count": 1, "new": 1} and e.ok("contacts", typed="ver")
    e.stop()
    return "opened, previewed, saved, exported and imported files; answered an invitation; warned about a fake sender and link"


def main():
    shared = Server("mail")
    Engine.anyone = Outgoing("")
    jobs = {"everyday use": lambda: everyday(shared), "sign-in sticks": sign_in_sticks, "big mailbox": lambda: big_mailbox(shared),
            "window": lambda: window(shared), "new window parts": lambda: window_new(shared), "actions": actions, "keeping": keeping, "missed news": lambda: missed_news(shared), "folders": lambda: folders(shared), "sending": lambda: sending(shared), "outlook": lambda: outlook(shared),
            "sorting": lambda: sorting(shared), "drafts": lambda: syncing_drafts(shared), "attachments": lambda: attachments(shared)}
    if wanted := sys.argv[1:]:
        jobs = {n: j for n, j in jobs.items() if any(w in n for w in wanted)}
    failed = False
    try:
        with cf.ThreadPoolExecutor() as ex:
            for f in cf.as_completed(running := {ex.submit(j): n for n, j in jobs.items()}):
                try:
                    print(f"PASS  {running[f]}: {f.result()}", flush=True)
                except Exception as err:
                    failed = True
                    where = [t.lineno for t in traceback.extract_tb(err.__traceback__) if t.filename == __file__]
                    print(f"FAIL  {running[f]} (lines {where}): {type(err).__name__}: {err}", flush=True)
    finally:
        shared.close()
        for p in Engine.running:
            p.kill()
        for s in Path(os.environ["XDG_RUNTIME_DIR"]).glob(f"lorikeet-it-{os.getpid()}-*"):
            s.unlink()
        shutil.rmtree(WORK, ignore_errors=True)
    sys.exit(failed)


if __name__ == "__main__":
    main()
