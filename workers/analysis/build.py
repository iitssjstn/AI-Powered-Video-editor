"""Turns the worker into a folder that runs without a Python installation.

Usage: python build.py <output folder>
"""

import subprocess
import sys
from pathlib import Path

here = Path(__file__).parent
out = Path(sys.argv[1]).resolve()
unused = ["av", "cv2", "matplotlib", "tkinter", "IPython", "pytest", "setuptools", "scipy", "pandas"]
subprocess.run(
    [
        sys.executable, "-m", "PyInstaller", "--noconfirm", "--clean", "--onedir", "--name", "worker",
        "--collect-all", "mediapipe", "--collect-data", "faster_whisper",
        *(x for m in unused for x in ("--exclude-module", m)),
        "--distpath", str(out), "--workpath", str(here / "build"), "--specpath", str(here / "build"),
        str(here / "cutline_worker.py"),
    ],
    check=True,
)
