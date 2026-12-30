import http.client
import json
import os
import signal
import socket
import subprocess
import sys
import threading
import time

sys.path.insert(0, os.path.dirname(__file__))
import web_ssh as w  # noqa: E402
import web_ssh_more as m  # noqa: E402
from playwright.sync_api import sync_playwright  # noqa: E402

check, text, wait_text, shot, D = w.check, w.text, w.wait_text, w.shot, w.D
HOME = os.path.join(D, "home")
STATE = os.path.join(HOME, ".local/state/overseer")
RELAY_PORT = int(os.environ.get("QA_RELAY_PORT", str(w.QA_PORT + 3)))
CUT_PORT = int(os.environ.get("QA_CUT_PORT", str(w.QA_PORT + 4)))


class Link:
    """TCP front of the relay whose connections can be cut, refused, frozen or limited."""

    def __init__(self):
        self.mode = "pass"
        self.limits = []
        self.dials = []
        self.live = set()
        self.frozen = set()
        self.lock = threading.Lock()
        self.srv = socket.create_server(("127.0.0.1", CUT_PORT))
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            c, _ = self.srv.accept()
            self.dials.append(time.time())
            if self.mode == "refuse":
                c.close()
                continue
            up = socket.create_connection(("127.0.0.1", RELAY_PORT))
            pair = (c, up)
            with self.lock:
                self.live.add(pair)
            limit = self.limits.pop(0) if self.limits else None
            threading.Thread(target=self.pump, args=(pair, c, up, None), daemon=True).start()
            threading.Thread(target=self.pump, args=(pair, up, c, limit), daemon=True).start()

    def pump(self, pair, a, b, limit):
        n = 0
        try:
            while True:
                d = a.recv(65536)
                if not d:
                    break
                n += len(d)
                if limit is not None and n > limit:
                    break
                if pair not in self.frozen:
                    b.sendall(d)
        except OSError:
            pass
        self.close(pair)

    def close(self, pair):
        with self.lock:
            self.live.discard(pair)
        for s in pair:
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            s.close()

    def cut(self):
        for p in list(self.live):
            self.close(p)

    def dials_in(self, seconds):
        at = time.time()
        time.sleep(seconds)
        return len([t for t in self.dials if t >= at])


class Unix(http.client.HTTPConnection):
    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.connect(os.path.join(STATE, "daemon.sock"))


def api(method, path, body=None):
    c = Unix("localhost")
    c.request(method, path, json.dumps(body) if body is not None else None, {"Content-Type": "application/json"})
    r = c.getresponse()
    raw = r.read()
    if r.status >= 400:
        raise RuntimeError(f"{method} {path}: {r.status} {raw[:200]}")
    return json.loads(raw) if raw else None


def term(title):
    return api("POST", "/v1/terms", {"cwd": HOME, "cmd": ["sh"], "title": title})["id"]


def remove(id):
    api("POST", f"/v1/terms/{id}/kill", {"confirm": True})
    for _ in range(100):
        try:
            return api("DELETE", f"/v1/terms/{id}")
        except RuntimeError:
            time.sleep(0.1)
    raise RuntimeError(f"session {id} never ended")


def shows(pg, name, there=True, timeout=30):
    end = time.time() + timeout
    while time.time() < end:
        if (name in text(pg)) == there:
            return True
        pg.wait_for_timeout(100)
    shot(pg, "cuts-failure")
    print("page:", text(pg)[:600])
    return False


def steady(pg, link, what, close=0):
    """`close`: how long the browser may take to give up on a socket whose other end is silent."""
    pg.wait_for_timeout(1500)
    end = time.time() + close
    while len(link.live) > 1 and time.time() < end:
        pg.wait_for_timeout(200)
    check("Reconnecting" not in text(pg) and "Retry" not in text(pg), f"{what}: connected, no click")
    check(len(link.live) == 1, f"{what}: one live connection ({len(link.live)})")


def show(pg, visible):
    pg.evaluate(
        """v => { Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => v ? 'visible' : 'hidden' });
          Object.defineProperty(document, 'hidden', { configurable: true, get: () => !v });
          document.dispatchEvent(new Event('visibilitychange')); }""",
        visible,
    )


def daemon_pid():
    try:
        return int(open(os.path.join(STATE, "daemon.pid")).read())
    except (OSError, ValueError):
        return 0


