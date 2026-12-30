import json
import math
import os
import random
import struct
import sys
import threading
import time
import urllib.request
import wave
from http.server import BaseHTTPRequestHandler, HTTPServer

from playwright.sync_api import sync_playwright

import drive
from drive import D, launch, open_app, shot

PORT = os.environ.get("QA_PORT", "47811")
STT_PORT = int(os.environ.get("QA_STT_PORT", "47899"))
RATE = 16000
HITS = {"n": 0, "online": True, "text": "please run the tests"}


def make_wav(path, lead=2.0, speech=1.6, tail=18.0):
    random.seed(1)
    frames = []
    for i in range(int(RATE * (lead + speech + tail))):
        t = i / RATE
        if lead <= t < lead + speech:
            env = 0.5 + 0.5 * math.sin(2 * math.pi * 4 * t)
            v = 0.35 * env * (math.sin(2 * math.pi * 180 * t) + 0.4 * math.sin(2 * math.pi * 540 * t)) + random.uniform(-0.05, 0.05)
        else:
            v = random.uniform(-0.002, 0.002)
        frames.append(struct.pack("<h", int(max(-1, min(1, v)) * 32767)))
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(b"".join(frames))


class Stt(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def cors(self):
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Headers", "*")
        self.send_header("Access-Control-Allow-Methods", "POST, OPTIONS")

    def do_OPTIONS(self):
        self.send_response(204)
        self.cors()
        self.end_headers()

    def do_POST(self):
        HITS["n"] += 1
        self.rfile.read(int(self.headers.get("Content-Length", "0")))
        if not HITS["online"]:
            self.send_response(503)
            self.cors()
            self.end_headers()
            return
        body = json.dumps({"text": HITS["text"]}).encode()
        self.send_response(200)
        self.cors()
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(body)


INIT = """
window.__qaTracks = [];
window.__qaSpoken = [];
const gum = navigator.mediaDevices && navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
if (gum) navigator.mediaDevices.getUserMedia = async (c) => { const s = await gum(c); window.__qaTracks.push(...s.getTracks()); return s; };
window.__qaCancelled = 0;
window.__qaUtter = null;
if (window.speechSynthesis) {
  speechSynthesis.speak = (u) => { window.__qaSpoken.push(u.text); window.__qaUtter = u; };
  speechSynthesis.cancel = () => { window.__qaCancelled++; window.__qaUtter = null; };
}
window.__qaEndSpeech = () => { const u = window.__qaUtter; window.__qaUtter = null; u && u.onend && u.onend(); };
"""


def api(path, body=None):
    req = urllib.request.Request(f"http://127.0.0.1:{PORT}{path}", data=json.dumps(body).encode() if body is not None else None, headers={"Content-Type": "application/json"}, method="POST" if body is not None else "GET")
    return json.load(urllib.request.urlopen(req))


def pill(pg):
    loc = pg.locator("[data-voice-pill]")
    return loc.inner_text().strip().replace("\n", " ") if loc.count() else None


def live_tracks(pg):
    return pg.evaluate("window.__qaTracks.filter(t => t.readyState === 'live').length")


def wait_pill(pg, text, ms=15000):
    pg.wait_for_function("t => (document.querySelector('[data-voice-pill]')?.innerText || '').includes(t)", arg=text, timeout=ms)


def wait_open(pg):
    """The microphone is open again: listening, or still waiting for the reply to what was said before."""
    pg.wait_for_function("() => /Listening|Agent is working|Hearing/.test(document.querySelector('[data-voice-pill]')?.innerText || '')", timeout=15000)


def palette(pg, name):
    pg.keyboard.press("Control+Shift+P")
    pg.wait_for_timeout(300)
    pg.keyboard.type(name)
    pg.wait_for_timeout(300)
    pg.keyboard.press("Enter")
    pg.wait_for_timeout(400)


def line_id(sid):
    d = api("/v1/lines")
    return next(x["line"]["id"] for x in d if sid in json.dumps(x))


def transcript_path(sid):
    cwd = os.path.join(D, "home", "proj")
    key = "".join(c if c.isalnum() else "-" for c in cwd)
    return os.path.join(D, "home", ".claude", "projects", key, sid + ".jsonl")


def reply(sid, text):
    with open(transcript_path(sid), "a") as f:
        f.write(json.dumps({"type": "assistant", "sessionId": sid, "timestamp": "2026-12-30T00:00:00Z", "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}}) + "\n")


def keys(lid, text):
    api(f"/v1/lines/{lid}/keys", {"text": text})
    time.sleep(0.5)
    api(f"/v1/lines/{lid}/keys", {"keys": ["enter"]})
    time.sleep(0.5)
    api(f"/v1/lines/{lid}/keys", {"keys": ["enter"]})


def api_said(sid, text):
    time.sleep(2)
    path = os.path.join(D, "stub.log")
    lid = line_id(sid)
    screen = json.dumps(api(f"/v1/lines/{lid}/screen"))
    return text in screen or (os.path.exists(path) and text in open(path).read())


def check(out, name, ok, detail=""):
    out[name] = ("PASS " if ok else "FAIL ") + str(detail)


def main():
    mode = os.environ.get("QA_MODE", "web")
    wav = os.path.join(D, "voice.wav")
    make_wav(wav)
    os.environ["QA_FAKE_AUDIO"] = wav
    srv = HTTPServer(("127.0.0.1", STT_PORT), Stt)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    out = {}
    sid = "00000000-0000-4000-8000-" + str(int(time.time()))[-12:].rjust(12, "0")
    with sync_playwright() as p:
        b, pg, errors = launch(p, mode=mode)
        pg.context.add_init_script(INIT)
        proj = os.path.join(D, "home", "proj")
        for old in api("/v1/lines"):
            try:
                api(f"/v1/lines/{old['line']['id']}/close?dryRun=false&force=true", {})
            except Exception:
                pass
        api("/v1/terms", {"cwd": proj, "cmd": ["claude", "--session-id", sid]})
        theme = os.environ.get("QA_THEME", "dark")
        open_app(pg, f"?theme={theme}" + ("&phone=1" if mode != "web" else ""))
        pg.wait_for_timeout(1500)
        pg.evaluate(
            "u => { const s = JSON.parse(localStorage.getItem('overseer.settings') || '{}'); s.voiceStt = 'endpoint'; s.voiceSttUrl = u; s.voiceSilenceMs = 700; localStorage.setItem('overseer.settings', JSON.stringify(s)); }",
            f"http://127.0.0.1:{STT_PORT}/v1/audio/transcriptions",
        )
        pg.reload()
        pg.wait_for_timeout(3000)
        row = pg.locator("text=main >> visible=true").first
        if row.count():
            row.click()
            pg.wait_for_timeout(800)
        lid = line_id(sid)
        HITS["text"] = "busy"
        shot(pg, f"voice-0-session-{mode}-{theme}")
        palette(pg, "Start hands-free voice")
        wait_pill(pg, "Listening")
        check(out, "O1 listening", pill(pg) == "Listening", pill(pg))
        shot(pg, f"voice-1-listening-{mode}-{theme}")
        wait_pill(pg, "Hearing", 15000)
        shot(pg, f"voice-2-hearing-{mode}-{theme}")
        wait_pill(pg, "Agent is working", 15000)
        check(out, "O2 sent", HITS["n"] == 1, f"stt hits {HITS['n']}")
        pg.wait_for_timeout(3000)
        stub = open(os.path.join(D, "stub.log")).read() if os.path.exists(os.path.join(D, "stub.log")) else ""
        shot(pg, f"voice-3-working-{mode}-{theme}")
        reply(sid, "Done. I ran the tests and they pass.\n```sh\ncargo test\n```\nSee https://example.com/log for details.")
        keys(lid, "done")
        pg.wait_for_timeout(500)
        try:
            wait_pill(pg, "Speaking", 20000)
        except Exception:
            print("pill", pill(pg), "busy", api("/v1/lines")[0]["local"].get("busy"), file=sys.stderr)
            shot(pg, "voice-fail")
            raise
        shot(pg, f"voice-4-speaking-{mode}-{theme}")
        spoken = pg.evaluate("window.__qaSpoken")
        check(out, "O2 spoken", len(spoken) == 1 and "cargo" not in spoken[0] and "http" not in spoken[0] and "code on screen" in spoken[0], spoken)
        HITS["text"] = "never mind"
        t0 = time.time()
        try:
            wait_pill(pg, "Hearing", 40000)
        except Exception:
            print("no hearing; pill", pill(pg), "spoken", pg.evaluate("window.__qaSpoken.length"), "hits", HITS["n"], "t", round(time.time() - t0), file=sys.stderr)
            raise
        check(out, "O5 barge-in", pg.evaluate("window.__qaCancelled") >= 1, f"cancelled {pg.evaluate('window.__qaCancelled')}")
        shot(pg, f"voice-5-bargein-{mode}-{theme}")
        pg.wait_for_timeout(4000)
        check(out, "O3 live track", live_tracks(pg) == 1, live_tracks(pg))
        pg.locator("[data-voice-pill] button[aria-label=Mute]").click()
        pg.wait_for_timeout(300)
        check(out, "O4 muted", pill(pg).startswith("Muted") and live_tracks(pg) == 0, f"{pill(pg)} tracks {live_tracks(pg)}")
        shot(pg, f"voice-6-muted-{mode}-{theme}")
        hits = HITS["n"]
        pg.wait_for_timeout(6000)
        check(out, "O4 muted sends nothing", HITS["n"] == hits, HITS["n"] - hits)
        pg.locator("[data-voice-pill] button[aria-label=Unmute]").click()
        wait_open(pg)
        pg.wait_for_timeout(800)
        check(out, "O4 unmuted", live_tracks(pg) == 1, live_tracks(pg))
        pg.evaluate("Object.defineProperty(document, 'visibilityState', { value: 'hidden', configurable: true }); document.dispatchEvent(new Event('visibilitychange'))")
        pg.wait_for_timeout(500)
        check(out, "O7 hidden", "Paused" in pill(pg) and live_tracks(pg) == 0, f"{pill(pg)} tracks {live_tracks(pg)}")
        pg.evaluate("Object.defineProperty(document, 'visibilityState', { value: 'visible', configurable: true }); document.dispatchEvent(new Event('visibilitychange'))")
        wait_open(pg)
        pg.wait_for_timeout(800)
        check(out, "O7 visible", live_tracks(pg) == 1, live_tracks(pg))
        pg.locator("[data-voice-pill] button[aria-label='Stop voice']").click()
        pg.wait_for_timeout(300)
        check(out, "O1 stop", pill(pg) is None and live_tracks(pg) == 0, f"{pill(pg)} tracks {live_tracks(pg)}")
        HITS["online"] = False
        HITS["text"] = "busy"
        palette(pg, "Start hands-free voice")
        wait_pill(pg, "did not answer", 20000)
        check(out, "O6 offline", "Listening" not in (pill(pg) or "") and live_tracks(pg) == 1, pill(pg))
        shot(pg, f"voice-7-offline-{mode}-{theme}")
        HITS["online"] = True
        HITS["text"] = "kept while the server was down"
        pg.locator("[data-voice-pill] button:has-text('Retry')").click()
        pg.wait_for_function("() => !document.querySelector('[data-voice-pill]')?.innerText.includes('Retry')", timeout=10000)
        check(out, "P6 retry", api_said(sid, HITS["text"]), pill(pg))
        HITS["text"] = "half a sentence"
        wait_pill(pg, "Hearing", 40000)
        pg.locator("[data-voice-pill] button[aria-label=Mute]").click()
        pg.wait_for_function("t => document.body.innerText.includes(t)", arg="message box of the session", timeout=10000)
        pg.wait_for_timeout(500)
        shot(pg, f"voice-7b-drafted-{mode}-{theme}")
        check(out, "P4 half sentence kept", "half a sentence" in pg.evaluate("localStorage.getItem('overseer.drafts.chat') || ''") and not api_said(sid, HITS["text"]), pg.evaluate("localStorage.getItem('overseer.drafts.chat')"))
        pg.locator("[data-voice-pill] button[aria-label='Stop voice']").click()
        pg.evaluate("navigator.mediaDevices.getUserMedia = async () => { throw new DOMException('denied', 'NotAllowedError'); }; 0")
        palette(pg, "Start hands-free voice")
        pg.wait_for_timeout(1000)
        check(out, "O6 denied", "denied" in (pill(pg) or ""), pill(pg))
        shot(pg, f"voice-8-denied-{mode}-{theme}")
        out["errors"] = [e for e in errors if "409" not in e][:5]
        print(json.dumps(out, indent=1))
        b.close()
    srv.shutdown()


if __name__ == "__main__":
    sys.path.insert(0, os.path.dirname(__file__))
    main()
