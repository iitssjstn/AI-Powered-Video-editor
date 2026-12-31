Wat hier staat, gaat mee in de installer. De workflow `installers.yml` vult deze map:

- `ffmpeg/`: `ffmpeg` en `ffprobe`
- `worker/`: de analyse-worker, gemaakt met `workers/analysis/build.py`

Ontbreken ze, dan gebruikt het programma FFmpeg van het systeem en staat de AI-analyse uit.
