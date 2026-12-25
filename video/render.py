"""Draws the demo from what was recorded: film/ (asciicasts, marks, the controller's log), spoken/ (WAVs), results.json.
render.py            the whole video, as headroom.mp4
render.py --sheet    a contact sheet only
render.py --at 12.5  one frame"""
import glob, json, os, re, subprocess, sys, wave
import numpy as np
from PIL import Image, ImageDraw, ImageFont

W, H, FPS = 1920, 1080, 30
INK, PANEL, LINE, DIM, TEXT = (11, 14, 17), (20, 25, 30), (44, 52, 60), (134, 147, 158), (238, 241, 243)
MINT, AMBER, RED, BLUE = (74, 214, 166), (255, 179, 46), (255, 92, 88), (108, 164, 255)

def first(*paths): return next((p for p in paths if os.path.exists(p)), paths[-1])
SANS = first("/usr/share/fonts/opentype/inter/Inter-Medium.otf", "C:/Windows/Fonts/segoeui.ttf")
BOLD = first("/usr/share/fonts/opentype/inter/Inter-Bold.otf", "C:/Windows/Fonts/segoeuib.ttf")
MONO = first("/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf", "C:/Windows/Fonts/consola.ttf")
fonts = {}
def font(path, size): return fonts.setdefault((path, size), ImageFont.truetype(path, size))

# ---- what was recorded
film = "film"
def cast(name):
    lines = [json.loads(line) for line in open(f"{film}/{name}.cast", encoding="utf-8")]
    return [(lines[0]["timestamp"] + at, text) for at, _, text in lines[1:]]
marks = {m["mark"]: m["at"] / 1000 for m in map(json.loads, open(f"{film}/marks.jsonl"))}
log = [json.loads(line) for line in open(f"{film}/controller.jsonl") if line.startswith("{")]
names = {e["machine"]: e["with"]["name"] for e in log if e["event"] == "follows"}
ROW = re.compile(r"^(\w+)\s+\[([^\]]*)\]\s+(\d+) of\s+(\d+) MiB\s+(\d+) cpu\s+braked\s+(\d+)", re.M)
seen = {"web": [], "idle": []}
for at, text in cast("top"):
    for name, bar, needs, total, cpus, braked in ROW.findall(re.sub(r"\x1b\[[HKJ]", "", text)):
        brake = bar.index("|") / len(bar) * 3072 if "|" in bar else None
        seen[name].append((at, int(needs), int(total), int(cpus), int(braked), brake))
# The log knows the moment of each resize that `top` only sees at its next look.
def state(name, at):
    rows = seen[name]; i = max(0, sum(r[0] <= at for r in rows) - 1); a = rows[i]; b = rows[min(i + 1, len(rows) - 1)]
    f = 0 if b[0] <= a[0] else min(1, max(0, (at - a[0]) / (b[0] - a[0])))
    return a[1] + (b[1] - a[1]) * f, a[2], a[3], a[4], a[5]
def said(event):
    who, w = names.get(event["machine"], ""), event["with"]
    if event["event"] == "waits": return AMBER, f"{who} waits for {w['for']:,} MiB: the budget is given out"
    if event["event"] == "tries": return BLUE, f"{who} tries to live within {w['mib']} of {w['of']:,} MiB"
    if event["event"] == "resizes" and w["mib"][0] != w["mib"][1]:
        grows = w["mib"][1] > w["mib"][0]
        return (MINT if grows else BLUE), f"{who} {'grows' if grows else 'gives back'}: {w['mib'][0]:,} → {w['mib'][1]:,} MiB"
    if event["event"] == "resizes": return MINT, f"{who}: {w['cpus'][0]} → {w['cpus'][1]} processors"
events = [(e["at_ms"] / 1000, *said(e)) for e in log if e["event"] in ("waits", "tries", "resizes") and said(e)]
results = json.load(open("video/results.json", encoding="utf-8"))

