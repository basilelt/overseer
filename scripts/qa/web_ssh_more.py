import os
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, os.path.dirname(__file__))
import web_ssh as w  # noqa: E402
from playwright.sync_api import sync_playwright  # noqa: E402

check, text, wait_text, shot, D = w.check, w.text, w.wait_text, w.shot, w.D
HOME = os.path.join(D, "home")


def sh(cmd):
    return subprocess.run(cmd, shell=True, capture_output=True, text=True).stdout.strip()


def dismiss(pg):
    for name in ("Skip", "Not now"):
        b = pg.get_by_role("button", name=name)
        if b.count():
            b.first.click()
            pg.wait_for_timeout(300)


def palette(pg, query):
    pg.mouse.click(150, 600)
    pg.keyboard.press("Control+p")
    pg.wait_for_timeout(400)
    pg.keyboard.type(query)
    pg.wait_for_timeout(400)
    pg.keyboard.press("Enter")
    pg.wait_for_timeout(800)


def is_phone(pg):
    return pg.viewport_size["width"] < 700


def servers(pg):
    if is_phone(pg):
        dismiss(pg)
        pg.locator("button", has_text="127.0.0.1").first.click()
        pg.get_by_role("button", name="Disconnect").click()
        pg.get_by_role("button", name="Device key").wait_for()
        return
    if pg.get_by_role("button", name="Connect to host…").count() == 0:
        palette(pg, "disconnect")
    pg.get_by_role("button", name="Connect to host…").click()
    pg.get_by_role("button", name="Device key").wait_for()


def installed(pg):
    pg.get_by_role("button", name="Show full key").click()
    line = pg.inner_text("code.public").strip()
    with open(os.path.join(D, "authorized_keys"), "w") as f:
        f.write(line + "\n")
    return line


def fingerprint(pg):
    return pg.inner_text("code.mono").strip()


def terminal_file(pg, name, timeout=30):
    path = os.path.join(HOME, name)
    for _ in range(timeout * 4):
        if os.path.exists(path):
            return path
        time.sleep(0.25)
    return None


def open_shell(pg):
    pg.wait_for_function(
        """() => document.querySelector('textarea') || [...document.querySelectorAll('button')].some(b => /^Shell/.test(b.innerText) && !b.disabled)""",
        timeout=30000,
    )
    shell = pg.get_by_role("button", name="Shell")
    if not pg.locator("textarea").count() and shell.count():
        shell.first.click()
    pg.wait_for_timeout(2500)
    pg.locator("[data-terminal] textarea, textarea").first.focus()


