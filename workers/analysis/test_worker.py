"""Runs the worker on generated speech and a public-domain portrait. Needs FFmpeg with flite."""

import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

# Set to keep downloaded models between runs.
MODELS = os.environ.get("CUTLINE_TEST_MODELS")
WORKER = Path(__file__).with_name("cutline_worker.py")
LINES = [
    ("slt", "Hello and welcome to this new video about video editing. Today I will show you how it works."),
    ("rms", "Thank you very much. I have been looking forward to this conversation for a long time."),
    ("slt", "So tell me, how did you get started with making films in the first place?"),
    ("rms", "Well, that is a long story. I bought my first camera when I was twelve years old."),
]


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-y", "-nostdin", "-loglevel", "error", *map(str, args)], check=True)


def worker(*args):
    out = subprocess.run([sys.executable, "-I", WORKER, *map(str, args)], capture_output=True, text=True)
    if out.returncode:
        raise AssertionError(out.stderr)


class Worker(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.dir = Path(self.temp.name)
        self.addCleanup(self.temp.cleanup)

    def run_worker(self, *args):
        out = self.dir / "out.json"
        worker(*args, "--output", out, "--models", MODELS or self.dir / "models")
        return json.loads(out.read_text())

    def talk(self):
        """Two voices taking turns; returns the file and when each one speaks."""
        words, parts, at = [], [], 0.0
        for i, (voice, text) in enumerate(LINES):
            part = self.dir / f"{i}.wav"
            ffmpeg("-f", "lavfi", "-i", f"flite=text='{text}':voice={voice}", "-af", "aresample=48000,apad=pad_dur=0.8", part)
            probe = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", part], capture_output=True, text=True)
            length = float(probe.stdout)
            words.append({"text": "x", "start": at + 0.1, "end": at + length - 0.9})
            parts.append(f"file '{part.as_posix()}'")
            at += length
        (self.dir / "list.txt").write_text("\n".join(parts))
        ffmpeg("-f", "concat", "-safe", "0", "-i", self.dir / "list.txt", self.dir / "talk.wav")
        return self.dir / "talk.wav", words

    def test_speech_becomes_words_with_times(self):
        sound, turns = self.talk()
        result = self.run_worker("transcribe", "--input", sound, "--model", "tiny")
        self.assertEqual(result["language"], "en")
        said = [w["text"].lower().strip(".,?!") for w in result["words"]]
        for word in ("welcome", "video", "conversation", "films", "camera"):
            self.assertIn(word, said)
        camera = result["words"][said.index("camera")]
        self.assertGreater(camera["start"], turns[3]["start"])
        self.assertLess(camera["end"], turns[3]["end"])

    def test_a_graphics_card_that_does_not_work_is_no_problem(self):
        spec = importlib.util.spec_from_file_location("cutline_worker", WORKER)
        w = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(w)
        tried = []

        def run(a, device):
            tried.append(device)
            if device == "cuda":
                raise RuntimeError("Library cublas64_12.dll is not found or cannot be loaded")
            return device

        w.transcribe_on = run
        auto = types.SimpleNamespace(device="auto")
        # A card without NVIDIA's libraries is not even tried.
        with mock.patch("ctranslate2.get_cuda_device_count", return_value=1), mock.patch("ctypes.CDLL", side_effect=OSError):
            self.assertEqual((w.transcribe(auto), tried), ("cpu", ["cpu"]))
        # One that fails halfway is given up.
        tried.clear()
        w.graphics_card = lambda: True
        self.assertEqual((w.transcribe(auto), tried), ("cpu", ["cuda", "cpu"]))

    def test_speakers_are_told_apart(self):
        sound, words = self.talk()
        (self.dir / "words.json").write_text(json.dumps(words))
        result = self.run_worker("diarize", "--input", sound, "--words", self.dir / "words.json")
        self.assertEqual([t["speaker"] for t in result["turns"]], [0, 1, 0, 1])

    def test_faces_and_objects_are_found(self):
        photo = Path(importlib.util.find_spec("matplotlib").origin).parent / "mpl-data/sample_data/grace_hopper.jpg"
        ffmpeg("-loop", "1", "-i", photo, "-filter_complex",
               "color=0x335577:s=1280x720:r=30[b];[0]scale=-2:600[p];[b][p]overlay=x='100+t*100':y=100", "-t", "4", self.dir / "v.mp4")
        result = self.run_worker("detect", "--input", self.dir / "v.mp4", "--duration", "4")
        self.assertEqual(len(result["faces"]), 4)
        x = [f["faces"][0]["box"][0] for f in result["faces"]]
        self.assertEqual(x, sorted(x), "the face moves to the right")
        self.assertIn("person", {o["label"] for f in result["objects"] for o in f["objects"]})


if __name__ == "__main__":
    unittest.main()