# ---- when each line is spoken
script = json.load(open("video/script.json", encoding="utf-8"))
GAP, clock, at_line = 0.45, 0.5, {}
AFTER = {"02-why": 0.7, "03-what": 0.6, "06-give": 2.4, "07-shrink": 0.6, "08-cpus": 0.8, "09-results": 1.4, "10-how": 0.7, "11-safe": 0.7, "12-end": 2.5}
for line in script:
    path = f"spoken/{line['id']}.wav"
    if os.path.exists(path):
        with wave.open(path) as w: long = w.getnframes() / w.getframerate()
    else: long = len(line["text"]) / 15.5
    at_line[line["id"]] = (clock, clock + long); clock += long + AFTER.get(line["id"], GAP)
LENGTH = clock
def begin(i): return at_line[i][0]
def end(i): return at_line[i][1]

# ---- drawing
def mix(c, a, under=INK): a = max(0, min(1, a)); return tuple(int(u + (x - u) * a) for x, u in zip(c, under))
def ease(t, at, long=0.5): x = max(0, min(1, (t - at) / long)); return 1 - (1 - x) ** 3
class Page:
    def __init__(self): self.im = Image.new("RGB", (W, H), INK); self.d = ImageDraw.Draw(self.im)
    def text(self, xy, s, size=34, c=TEXT, face=SANS, a=1, anchor="ls", under=INK):
        if a > 0: self.d.text(xy, s, font=font(face, size), fill=mix(c, a, under), anchor=anchor)
    def box(self, x, y, w, h, fill=PANEL, edge=None, r=14, a=1):
        if a > 0 and w >= 1: self.d.rounded_rectangle((x, y, x + w, y + h), min(r, w / 2, h / 2), mix(fill, a), mix(edge, a) if edge else None, 2)
    def line(self, *p, c=LINE, w=2, a=1):
        if a > 0: self.d.line(p, mix(c, a), w)

def terminal(p, x, y, w, h, lines, title):
    p.box(x, y, w, h, PANEL, LINE); p.text((x + 28, y + 42), title, 24, DIM, MONO, under=PANEL); p.line(x, y + 62, x + w, y + 62)
    for i, (s, c) in enumerate(lines): p.text((x + 28, y + 112 + i * 46), s, 28, c, MONO, under=PANEL)

def head(p, small, big, a=1): p.text((120, 128), small, 28, MINT, MONO, a); p.text((118, 200), big, 58, TEXT, BOLD, a)

def hook(p, t):
    head(p, "virtax alone", "512 MiB. It needs 1,500.", ease(t, 0.1))
    run = t - 2.2
    command = "$ vx machine exec web -- dd if=/dev/zero of=/b/x bs=1M count=1500"
    out = [(command[: int(max(0, t - 0.6) * 48)], TEXT)]
    t0 = marks["alone"]
    for at, text in cast("alone"):
        shown = min(at - t0, 4.2)  # the kernel's own line was read back later
        if run >= shown:
            for s in text.strip().split("\n"):
                s = re.sub(r"^\[\s*[\d.]+\] ", "", s).split(" total-vm")[0]
                out.append((s, RED if "Kill" in s else DIM))
    if len(out) == 1 and run > 0: out.append((f"running… {run:.1f} s", AMBER))
    terminal(p, 120, 270, 1680, 400, out, "web   1 processor, 512 MiB, may grow to 3 GiB")
    a = ease(t, begin("02-why"))
    p.text((120, 770), "virtax could have given it 3 GiB.", 44, TEXT, BOLD, a); p.text((120, 826), "Nobody asked in time.", 44, DIM, BOLD, a)

