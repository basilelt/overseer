import getpass
import os
import signal
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(__file__))
import drive  # noqa: E402
from playwright.sync_api import sync_playwright  # noqa: E402

D = os.environ.get("QA_DIR") or os.path.join(os.environ.get("XDG_CACHE_HOME") or os.path.expanduser("~/.cache"), "sbqa-webssh")
QA_PORT = int(os.environ.get("QA_PORT", "47811"))
APP = f"http://127.0.0.1:{os.environ.get('QA_WEB', '4930')}{os.environ.get('QA_WEB_PATH', '/')}{os.environ.get('QA_QUERY', '')}"
SSH_PORT = os.environ.get("QA_SSH_PORT", str(QA_PORT + 2))
RELAY = f"ws://127.0.0.1:{os.environ.get('QA_RELAY_PORT', str(QA_PORT + 3))}/ssh"
SHOTS = os.environ.get("QA_SHOTS", "/tmp")
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SCRIPT = os.path.join(ROOT, "scripts", "qa", "web-ssh.sh")
MODE = sys.argv[1] if len(sys.argv) > 1 else "web"


def check(cond, msg):
    print(("ok   " if cond else "FAIL ") + msg)
    if not cond:
        check.failed = True


check.failed = False


def text(pg):
    return pg.inner_text("body")


def wait_text(pg, needle, timeout=20000):
    try:
        pg.wait_for_function("n => document.body.innerText.includes(n)", arg=needle, timeout=timeout)
    except Exception:
        shot(pg, "failure")
        print("waiting for", repr(needle), "page shows:", text(pg)[:800])
        raise


def shot(pg, name):
    pg.screenshot(path=os.path.join(SHOTS, f"web-ssh-{MODE}{os.environ.get('QA_TAG', '')}-{name}.png"))


def run(cmd):
    return subprocess.run(cmd, shell=True, capture_output=True, text=True)


def open_page(p):
    engine, device = drive.MODES[MODE]
    browser = drive.launch_chromium(p) if engine == "chromium" else p.webkit.launch()
    kw = dict(p.devices[device]) if device else {"viewport": drive.DESKTOP}
    if os.environ.get("QA_VIEWPORT"):
        width, height = os.environ["QA_VIEWPORT"].split("x")
        kw["viewport"] = {"width": int(width), "height": int(height)}
    ctx = browser.new_context(**kw)
    pg = ctx.new_page()
    errors = []
    pg.on("pageerror", lambda e: errors.append(str(e)))
    pg.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
    pg.on("response", lambda r: errors.append(f"404 {r.url}") if r.status == 404 else None)
    return browser, ctx, pg, errors


def o12(errors):
    bad = [e for e in errors if "404" in e or "Content Security" in e or "Content-Security" in e or "Refused to" in e]
    check(not bad, "O12 no 404 and no CSP violation: %s" % bad[:5])


def setup(pg):
    pg.goto(APP)
    wait_text(pg, "Add server")
    shot(pg, "1-list")

    pg.get_by_role("button", name="Add server").click()
    pg.get_by_placeholder("workstation.lan").fill("127.0.0.1")
    pg.get_by_label("User", exact=True).fill(getpass.getuser())
    pg.get_by_label("Port", exact=True).fill(SSH_PORT)
    pg.get_by_placeholder("wss://relay.example.com/ssh").fill(RELAY)
    shot(pg, "2-form")
    pg.get_by_role("button", name="Save and connect").click()

    wait_text(pg, "Key fingerprint")
    shot(pg, "3-hostkey")
    check("SHA256:" in text(pg), "O1 the host key prompt shows a fingerprint")
    pg.get_by_role("button", name="Trust and connect").click()

    wait_text(pg, "did not accept this device")
    shot(pg, "4-denied")
    check(True, "O2 first connection is refused until the key is installed")
    pg.get_by_role("button", name="Show device key").click()
    pg.wait_for_selector("code.public")
    pg.get_by_role("button", name="Show full key").click()
    line = pg.inner_text("code.public").strip()
    check(line.startswith("ssh-ed25519 ") or line.startswith("ecdsa-sha2-nistp256 "), "O2 the device key is an authorized_keys line")
    shot(pg, "5-key")
    with open(os.path.join(D, "authorized_keys"), "a") as f:
        f.write(line + "\n")
    pg.get_by_role("button", name="Back").last.click()
    wait_text(pg, "Retry")
    pg.get_by_role("button", name="Retry").last.click()
    wait_text(pg, "Connected", 30000)
    shot(pg, "6-connected")
    check(True, "O2 retry connects")
    return line


