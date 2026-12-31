# Ontwikkelen

## Nodig

Rust (stable), Node 22, FFmpeg 6 of nieuwer, en voor de AI-analyse Python 3.11 of nieuwer. Op Ubuntu ook `libfontconfig1-dev`, en voor het desktopvenster `libwebkit2gtk-4.1-dev librsvg2-dev`.

## Starten

```bash
python3 -m venv .venv && .venv/bin/pip install -r workers/analysis/requirements.txt
```

```bash
CUTLINE_WORKER=".venv/bin/python workers/analysis/cutline_worker.py" cargo run -p cutline-server
```

```bash
cd frontend && npm install && npm run dev
```

De interface draait dan op http://localhost:5173 en praat met de server op poort 8080.

Het desktopprogramma start je met `cargo run -p cutline-desktop`, nadat je de interface hebt gebouwd met `npm run build`.

## Testen

| Opdracht | Wat het controleert |
|---|---|
| `cargo test` | Bewerkingen, export op echte bestanden (beeld voor beeld), de API met een nagespeeld taalmodel |
| `cd frontend && npm test` | Of de voorbeeldspeler hetzelfde uitrekent als de exportengine |
| `cd frontend && npm run e2e` | De interface in een echte browser, en voorbeeld tegenover export |
| `python workers/analysis/test_worker.py` | Gezichten, objecten en sprekers |

Heb je `crates/core/src/eval.rs` aangepast? Pas dan ook `frontend/src/engine/eval.ts` aan en vernieuw de vergelijkingsgegevens met `UPDATE_FIXTURES=1 cargo test -p cutline-core`.

## Installers

De workflow `Installers` bouwt bij elke wijziging een installer voor Windows en Linux, installeert die op een schone machine en controleert met `cutline --check` of FFmpeg en de AI-onderdelen werken. Op `main` verschijnt het resultaat onder Releases als “Nieuwste versie”. Een vaste versie maak je met een tag:

```bash
git tag v0.1.0 && git push origin v0.1.0
```

## Als server draaien

`cutline-server` is dezelfde software zonder venster, bijvoorbeeld voor een team of voor automatische montage.

```bash
cd frontend && npm ci && npm run build && cd .. && cargo build --release -p cutline-server
```

Bij het eerste bezoek maak je het beheerdersaccount aan. Doe dit voordat je de server voor anderen bereikbaar maakt. Zet er een proxy met HTTPS voor en gebruik `CUTLINE_SECURE_COOKIES=true`. Gebruikers mogen zelf adressen van AI-providers instellen, ook binnen je netwerk (nodig voor lokale modellen); geef dus alleen accounts aan mensen die je vertrouwt.

| Variabele | Standaard | Betekenis |
|---|---|---|
| `CUTLINE_DATA` | `data` | Map voor database, media en exports |
| `CUTLINE_BIND` | `127.0.0.1:8080` | Adres en poort |
| `CUTLINE_WORKER` | leeg | Opdracht voor de analyse-worker |
| `CUTLINE_FFMPEG`, `CUTLINE_FFPROBE` | uit het systeempad | Andere FFmpeg gebruiken |
| `CUTLINE_IMPORT_DIR` | leeg | Map waaruit bestanden zonder kopie te gebruiken zijn |
| `CUTLINE_SECRET_KEY` | automatisch | 64 hexadecimale tekens voor de versleuteling van API-keys |
| `CUTLINE_ALLOW_REGISTRATION` | `false` | Mensen mogen zelf een account maken |
| `CUTLINE_ALLOW_PRIVATE_WEBHOOKS` | `false` | Webhooks naar interne adressen toestaan |
| `CUTLINE_SECURE_COOKIES` | `false` | Cookies alleen via HTTPS |
| `CUTLINE_THREADS`, `CUTLINE_MEDIA_JOBS`, `CUTLINE_RENDER_JOBS`, `CUTLINE_RENDER_PARALLEL` | naar processor | Hoeveel van de computer gebruikt mag worden |
| `CUTLINE_PROXY_HEIGHT` | `540` | Hoogte van voorbeeldversies |
| `CUTLINE_MAX_UPLOAD_BYTES`, `CUTLINE_REQUESTS_PER_MINUTE` | 200 GB, 1200 | Grenzen |

Bewaar bij een back-up de hele datamap, inclusief `secret.key`.