def wait_daemon(old):
    for _ in range(200):
        if daemon_pid() not in (0, old):
            try:
                api("GET", "/v1/version")
                return True
            except (OSError, RuntimeError):
                pass
        time.sleep(0.1)
    return False


def main():
    link = Link()
    w.RELAY = f"ws://127.0.0.1:{CUT_PORT}/ssh"
    with sync_playwright() as p:
        browser, ctx, pg, errors = w.open_page(p)
        w.setup(pg)
        pg.wait_for_timeout(1500)
        m.dismiss(pg)
        m.dismiss(pg)

        old = term("before-cut")
        check(shows(pg, "before-cut"), "O13 a session started elsewhere shows up")
        link.mode = "refuse"
        link.cut()
        wait_text(pg, "Reconnecting", 5000)
        shot(pg, "cuts-1-reconnecting")
        new = term("during-cut")
        remove(old)
        for i in range(300):
            api("PUT", f"/v1/terms/{new}/title", {"title": f"during-cut {i}"})
        link.mode = "pass"
        check(shows(pg, "during-cut 299") and shows(pg, "before-cut", False), "O13 after a cut longer than the event buffer the board is current")
        steady(pg, link, "O13 dropped link")

        link.limits = [900, 2600, 3200]
        link.cut()
        time.sleep(0.3)
        term("after-second-drop")
        check(shows(pg, "after-second-drop"), "O13 drops during the reconnect do not end it")
        check(not link.limits, "O13 every shortened connection was used")
        steady(pg, link, "O13 second drop")

        pid = daemon_pid()
        os.kill(pid, signal.SIGKILL)
        check(wait_daemon(pid), "O13 kill -9 of the daemon: the app starts it again")
        term("after-kill")
        check(shows(pg, "after-kill"), "O13 and the board is current")
        steady(pg, link, "O13 killed daemon")

        pid = daemon_pid()
        os.kill(pid, signal.SIGKILL)
        subprocess.run([os.path.join(D, "shell.sh")], env={"SSH_ORIGINAL_COMMAND": "overseer daemon --detach"}, capture_output=True)
        check(wait_daemon(pid), "O13 the daemon restarts by itself")
        term("after-restart")
        check(shows(pg, "after-restart"), "O13 a daemon that restarted by itself: the board is current")
        steady(pg, link, "O13 restarted daemon")

        dials = len(link.dials)
        for _ in range(3):
            show(pg, True)
            pg.evaluate("window.dispatchEvent(new Event('online'))")
        pg.wait_for_timeout(8000)
        check(len(link.dials) == dials, "O13 several wake-ups at once keep a healthy link")

        show(pg, False)
        link.frozen |= link.live
        pg.wait_for_timeout(3000)
        term("while-asleep")
        frozen = time.time()
        show(pg, True)
        pg.evaluate("window.dispatchEvent(new Event('online'))")
        check(shows(pg, "while-asleep"), f"O13 sleep and wake: the board is current after {time.time() - frozen:.0f} s")
        steady(pg, link, "O13 sleep and wake", close=10)

        link.mode = "refuse"
        link.cut()
        early = link.dials_in(20)
        late = link.dials_in(70)
        check(late <= 5 and early > late / 4, f"O13 a long outage backs off ({early} tries in 20 s, then {late} in 70 s)")
        show(pg, False)
        pg.wait_for_timeout(1000)
        check(link.dials_in(45) <= 1, "O13 no more tries while the page is hidden")
        check(link.dials_in(20) == 0, "O13 none at all once the last one ended")
        term("long-outage")
        link.mode = "pass"
        at = time.time()
        show(pg, True)
        check(shows(pg, "long-outage", timeout=10), f"O13 coming back reconnects at once ({time.time() - at:.1f} s)")
        steady(pg, link, "O13 long outage")

        if not pg.evaluate("navigator.userAgent.includes('Chrome')"):
            print("skip offline step: WebKit does not emulate it for local sockets")
        else:
            ctx.set_offline(True)
            link.cut()
            pg.wait_for_timeout(3000)
            check(link.dials_in(40) == 0, "O13 no tries while offline")
            term("was-offline")
            ctx.set_offline(False)
            check(shows(pg, "was-offline", timeout=10), "O13 back online reconnects by itself")
            steady(pg, link, "O13 offline")
        shot(pg, "cuts-2-end")
        print("page errors:", [e for e in errors if "WebSocket" not in e][:5])
        browser.close()
    sys.exit(1 if check.failed else 0)


if __name__ == "__main__":
    main()