def run_more():
    with sync_playwright() as p:
        browser, ctx, pg, errors = w.open_page(p)
        w.setup(pg)
        pg.wait_for_timeout(2000)
        dismiss(pg)
        dismiss(pg)

        open_shell(pg)
        big = "".join(f"line {i:05d} {'x' * 90}\n" for i in range(3000))
        pg.keyboard.type("head -n 3000 > ~/paste-big.txt\n")
        pg.evaluate(
            """t => { const el = document.querySelector('[data-terminal] textarea, textarea');
              const dt = new DataTransfer(); dt.setData('text/plain', t);
              el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true })); }""",
            big,
        )
        path = os.path.join(HOME, "paste-big.txt")
        for _ in range(240):
            if os.path.exists(path) and os.path.getsize(path) >= len(big):
                break
            time.sleep(0.25)
        pg.wait_for_timeout(1000)
        got = open(path, "rb").read().replace(b"\x1b[200~", b"").replace(b"\x1b[201~", b"") if os.path.exists(path) else b""
        check(got == big.encode(), f"large paste of {len(big)} bytes arrives whole and in order")

        n = 3 * 1024 * 1024
        pg.evaluate(
            """n => { const el = document.querySelector('[data-terminal] textarea, textarea');
              const b = new Uint8Array(n); for (let i = 0; i < n; i++) b[i] = (i * 31 + (i >> 8)) & 255;
              const dt = new DataTransfer(); dt.items.add(new File([b], 'upload-big.bin', { type: 'application/octet-stream' }));
              el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true })); }""",
            n,
        )
        found = ""
        for _ in range(120):
            found = sh(f"find {HOME}/.overseer/u -type f -size +3000k 2>/dev/null | head -1")
            if found:
                break
            time.sleep(0.5)
        pg.wait_for_timeout(1500)
        same = False
        if found:
            data = open(found, "rb").read()
            same = len(data) == n and all(data[i] == ((i * 31 + (i >> 8)) & 255) for i in range(0, n, 997))
        shot(pg, "m-upload")
        pg.keyboard.press("Control+u")
        pg.keyboard.type("touch ~/first-after\n")
        check(bool(terminal_file(pg, "first-after")), "the terminal still takes input after the paste and the upload")
        check(same, "a 3 MB file pasted into the terminal is uploaded byte for byte")

        p2 = ctx.new_page()
        p2.goto(w.APP)
        p2.wait_for_timeout(6000)
        dismiss(p2)
        shot(p2, "m-second-tab")
        check("Add server" not in text(p2) and "Key fingerprint" not in text(p2), "a second tab connects with no prompt (pins and key shared)")
        open_shell(p2)
        p2.keyboard.type("touch ~/second-tab\n")
        shot(p2, "m-second-tab-typed")
        check(bool(terminal_file(p2, "second-tab")), "the second tab runs a command on the server")
        p2.close()
        pg.bring_to_front()
        pg.wait_for_timeout(1000)
        check("Reconnecting" not in text(pg), "the first tab stays connected while the second one lives")

        servers(pg)
        pg.get_by_role("button", name="Device key").click()
        pg.wait_for_selector("code.public")
        first = fingerprint(pg)
        shot(pg, "m-key")
        pg.get_by_role("button", name="Create a new key").click()
        check("Replace the key" in text(pg), "O8 Create a new key asks before replacing")
        pg.get_by_role("button", name="Replace the key").click()
        pg.wait_for_timeout(1000)
        second = fingerprint(pg)
        check(first != second, "O8 the key is replaced")

        pg.get_by_role("button", name="Import a key").click()
        enc = os.path.join(tempfile.mkdtemp(), "enc")
        sh(f"ssh-keygen -q -t ed25519 -N secret -f {enc}")
        rsa = os.path.join(tempfile.mkdtemp(), "rsa")
        sh(f"ssh-keygen -q -t rsa -b 2048 -m RFC4716 -N '' -f {rsa}")
        sh(f"ssh-keygen -q -t rsa -b 2048 -N '' -f {rsa}2")
        good = os.path.join(tempfile.mkdtemp(), "good")
        sh(f"ssh-keygen -q -t ed25519 -N '' -f {good}")

        def try_import(pem):
            area = pg.get_by_label("Import a key", exact=True).last
            area.fill(pem)
            pg.get_by_role("button", name="Import key").click()
            pg.wait_for_timeout(800)

        try_import(open(enc).read())
        check("passphrase" in text(pg), "O8 an encrypted key is rejected with the passphrase hint")
        try_import(open(rsa + "2").read())
        check("Only ed25519" in text(pg), "O8 an RSA key is rejected as unsupported")
        try_import("not a key")
        check("not an OpenSSH private key" in text(pg), "O8 garbage is rejected as invalid")
        shot(pg, "m-import-errors")
        try_import(open(good).read())
        expect = sh(f"ssh-keygen -lf {good}.pub").split()[1]
        check(expect in text(pg), "O8 a valid ed25519 key imports and shows its own fingerprint")
        pg.get_by_role("button", name="Back").last.click()
        pg.wait_for_timeout(500)
        shot(pg, "m-after-import")

        pg.get_by_role("button", name="127.0.0.1").last.click() if pg.get_by_role("button", name="127.0.0.1").count() else None
        pg.wait_for_timeout(1500)
        shot(pg, "m-denied")
        check("did not accept this device" in text(pg), "O8 after replacing the key the old authorisation is refused")
        pg.get_by_role("button", name="Show device key").click()
        pg.wait_for_selector("code.public")
        installed(pg)
        pg.get_by_role("button", name="Back").last.click()
        pg.get_by_role("button", name="Retry").last.click()
        pg.wait_for_function("() => /Workspaces|Esc/.test(document.body.innerText)", timeout=30000)
        pg.wait_for_timeout(1500)
        check("Reconnecting" not in text(pg), "O8 the imported key, once installed, connects")

        shot(pg, "m-connected-main")
        servers(pg)
        check("Add server" in text(pg), "O9 Disconnect stops the connection and the server list shows")
        pg.get_by_role("button", name="Edit server").first.click()
        shot(pg, "m-edit-form")
        label = pg.get_by_label("Name", exact=True)
        label.fill("Renamed box")
        pg.get_by_role("button", name="Save", exact=True).click()
        pg.wait_for_timeout(500)
        shot(pg, "m-edited")
        check("Renamed box" in text(pg), "O9 editing a server shows the new name in the list")
        pg.get_by_role("button", name="Edit server").first.click()
        pg.get_by_role("button", name="Delete server").click()
        shot(pg, "m-delete-confirm")
        pg.get_by_role("button", name="Delete Renamed box").click()
        pg.wait_for_timeout(500)
        check("Renamed box" not in text(pg), "O9 deleting a server removes it from the list")

        print("page errors:", [e for e in errors if "404" in e or "Content Security" in e][:5])
        browser.close()
    sys.exit(1 if check.failed else 0)


if __name__ == "__main__":
    run_more()