def title(p, t):
    t0 = begin("03-what"); a = ease(t, t0, 0.8)
    p.text((120, 430), "Headroom", 190, TEXT, BOLD, a)
    p.text((128, 510), "Live vertical autoscaling for virtax", 50, MINT, SANS, ease(t, t0 + 0.6))
    p.box(128, 590, 1664 * 0.92, 46, PANEL, LINE, 10, ease(t, t0 + 1))
    # Its idea in one bar: it follows the need.
    x = max(0, t - t0 - 1.2); need = 0.18 + 0.5 * np.clip((x - 1.6) / 2, 0, 1) - 0.5 * np.clip((x - 6) / 1.5, 0, 1)
    size = 0.26 + 0.5 * np.clip((x - 1.3) / 2, 0, 1) - 0.5 * np.clip((x - 7.4) / 1.2, 0, 1); full = 1664 * 0.92
    if x > 0: p.box(128, 590, full * size, 46, (38, 74, 64), None, 10); p.box(128, 590, full * need, 46, MINT, None, 10)
    p.text((128, 690), "more when programs need it", 30, DIM, SANS, ease(t, t0 + 3)); p.text((128, 734), "back when they don't", 30, DIM, SANS, ease(t, t0 + 6.4))

def meter(p, y, name, note, at, cpus=False):
    needs, total, cpu, braked, brake = state(name, at); x, w = 120, 1680; to = lambda mib: w * mib / 3072
    p.text((x, y - 22), name, 40, TEXT, BOLD); p.text((x + 130, y - 22), note, 27, DIM)
    p.text((x + w, y - 22), f"{total:,} MiB" + (f"   {cpu} cpu" if cpus else ""), 40, TEXT, BOLD, anchor="rs")
    p.box(x, y, w, 74, PANEL, LINE, 10); p.box(x, y, to(total), 74, (38, 74, 64), None, 10); p.box(x, y, to(needs), 74, MINT, None, 10)
    if brake is not None and to(needs) < to(total): p.box(x + to(brake), y - 6, 7, 86, AMBER, None, 3)
    return needs, total, braked

def legend(p, y):
    x = 120
    for c, s in ((MINT, "in use"), ((38, 74, 64), "given, free"), (PANEL, "not given"), (AMBER, "the brake")):
        p.box(x, y - 20, 26, 22, c, LINE, 5); p.text((x + 38, y), s, 25, DIM); x += 62 + font(SANS, 25).getlength(s) + 34

def ticker(p, y, at, since, n=4, only=""):
    for i, (when, c, s) in enumerate([e for e in events if since - 0.1 <= e[0] <= at and only in e[2]][-n:]):
        p.text((120, y + i * 46), f"{when - since:5.1f} s", 28, DIM, MONO); p.text((270, y + i * 46), s, 28, c, MONO)

def live(p, t):
    start = begin("05-brake") - 0.4; x = t - start; slow = x < 10
    at = max(marks["contended"] + (min(x, 0) if x < 0 else x / 2 if slow else x - 5), seen["web"][0][0])
    top = marks["contended-over"] - 0.4; at = min(at, top)
    head(p, "a full server, budget 3 GiB", "Same program, with Headroom")
    p.text((1800, 128), "recorded run, " + ("half speed" if slow and x >= 0 else "real time"), 26, DIM, MONO, anchor="rs")
    needs, total, braked = meter(p, 330, "web", "the program runs here", at)
    held = braked > state("web", at - 0.6)[3]
    if held: p.text((960, 308), "held by the brake, not killed", 32, AMBER, BOLD, anchor="ms")
    meter(p, 500, "idle", "holds most of the budget" if state("idle", at)[1] > 1024 else "gave back what it did not need", at); legend(p, 632)
    if t >= start: ticker(p, 720, at, marks["contended"])
    done = next(when for when, text in cast("contended") if "exit 0" in text)
    if at >= done: p.text((1800, 720), f"exit 0 after {done - marks['contended']:.1f} s", 40, MINT, BOLD, anchor="rs")

def shrink(p, t):
    t0, t1 = begin("07-shrink"), end("07-shrink"); a, b = marks["contended-over"] - 1.0, marks["given-back"] + 0.8
    speed = (b - a) / (t1 - t0 - 0.6); at = min(b, a + (t - t0) * speed)
    head(p, "giving it back", "Tried on the live workload first"); p.text((1800, 128), f"recorded run, {speed:.1f}× speed", 26, DIM, MONO, anchor="rs")
    meter(p, 330, "web", "the program has ended", at); meter(p, 500, "idle", "", at); legend(p, 632); ticker(p, 720, at, marks["contended-over"], only="MiB")