def main():
    with sync_playwright() as p:
        browser, ctx, pg, errors = open_page(p)
        setup(pg)
        pg.wait_for_timeout(1500)
        shot(pg, "7-main")
        print("---- body after connect ----")
        print(text(pg)[:500])

        skip = pg.get_by_role("button", name="Skip")
        if skip.count():
            skip.first.click()

        home = os.path.join(D, "home")

        def typed(name):
            path = os.path.join(home, name)
            pg.keyboard.type(f"touch ~/{name}\n")
            for _ in range(60):
                if os.path.exists(path):
                    return True
                time.sleep(0.25)
            return False

        pg.get_by_role("button", name="Shell").first.click()
        pg.wait_for_timeout(2500)
        shot(pg, "7a-shell")
        pg.locator("[data-terminal] textarea, textarea").first.focus()
        check(typed("o3-first"), "O3 a shell session echoes typed input to the server")

        pg.reload()
        pg.wait_for_timeout(6000)
        shot(pg, "8-reload")
        check("Key fingerprint" not in text(pg) and "Add server" not in text(pg), "O4 reload reconnects without a prompt")

        relay_pid = int(open(os.path.join(D, "relay.pid")).read())
        os.kill(relay_pid, signal.SIGKILL)
        wait_text(pg, "Reconnecting", 30000)
        shot(pg, "9-reconnecting")
        check(True, "O5 killing the relay shows Reconnecting")
        run(f"{SCRIPT} relay")
        wait_text(pg, "127.0.0.1", 30000)
        pg.wait_for_function("() => !document.body.innerText.includes('Reconnecting')", timeout=60000)
        pg.wait_for_timeout(2000)
        shot(pg, "10-back")
        check(True, "O5 the relay coming back reconnects")

        pid_file = os.path.join(home, ".local/state/overseer/daemon.pid")
        old = open(pid_file).read().strip()
        os.kill(int(old), signal.SIGKILL)
        fresh = False
        for _ in range(160):
            time.sleep(0.25)
            if os.path.exists(pid_file) and open(pid_file).read().strip() != old:
                fresh = True
                break
        pg.wait_for_timeout(3000)
        shot(pg, "11-daemon-restarted")
        check(fresh, "O5 after kill -9 of the daemon alone the app starts it again over the same page")
        check("Reconnecting" not in text(pg), "O5 and is not left reconnecting")
        check(typed("o5-after-daemon"), "O5 a new terminal types after the daemon came back")

        run(f"{SCRIPT} rekey")
        pg.reload()
        wait_text(pg, "HOST IDENTIFICATION HAS CHANGED", 40000)
        shot(pg, "12-hostkey-changed")
        check("Forget host key" in text(pg), "O6 a changed host key stops the connection and offers Forget host key")
        pg.get_by_role("button", name="Forget host key").click()
        pg.get_by_role("button", name="Retry").last.click()
        wait_text(pg, "Key fingerprint", 30000)
        check(True, "O6 after forgetting, the new fingerprint is asked again")
        pg.get_by_role("button", name="Cancel").last.click()
        os.kill(int(open(os.path.join(D, "relay.pid")).read()), signal.SIGKILL)
        pg.get_by_role("button", name="Retry").last.click()
        wait_text(pg, "ould not reach the relay", 30000)
        shot(pg, "13-relay-down")
        check(True, "O7 a relay that is down is reported")

        print("page errors:", errors[:5])
        o12(errors)
        browser.close()
    sys.exit(1 if check.failed else 0)



if __name__ == "__main__":
    main()
