"""Local analysis that needs machine-learning models.

Called by the server as a short-lived process: one command, one input file, one JSON result.
It reads only the given file and writes only the given output and the model directory.
Progress is printed as `progress <0-1>` lines on stdout.
"""

import argparse
import hashlib
import importlib.util
import json
import math
import os
import subprocess
import sys
import types
import urllib.request
from pathlib import Path

RATE = 16000

MODELS = {
    "face.tflite": (
        "https://storage.googleapis.com/mediapipe-models/face_detector/blaze_face_short_range/float16/1/blaze_face_short_range.tflite",
        "b4578f35940bf5a1a655214a1cce5cab13eba73c1297cd78e1a04c2380b0152f",
    ),
    "objects.tflite": (
        "https://storage.googleapis.com/mediapipe-models/object_detector/efficientdet_lite0/int8/1/efficientdet_lite0.tflite",
        "0720bf247bd76e6594ea28fa9c6f7c5242be774818997dbbeffc4da460c723bb",
    ),
    # Audio Spectrogram Transformer, which recognises what can be heard.
    "listen.onnx": (
        "https://huggingface.co/Xenova/ast-finetuned-audioset-10-10-0.4593/resolve/main/onnx/model_quantized.onnx",
        "807d244b58a30eaa89f0a721fb841619c696857aabe4eac93769bd0b61497f61",
    ),
}


def progress(value):
    print(f"progress {min(max(value, 0), 1):.4f}", flush=True)


def model_file(directory, name):
    url, sha = MODELS[name]
    path = Path(directory) / name
    if not path.exists():
        path.parent.mkdir(parents=True, exist_ok=True)
        with urllib.request.urlopen(url, timeout=60) as r:
            data = r.read()
        if hashlib.sha256(data).hexdigest() != sha:
            raise RuntimeError(f"het gedownloade model {name} klopt niet met de verwachte controlesom")
        tmp = path.with_suffix(f".{os.getpid()}.tmp")
        tmp.write_bytes(data)
        tmp.replace(path)
    return str(path)


def ffmpeg_read_all(args, sink):
    """Hand everything ffmpeg produces to `sink`, including a shorter last block."""
    for block in ffmpeg_read(args, 1 << 16, partial=True):
        sink(block)


def ffmpeg_read(args, size, partial=False):
    """Yield raw blocks of `size` bytes from ffmpeg."""
    ffmpeg = os.environ.get("CUTLINE_FFMPEG", "ffmpeg")
    cmd = [ffmpeg, "-nostdin", "-loglevel", "error", "-protocol_whitelist", "file,pipe", *args, "pipe:1"]
    with subprocess.Popen(cmd, stdout=subprocess.PIPE) as p:
        while True:
            block = p.stdout.read(size)
            if len(block) < size and not partial or not block:
                break
            yield block
    if p.returncode:
        raise RuntimeError("FFmpeg kon het bestand niet lezen")


def read_sound(np, path):
    """Mono 16 kHz samples between -1 and 1."""
    raw = bytearray()
    args = ["-i", path, "-vn", "-ac", "1", "-ar", str(RATE), "-f", "s16le"]
    ffmpeg_read_all(args, raw.extend)
    return np.frombuffer(raw, np.int16).astype(np.float32) / 32768


def without(*names):
    """Stands in for libraries that a dependency imports but that are never used here.
    Leaving them out saves hundreds of megabytes in the installer."""
    for name in names:
        sys.modules.setdefault(name, types.ModuleType(name))


def graphics_card():
    """Whether speech recognition can use an NVIDIA card. Seeing the card is not enough: NVIDIA's
    own libraries have to be there too, and most computers do not have those."""
    import ctypes

    import ctranslate2

    names = ["cublas64_12.dll", "cudnn64_9.dll"] if os.name == "nt" else ["libcublas.so.12", "libcudnn.so.9"]
    try:
        for name in names:
            ctypes.CDLL(name)
        return ctranslate2.get_cuda_device_count() > 0
    except (OSError, RuntimeError):
        return False


def transcribe(a):
    if a.device != "auto":
        return transcribe_on(a, a.device)
    if graphics_card():
        try:
            return transcribe_on(a, "cuda")
        except RuntimeError as e:  # out of memory, or a driver that is too old
            print(f"graphics card: {e}", file=sys.stderr)
    return transcribe_on(a, "cpu")