def cpus(p, t):
    t0, t1 = begin("08-cpus"), end("08-cpus"); a, b = marks["cpus"] - 0.8, marks["cpus-back"] + 1.0
    speed = (b - a) / (t1 - t0); at = min(b, a + (t - t0) * speed); count = state("web", at)[2]
    head(p, "processors", "Three busy loops on one processor"); p.text((1800, 128), f"recorded run, {speed:.1f}× speed", 26, DIM, MONO, anchor="rs")
    for i in range(2):
        on = i < count; p.box(120 + i * 440, 300, 400, 260, (38, 74, 64) if on else PANEL, MINT if on else LINE)
        p.text((320 + i * 440, 450), f"cpu {i}", 54, TEXT if on else LINE, BOLD, anchor="ms", under=(38, 74, 64) if on else PANEL)
    busy = marks["cpus"] <= at <= marks["cpus-over"]
    for i in range(3): p.box(1120, 300 + i * 92, 680, 74, PANEL, AMBER if busy else LINE); p.text((1150, 349 + i * 92), "while :; do :; done" if busy else "ended" if at > marks["cpus-over"] else "", 30, AMBER if busy else DIM, MONO, under=PANEL)
    ticker(p, 720, at, marks["cpus"])

def numbers(p, t):
    t0 = begin("09-results"); head(p, "1,500 MiB into a 512 MiB machine, 10 tries each", "Who survived")
    for i, r in enumerate(results["rows"]):
        a = ease(t, t0 + 0.2 + i * results["pace"]); y = 330 + i * 142
        p.text((120, y), r["name"], 40, TEXT, BOLD, a); p.text((120, y + 40), r["note"], 26, DIM, SANS, a)
        for k in range(10):
            b = ease(t, t0 + 0.3 + i * results["pace"] + k * 0.05, 0.3); x = 900 + k * 58
            if b > 0: p.d.ellipse((x, y - 24, x + 42, y + 18), mix(MINT if k < r["survived"] else INK, b), mix(MINT if k < r["survived"] else RED, b), 4)
        p.text((1800, y + 8), f"{r['survived']} of 10", 46, MINT if r["survived"] == 10 else RED, BOLD, a, "rs")
    p.text((120, 900), results["foot"], 28, DIM, SANS, ease(t, t0 + results["foot_at"]))

def how(p, t):
    t0 = begin("10-how"); long = end("10-how") - t0; f = lambda x: ease(t, t0 + long * x)
    head(p, "how it is built", "Only what virtax offers", ease(t, t0))
    a = f(0.04); p.box(120, 290, 640, 430, INK, LINE, a=a); p.text((150, 340), "machine", 28, DIM, MONO, a)
    p.box(160, 380, 560, 120, PANEL, MINT, a=a); p.text((190, 432), "headroom agent", 36, TEXT, BOLD, a, under=PANEL); p.text((190, 474), "virtax guest service", 26, DIM, SANS, a, under=PANEL)
    p.box(160, 560, 560, 120, PANEL, AMBER, a=a); p.text((190, 612), "your programs", 36, TEXT, BOLD, a, under=PANEL); p.text((190, 654), "cgroup v2, memory.high is the brake", 26, DIM, SANS, a, under=PANEL); p.line(440, 502, 440, 558, c=AMBER, w=4, a=a)
    a = f(0.32); p.box(1160, 290, 640, 430, INK, LINE, a=a); p.text((1190, 340), "worker", 28, DIM, MONO, a)
    p.box(1200, 380, 560, 120, PANEL, MINT, a=a); p.text((1230, 432), "headroom controller", 36, TEXT, BOLD, a, under=PANEL); p.text((1230, 474), "virtax host service", 26, DIM, SANS, a, under=PANEL)
    p.box(1200, 560, 560, 120, PANEL, LINE, a=a); p.text((1230, 612), "virtax control API", 36, TEXT, BOLD, a, under=PANEL); p.text((1230, 654), "resize memory and processors", 26, DIM, SANS, a, under=PANEL); p.line(1480, 502, 1480, 558, c=MINT, w=4, a=a)
    a = f(0.56); p.line(722, 440, 1198, 440, c=MINT, w=4, a=a); p.text((960, 420), "gRPC over virtax's socket", 27, TEXT, SANS, a, "ms")
    a = f(0.74); p.text((960, 800), "No network port opened.  virtax not patched.  Images unchanged.", 38, TEXT, BOLD, a, "ms")

