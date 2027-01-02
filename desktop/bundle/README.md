Wat hier staat, gaat mee in de installer. De workflow `installers.yml` vult deze map:

- `ffmpeg/`: `ffmpeg` en `ffprobe`
- `worker/`: de analyse-worker, gemaakt met `workers/analysis/build.py`
- `llama/` en `editor/`: llama.cpp en het eigen model, opgehaald met `scripts/fetch-llama.sh`

Ontbreken ze, dan gebruikt het programma FFmpeg van het systeem en staan de AI-analyse en de eigen AI uit.