def transcribe_on(a, device):
    without("av")  # only for reading files, which FFmpeg does
    import numpy as np
    from faster_whisper import BatchedInferencePipeline, WhisperModel

    model = WhisperModel(
        a.model,
        device=device,
        compute_type="default" if device == "cuda" else "int8",
        download_root=str(Path(a.models) / "whisper"),
        cpu_threads=a.threads,
    )
    # Several stretches of speech at once: about twice as fast on a processor, with the same words.
    segments, info = BatchedInferencePipeline(model=model).transcribe(
        read_sound(np, a.input),
        batch_size=4,
        language=a.language or None,
        word_timestamps=True,
        vad_filter=True,
        condition_on_previous_text=False,
    )
    words = []
    for s in segments:
        for w in s.words or []:
            words.append(
                {"text": w.word.strip(), "start": round(w.start, 3), "end": round(w.end, 3), "confidence": round(w.probability, 3)}
            )
        progress(s.end / max(info.duration, 0.1))
    return {"language": info.language, "model": a.model, "words": [w for w in words if w["text"]]}


def detect(a):
    without("cv2", "matplotlib", "matplotlib.pyplot")  # only for drawing results on screen
    import mediapipe as mp
    import numpy as np
    from mediapipe.tasks import python as tasks
    from mediapipe.tasks.python import vision

    w, h = a.width, a.height
    face = vision.FaceDetector.create_from_options(
        vision.FaceDetectorOptions(
            base_options=tasks.BaseOptions(model_asset_path=model_file(a.models, "face.tflite")),
            min_detection_confidence=0.5,
        )
    )
    objects = vision.ObjectDetector.create_from_options(
        vision.ObjectDetectorOptions(
            base_options=tasks.BaseOptions(model_asset_path=model_file(a.models, "objects.tflite")),
            score_threshold=0.4,
            max_results=10,
        )
    )
    faces_out, objects_out = [], []
    args = ["-i", a.input, "-an", "-vf", f"fps={a.fps}:start_time=0,scale={w}:{h},format=rgb24", "-f", "rawvideo"]

    def box(b):
        return [round(b.origin_x / w, 4), round(b.origin_y / h, 4), round(b.width / w, 4), round(b.height / h, 4)]

    for i, raw in enumerate(ffmpeg_read(args, w * h * 3)):
        t = round(i / a.fps, 3)
        image = mp.Image(image_format=mp.ImageFormat.SRGB, data=np.frombuffer(raw, np.uint8).reshape(h, w, 3).copy())
        found = [
            {"box": box(d.bounding_box), "score": round(d.categories[0].score, 3)} for d in face.detect(image).detections
        ]
        if found:
            faces_out.append({"time": t, "faces": found})
        found = [
            {"label": d.categories[0].category_name, "box": box(d.bounding_box), "score": round(d.categories[0].score, 3)}
            for d in objects.detect(image).detections
        ]
        if found:
            objects_out.append({"time": t, "objects": found})
        progress(t / max(a.duration, 0.1))
    face.close()
    objects.close()
    return {"fps": a.fps, "faces": faces_out, "objects": objects_out}


# --- speaker separation -------------------------------------------------------------------