def safe(p, t):
    t0 = begin("11-safe"); long = end("11-safe") - t0; head(p, "when things go wrong", "It lets go when it should", ease(t, t0))
    cards = ((0.0, "5 s", "The controller is gone", "The brake lets go by itself.", "tested: controller stopped mid-write"), (0.36, "new life", "A fork, or a wake", "Nothing decided for the original applies.", "tested: the fork grew, the original did not"), (0.66, "≤ budget", "Many machines, one worker", "Never hands out more than the budget.", "tested: 40 random simulations"))
    for i, (at, big, name, what, proof) in enumerate(cards):
        a = ease(t, t0 + 0.2 + long * at); y = 270 + i * 200
        p.box(120, y, 1680, 176, PANEL, LINE, a=a); p.text((160, y + 110), big, 64, MINT, BOLD, a, under=PANEL)
        p.text((560, y + 68), name, 38, TEXT, BOLD, a, under=PANEL); p.text((560, y + 112), what, 29, TEXT, SANS, a, under=PANEL); p.text((560, y + 150), proof, 24, DIM, MONO, a, under=PANEL)

def close(p, t):
    t0 = begin("12-end"); p.text((960, 470), "Headroom", 170, TEXT, BOLD, ease(t, t0, 0.8), "ms")
    p.text((960, 560), "Machines that grow before they break", 48, MINT, SANS, ease(t, t0 + 0.5), "ms")
    p.text((960, 690), "github.com/nwabu001/headroom", 38, TEXT, MONO, ease(t, t0 + 1), "ms"); p.text((960, 750), "Apache-2.0, built on virtax 0.1.21 by Nsol Studio", 28, DIM, SANS, ease(t, t0 + 1.2), "ms")

cuts = [(0, hook), (begin("03-what") - 0.3, title), (begin("04-setup") - 0.3, live), (begin("07-shrink") - 0.3, shrink), (begin("08-cpus") - 0.3, cpus), (begin("09-results") - 0.3, numbers), (begin("10-how") - 0.3, how), (begin("11-safe") - 0.3, safe), (begin("12-end") - 0.3, close)]

