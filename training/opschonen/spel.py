"""Het spel: een goede video expres kapotmaken. De computer weet precies wat er weer uit moet."""
import difflib, json, random, re

SYSTEM = (
    "You are a video editor. You get the transcript of a raw recording as numbered lines with start time and length. "
    "Remove what does not belong in the finished video: failed takes, false starts, repeats (keep the last good take), "
    "talk that is not meant for the viewer, parts from something else and useless silence. Keep everything else, "
    "including natural pauses. Answer with only the numbers to remove, such as: 3-5, 9. If nothing has to go: none."
)
FILL = ["uh", "um", "uhm", "eh", "like", "so", "okay", "well"]
STOP = ["wait", "sorry", "no, hold on", "let me say that again", "one more time", "ah, messed that up", "okay, again", "hang on", "oops"]
CREW = [
    "Is it recording?", "Okay, we're rolling.", "Can you hear me okay?", "Was that good?", "Do you want me to do that again?", "Let me check my notes.",
    "What was I going to say?", "Hold on, my phone is ringing.", "Can you move the light a bit?", "Is the mic on?", "Sorry, somebody is at the door.",
    "Give me a second.", "I lost my train of thought.", "We can cut that out later.", "Don't put this in the video.", "How long have we been recording?",
    "Let's take that from the top.", "Are we still good on battery?", "Ready? Three, two, one.", "Okay, next one.", "I need some water.", "Did you get that?",
    "That was terrible, sorry.", "Okay, from where?", "Can you close the window, it's loud.", "We'll fix that in the edit.", "Is this in focus?", "Say when.",
]


def stutter(text, r):
    words = text.split()
    out = []
    for w in words:
        if r.random() < 0.06:
            out.append(r.choice(FILL) + ",")
        if r.random() > 0.05:
            out.append(w)
        if r.random() < 0.03:
            out.append(w)
    return " ".join(out) or text


def say(text, r):
    return max(0.6, len(text.split()) / r.uniform(2.2, 3.4))


def false_start(lines, i, r, other):
    words = lines[i][1].split()
    if len(words) < 4:
        return []
    t = " ".join(words[: r.randint(2, max(2, int(len(words) * 0.7)))])
    t = stutter(t, r).rstrip(".,?!") + r.choice(["...", " -", "", ".", ","])
    if r.random() < 0.45:
        t += " " + r.choice(STOP).capitalize() + "."
    return [(say(t, r), t)]


def retake(lines, i, r, other):
    out = []
    for length, t in lines[i : i + r.randint(1, 4)]:
        t = stutter(t, r)
        out.append((max(0.5, length * r.uniform(0.85, 1.2)), t))
    if r.random() < 0.3:
        t = r.choice(STOP).capitalize() + "."
        out.append((say(t, r), t))
    return out


def crew(lines, i, r, other):
    return [(say(t, r), t) for t in r.sample(CREW, r.choice([1, 1, 2, 3]))]


def stray(lines, i, r, other):
    n = r.randint(2, 7)
    a = r.randrange(max(1, len(other) - n))
    return other[a : a + n]


def silence(lines, i, r, other):
    return [(r.uniform(2.0, 15.0), None)]


# Alleen in het examen: soorten fouten die hij bij het oefenen nooit ziet.
def much_later(lines, i, r, other):
    """Something from much earlier, told once more in other order."""
    if i < 12:
        return []
    a = r.randrange(0, i - 10)
    return [(l, stutter(t, r)) for l, t in lines[a : a + r.randint(2, 4)]]


def phone_call(lines, i, r, other):
    talk = ["Hello?", "Yeah, I'm in the middle of something.", "No, the blue one, it's in the kitchen.", "Can I call you back in ten minutes?", "Okay. Okay, bye.", "Yes, I already paid for it.", "Tell him I'll be there around six.", "Alright, talk to you later."]
    a = r.randrange(0, 4)
    return [(say(t, r), t) for t in talk[a : a + r.randint(3, 4)]]


OEFEN = [false_start, false_start, retake, retake, crew, stray, silence, silence]
EXAMEN = [much_later, phone_call]


def make(video, other, r, kinds=OEFEN, size=(40, 110)):
    """Returns the rows of a raw recording: (seconds, text or None for silence, belongs)."""
    src = []
    L = video["lines"]
    n = min(len(L), r.randint(*size))
    a = r.randrange(0, len(L) - n + 1)
    for k, (s, e, t) in enumerate(L[a : a + n]):
        src.append((max(0.2, e - s), t))
        if k + 1 < n and L[a + k + 1][0] - e > 1.0:
            src.append((L[a + k + 1][0] - e, None))
    spoken = [i for i, x in enumerate(src) if x[1]]
    far = [(max(0.2, e - s), t) for s, e, t in other["lines"]]
    spots = {}
    if r.random() > 0.05:
        for _ in range(max(1, int(n * r.uniform(0.04, 0.2)))):
            i = r.choice(spoken)
            if i not in spots:
                talk = [src[j] for j in spoken]
                spots[i] = r.choice(kinds)(talk, spoken.index(i), r, far)
    rows = []
    for i, (length, t) in enumerate(src):
        rows += [(l, x, False) for l, x in spots.get(i, [])]
        rows.append((length, t, True))
    return rows


def show(rows):
    out, at = [], 0.0
    for n, (length, t, *_) in enumerate(rows, 1):
        out.append(f"{n} [{int(at // 60)}:{int(at % 60):02d} {length:.1f}s] {t if t else '(silence)'}")
        at += length
    return "\n".join(out)


def answer(rows):
    gone = [n for n, x in enumerate(rows, 1) if not x[2]]
    out = []
    for n in gone:
        if out and out[-1][1] == n - 1:
            out[-1][1] = n
        else:
            out.append([n, n])
    return ", ".join(str(a) if a == b else f"{a}-{b}" for a, b in out) or "none"


def read(text, n):
    gone = set()
    for a, b in re.findall(r"(\d+)(?:\s*-\s*(\d+))?", text.split("</think>")[-1]):
        a, b = int(a), int(b or a)
        if b - a < n:
            gone |= set(range(a, b + 1))
    return [i not in gone for i in range(1, n + 1)]


def points(keep, rows):
    """0-100: overlap in seconds with the original, for what stays and for what goes alike."""
    def overlap(side):
        both = sum(x[0] for k, x in zip(keep, rows) if k == side and x[2] == side)
        either = sum(x[0] for k, x in zip(keep, rows) if k == side or x[2] == side)
        return both / either if either else 1.0
    return 50 * (overlap(True) + overlap(False))


def rule(rows):
    """What can be done without understanding: long silences and lines that look like the next ones."""
    keep = []
    for i, (length, t, *_) in enumerate(rows):
        if t is None:
            keep.append(length < 2.0)
            continue
        later = [x[1] for x in rows[i + 1 : i + 6] if x[1]]
        a = t.lower()
        keep.append(not any(difflib.SequenceMatcher(None, a, b.lower()[: len(a) + 12]).ratio() > 0.72 for b in later))
    return keep


def chat(rows):
    return [{"role": "system", "content": SYSTEM}, {"role": "user", "content": show(rows)}]


def videos(path):
    with open(path, encoding="utf-8") as f:
        return [json.loads(x) for x in f]