def mfcc(np, x):
    """20 mel-cepstral coefficients per 10 ms frame."""
    size, hop, bands = 400, 160, 40
    x = np.append(x[0], x[1:] - 0.97 * x[:-1])
    n = 1 + max(0, (len(x) - size) // hop)
    idx = np.arange(size)[None] + hop * np.arange(n)[:, None]
    power = np.abs(np.fft.rfft(x[idx] * np.hamming(size), 512)) ** 2
    mel = np.linspace(2595 * math.log10(1 + 80 / 700), 2595 * math.log10(1 + 7600 / 700), bands + 2)
    bins = np.floor(513 * 700 * (10 ** (mel / 2595) - 1) / RATE).astype(int)
    bank = np.zeros((bands, 257))
    for m in range(bands):
        lo, mid, hi = bins[m : m + 3]
        bank[m, lo:mid] = (np.arange(lo, mid) - lo) / max(mid - lo, 1)
        bank[m, mid:hi] = (hi - np.arange(mid, hi)) / max(hi - mid, 1)
    logs = np.log(power @ bank.T + 1e-8)
    k = np.arange(bands)
    basis = np.cos(np.pi / bands * (k + 0.5)[:, None] * np.arange(1, 21)[None])
    return logs @ basis


def pitch(np, x):
    """Median fundamental frequency (log2 Hz) by autocorrelation, 0 when unvoiced."""
    size, values = 640, []
    for i in range(0, len(x) - size, 320):
        f = x[i : i + size] - x[i : i + size].mean()
        energy = float(f @ f)
        if energy < 1e-3:
            continue
        spectrum = np.fft.rfft(f, 2048)
        r = np.fft.irfft(np.abs(spectrum) ** 2)[:size]
        lag = 40 + int(np.argmax(r[40:229]))
        if r[lag] > 0.4 * r[0]:
            values.append(math.log2(RATE / lag))
    return float(np.median(values)) if len(values) >= 5 else 0.0


def diarize(a):
    """Groups speech by voice timbre and pitch. An approximation that works for clearly
    different voices; it does not identify people."""
    import numpy as np

    x = read_sound(np, a.input).astype(np.float64)
    words = json.loads(Path(a.words).read_text())
    # Turn words into speech stretches, then into windows of about 1.6 seconds.
    stretches = []
    for w in words:
        if stretches and w["start"] - stretches[-1][1] < 0.35:
            stretches[-1][1] = w["end"]
        else:
            stretches.append([w["start"], w["end"]])
    windows = []
    for s, e in stretches:
        n = max(1, round((e - s) / 1.6))
        windows += [(s + (e - s) * i / n, s + (e - s) * (i + 1) / n) for i in range(n)]
    feats, spans = [], []
    for i, (s, e) in enumerate(windows):
        part = x[int(s * RATE) : int(e * RATE)]
        progress(0.9 * i / max(len(windows), 1))
        if len(part) < RATE * 0.4:
            continue
        c = mfcc(np, part)
        loud = c[:, 0] > np.percentile(c[:, 0], 30) if len(c) > 10 else slice(None)
        c = c[loud]
        feats.append(np.concatenate([c[:, 1:].mean(0), 0.5 * c[:, 1:].std(0), [pitch(np, part)]]))
        spans.append((s, e))
    if not feats:
        return {"speakers": 0, "turns": []}
    f = np.array(feats)
    voiced = f[:, -1] > 0
    f[~voiced, -1] = np.median(f[voiced, -1]) if voiced.any() else 0
    scale = f.std(0) + 1e-6
    f = (f - f.mean(0)) / scale
    f[:, -1] *= 3  # pitch separates voices best
    labels = cluster(np, f, a.speakers)
    order = {}
    turns = []
    for (s, e), l in zip(spans, labels):
        l = order.setdefault(int(l), len(order))
        if turns and turns[-1]["speaker"] == l and s - turns[-1]["end"] < 1.5:
            turns[-1]["end"] = round(e, 3)
        else:
            turns.append({"speaker": l, "start": round(s, 3), "end": round(e, 3)})
    return {"speakers": len(order), "turns": turns}


def cluster(np, f, wanted):
    """k-means for each candidate count, chosen by silhouette score."""
    n = len(f)
    if n < 4:
        return np.zeros(n, int)
    # Pairwise distances are only needed to score; sample long recordings.
    pick = np.random.default_rng(0).permutation(n)[:600]
    d = np.linalg.norm(f[pick][:, None] - f[pick][None], axis=2)

    def kmeans(k):
        best = None
        for seed in range(8):
            rng = np.random.default_rng(seed)
            centers = [f[rng.integers(n)]]
            for _ in range(k - 1):
                dist = np.min([((f - c) ** 2).sum(1) for c in centers], axis=0)
                centers.append(f[rng.choice(n, p=dist / dist.sum())] if dist.sum() > 0 else f[rng.integers(n)])
            centers = np.array(centers)
            for _ in range(40):
                labels = ((f[:, None] - centers[None]) ** 2).sum(2).argmin(1)
                new = np.array([f[labels == j].mean(0) if (labels == j).any() else centers[j] for j in range(k)])
                if np.allclose(new, centers):
                    break
                centers = new
            cost = ((f - centers[labels]) ** 2).sum()
            if best is None or cost < best[0]:
                best = (cost, labels)
        return best[1]

    def silhouette(labels):
        l = labels[pick]
        scores = []
        for i in range(len(l)):
            same = l == l[i]
            if same.sum() < 2:
                scores.append(0)
                continue
            inner = d[i][same].sum() / (same.sum() - 1)
            outer = min((d[i][l == o].mean() for o in set(l.tolist()) if o != l[i]), default=0)
            scores.append((outer - inner) / max(inner, outer, 1e-9))
        return float(np.mean(scores))

    if wanted:
        return kmeans(min(wanted, n))
    options = [(silhouette(kmeans(k)), k) for k in range(2, min(6, n // 2) + 1)]
    score, k = max(options)
    return kmeans(k) if score > 0.18 else np.zeros(n, int)


def listener(path):
    """The sound model, giving what it makes of a sound instead of a name for it."""
    import onnxruntime

    def field(number, data):
        size = bytes([len(data)]) if len(data) < 128 else bytes([len(data) & 127 | 128, len(data) >> 7])
        return bytes([number << 3 | 2]) + size + data

    # Adds the last layer before the names as an output. Two ONNX files after each other are one.
    layer = b"/audio_spectrogram_transformer/layernorm/Add_1_output_0"
    model = Path(path).read_bytes() + field(7, field(12, field(1, layer)))
    net = onnxruntime.InferenceSession(model, providers=["CPUExecutionProvider"])
    return lambda x: net.run([layer.decode()], {"input_values": x})[0][:, 0]


def spectrum(np, x):
    """Ten seconds of sound as the model expects it: 128 mel bands, a hundred times a second."""
    mel = lambda f: 1127 * np.log(1 + f / 700)  # noqa: E731
    f = mel(np.arange(256) * RATE / 512)
    edges = np.linspace(mel(20.0), mel(8000.0), 130)
    low, mid, high = edges[:-2, None], edges[1:-1, None], edges[2:, None]
    bank = np.maximum(0, np.minimum((f - low) / (mid - low), (high - f) / (high - mid)))
    frames = np.lib.stride_tricks.sliding_window_view(x, 400)[::160][:1024].astype(np.float64)
    frames = frames - frames.mean(1, keepdims=True)
    frames = np.concatenate([frames[:, :1] * 0.03, frames[:, 1:] - 0.97 * frames[:, :-1]], 1) * np.hanning(400)
    power = np.abs(np.fft.rfft(frames, 512))[:, :256] ** 2
    out = np.log(np.maximum(power @ bank.T, 1.1920929e-07)).astype(np.float32)
    return (np.pad(out, ((0, 1024 - len(out)), (0, 0))) + 4.2677393) / (4.5689974 * 2)


def judge(np, p, x):
    """Cutline's own model: how much viewers would like to see each second again."""
    norm = lambda n, x: (x - x.mean(-1, keepdims=True)) / np.sqrt(x.var(-1, keepdims=True) + 1e-5) * p[n + ".g"] + p[n + ".o"]  # noqa: E731
    line = lambda n, x: x @ p[n + ".w"] + p[n + ".b"]  # noqa: E731
    h = norm("in", line("a", x) + p["v.b"])
    t, d = h.shape
    for i in range(int(p["blocks"])):
        b = f"b{i}."
        y = line(b + "c1", norm(b + "n1", h))
        y = y[:, :d] / (1 + np.exp(-y[:, d:]))
        gap, kernel = 2**i, p[b + "c"][:, 0]
        wide = np.pad(y, ((4 * gap, 4 * gap), (0, 0)))
        y = sum(wide[k * gap : k * gap + t] * kernel[k] for k in range(9))
        h = h + line(b + "c2", y / (1 + np.exp(-y)))
        q, k, v = (z.reshape(t, 4, -1).transpose(1, 0, 2) for z in np.split(line(b + "q", norm(b + "n2", h)), 3, -1))
        s = q @ k.transpose(0, 2, 1) / math.sqrt(d / 4)
        s = np.exp(s - s.max(-1, keepdims=True))
        h = h + line(b + "o", ((s / s.sum(-1, keepdims=True)) @ v).transpose(1, 0, 2).reshape(t, d))
        y = line(b + "f1", norm(b + "n3", h))
        y = 0.5 * y * (1 + np.tanh(math.sqrt(2 / math.pi) * (y + 0.044715 * y**3)))
        h = h + line(b + "f2", y)
    return line("h", norm("out", h))[:, 0]


def taste(a):
    """A score per second for what viewers like, from sound alone."""
    import numpy as np

    sound = read_sound(np, a.input)
    seconds = max(1, math.ceil(len(sound) / RATE))
    hear = listener(model_file(a.models, "listen.onnx"))
    with np.load(a.weights) as f:
        p = {k: f[k] for k in f.files}
    step = 5
    at = np.arange(0, seconds + step, step)
    heard = []
    for n, j in enumerate(at):
        x = np.zeros(int(10.24 * RATE), np.float32)
        start = (j - 5) * RATE
        part = sound[max(start, 0) : max(start + len(x), 0)]
        x[max(-start, 0) : max(-start, 0) + len(part)] = part
        heard.append(hear(spectrum(np, x)[None])[0])
        progress((n + 1) / len(at))
    heard = (np.stack(heard) - p["mean"]) / p["spread"]
    each = np.stack([np.interp(np.arange(seconds), at, heard[:, k]) for k in range(heard.shape[1])], 1)
    # It knows videos of a few minutes, so a long recording goes in overlapping stretches that
    # are brought to the same level where they overlap.
    size, half = 300, 150
    score, seen = np.zeros(seconds), np.zeros(seconds)
    for start in range(0, max(1, seconds - half), half):
        end = min(start + size, seconds)
        new = judge(np, p, each[start:end])
        known = seen[start:end] > 0
        if known.any():
            new = new + (score[start:end][known] / seen[start:end][known] - new[known]).mean()
        score[start:end] += new
        seen[start:end] += 1
    return {"seconds": [round(float(v), 4) for v in score / np.maximum(seen, 1)]}


def status(_):
    has = lambda name: importlib.util.find_spec(name) is not None  # noqa: E731
    return {"transcribe": has("faster_whisper"), "detect": has("mediapipe"), "diarize": has("numpy")}


def selftest(_):
    """Loads every library for real; an incomplete installation fails here."""
    without("av", "cv2", "matplotlib", "matplotlib.pyplot")
    import ctranslate2
    import mediapipe  # noqa: F401
    import numpy as np
    import onnxruntime  # noqa: F401
    from faster_whisper import WhisperModel  # noqa: F401
    from faster_whisper.vad import get_speech_timestamps
    from mediapipe.tasks.python import vision  # noqa: F401

    # Runs the bundled voice detector, which needs its model file and the ONNX runtime.
    get_speech_timestamps(np.zeros(RATE, np.float32))
    return {"ok": True, "compute": sorted(ctranslate2.get_supported_compute_types("cpu"))}


def main():
    p = argparse.ArgumentParser()
    p.add_argument("command", choices=["status", "selftest", "transcribe", "detect", "diarize", "taste"])
    p.add_argument("--input")
    p.add_argument("--output")
    p.add_argument("--weights")
    p.add_argument("--models", default="models")
    p.add_argument("--model", default="small")
    p.add_argument("--language", default="")
    p.add_argument("--device", default="auto")
    p.add_argument("--threads", type=int, default=0)
    p.add_argument("--width", type=int, default=640)
    p.add_argument("--height", type=int, default=360)
    p.add_argument("--fps", type=float, default=1.0)
    p.add_argument("--duration", type=float, default=0)
    p.add_argument("--words")
    p.add_argument("--speakers", type=int, default=0)
    a = p.parse_args()
    try:
        result = {"status": status, "selftest": selftest, "transcribe": transcribe, "detect": detect, "diarize": diarize, "taste": taste}[a.command](a)
    except ImportError as e:
        sys.exit(f"Python-onderdeel '{e.name}' is niet geïnstalleerd")
    except Exception as e:  # the server shows the last line to the user
        sys.exit(f"{type(e).__name__}: {str(e).splitlines()[0][:300] if str(e) else 'unknown error'}")
    if a.output:
        Path(a.output).write_text(json.dumps(result))
    else:
        print(json.dumps(result))


if __name__ == "__main__":
    main()