def pieces(text, most=66):
    """Whole sentences where they fit, else their clauses, else even parts."""
    out = []
    for sentence in re.split(r"(?<=[.:]) ", text):
        if len(sentence) <= most: out.append(sentence); continue
        for clause in re.split(r"(?<=,) ", sentence):
            if out and out[-1][-1] == "," and len(out[-1]) + len(clause) < most: out[-1] += " " + clause; continue
            n = -(-len(clause) // most); now = ""; parts = []
            for word in clause.split():
                if now and len(parts) < n - 1 and len(now) + len(word) / 2 >= len(clause) / n: parts.append(now); now = ""
                now = (now + " " + word).strip()
            out += parts + [now]
    return out
def caption(p, t):
    for line in script:
        a, b = at_line[line["id"]]
        if a <= t < b + 0.25:
            parts = pieces(line["text"]); whole = sum(map(len, parts)); at = a
            for part in parts:
                at += (b - a) * len(part) / whole
                if t < at or part is parts[-1]:
                    w = font(SANS, 38).getlength(part); p.box(960 - w / 2 - 26, 964, w + 52, 66, (0, 0, 0), None, 12)
                    p.text((960, 1010), part, 38, TEXT, SANS, anchor="ms", under=(0, 0, 0)); return

def frame(t):
    p = Page(); i = max(k for k, (at, _) in enumerate(cuts) if t >= at); at, draw = cuts[i]; draw(p, t)
    until = cuts[i + 1][0] if i + 1 < len(cuts) else LENGTH
    a = min(1, (t - at) / 0.25 if i else 1, (until - t) / 0.2)
    if a < 1: p.im = Image.blend(Image.new("RGB", (W, H), INK), p.im, max(0, a))
    caption(p := p if a >= 1 else rewrap(p), t); return p.im
def rewrap(p): p.d = ImageDraw.Draw(p.im); return p

def shot(i): return frame(i / FPS).tobytes()

def thumbnail():
    p = Page(); p.text((110, 330), "It grows", 210, TEXT, BOLD); p.text((110, 560), "or it dies.", 210, RED, BOLD)
    p.box(118, 690, 1684, 110, PANEL, LINE, 16); p.box(118, 690, 1180, 110, (38, 74, 64), None, 16); p.box(118, 690, 900, 110, MINT, None, 16); p.box(1090, 676, 12, 138, AMBER, None, 4)
    p.text((118, 940), "Headroom", 84, TEXT, BOLD); p.text((560, 938), "live autoscaling for virtax", 56, MINT, SANS)
    p.im.resize((1280, 720), Image.LANCZOS).save("thumbnail.png")

def sheet(name="sheet.jpg", n=24):
    out = Image.new("RGB", (4 * 480, n // 4 * 270))
    for i in range(n): out.paste(frame(LENGTH * (i + 0.6) / n).resize((480, 270), Image.LANCZOS), (i % 4 * 480, i // 4 * 270))
    out.save(name, quality=72)

if __name__ == "__main__":
    print("length", round(LENGTH, 1), {k: round(v[0], 1) for k, v in at_line.items()})
    if "--at" in sys.argv: frame(float(sys.argv[sys.argv.index("--at") + 1])).save("frame.png"); sys.exit()
    sheet(); thumbnail()
    if "--sheet" in sys.argv: sys.exit()
    rate = 24000; sound = np.zeros(int(LENGTH * rate) + rate, np.float32)
    for line in script:
        with wave.open(f"spoken/{line['id']}.wav") as w: assert w.getframerate() == rate; s = np.frombuffer(w.readframes(w.getnframes()), np.int16) / 32768
        i = int(begin(line["id"]) * rate); sound[i:i + len(s)] += s
    with wave.open("sound.wav", "wb") as w: w.setnchannels(1); w.setsampwidth(2); w.setframerate(rate); w.writeframes((np.clip(sound, -1, 1) * 32767).astype(np.int16).tobytes())
    def stamp(s): return f"{int(s // 3600):02}:{int(s // 60) % 60:02}:{int(s) % 60:02},{int(s * 1000) % 1000:03}"
    with open("headroom.srt", "w", encoding="utf-8") as srt:
        n = 0
        for line in script:
            a, b = at_line[line["id"]]; parts = pieces(line["text"]); whole = sum(map(len, parts)); at = a
            for part in parts: n += 1; to = at + (b - a) * len(part) / whole; srt.write(f"{n}\n{stamp(at)} --> {stamp(to)}\n{part}\n\n"); at = to
    ff = subprocess.Popen(["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{H}", "-r", str(FPS), "-i", "-", "-i", "sound.wav",
        "-af", "loudnorm=I=-15:TP=-1.5:LRA=11", "-ar", "48000", "-c:v", "libx264", "-preset", "slow", "-crf", "20", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "128k", "-movflags", "+faststart", "-t", f"{LENGTH:.2f}", "headroom.mp4"], stdin=subprocess.PIPE)
    from multiprocessing import Pool
    with Pool() as pool:
        for raw in pool.imap(shot, range(int(LENGTH * FPS)), chunksize=8): ff.stdin.write(raw)
    ff.stdin.close(); sys.exit(ff.wait())
