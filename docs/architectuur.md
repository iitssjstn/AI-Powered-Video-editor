# Architectuur

## Overzicht

```
 desktop (Tauri-venster)          andere programma's
          │                              │
          ▼                              ▼
 ┌─────────────────────── REST API + WebSocket ───────────────────────┐
 │ crates/server   projecten · media · taken · AI-tools · webhooks     │
 └──────┬──────────────────┬──────────────────┬──────────────────┬─────┘
        ▼                  ▼                  ▼                  ▼
  crates/core        crates/media        crates/ai        workers/analysis
  tijdlijn,          FFmpeg, analyse,    taalmodellen,    Whisper, gezichten,
  commando's,        compositor,         agent-loop       objecten, sprekers
  evaluatie          export                               (apart proces)
```

| Map | Inhoud |
|---|---|
| `crates/core` | Het tijdlijnmodel, de bewerkingscommando's en de regels voor hoe een moment eruitziet en klinkt. Geen bestanden, netwerk of database. |
| `crates/media` | Alles met mediabestanden: uitlezen, voorbeeldversies, signaalanalyse, beeld samenstellen, geluid mixen, exporteren. |
| `crates/ai` | Eén berichtformaat voor drie protocollen (Anthropic, OpenAI-compatibel, Gemini) en de loop waarin een model tools aanroept. Weet niets van video. |
| `crates/server` | API, opslag, takenwachtrij en de montagetools. Bruikbaar als library en als programma. |
| `desktop` | Het installeerbare programma: start de server in hetzelfde proces en toont hem in een venster. |
| `frontend` | De interface (React, TypeScript, Tailwind) met de realtime speler. |
| `workers/analysis` | Python-worker voor modellen die alleen daar goed beschikbaar zijn. |

## Belangrijke keuzes

**Voorbeeld en export volgen dezelfde regels.** `crates/core/src/eval.rs` bepaalt welke lagen op een moment zichtbaar zijn, waar en met welke kleur. De export gebruikt dat direct; `frontend/src/engine/eval.ts` is dezelfde logica in TypeScript. Twee tests bewaken dit: één vergelijkt de uitkomsten getal voor getal, één vergelijkt het voorbeeldscherm in een echte browser met het beeld van de exportengine, inclusief het framenummer. Teksten worden door de exportengine getekend en als afbeelding in het voorbeeld gebruikt.

**Eigen compositor in plaats van FFmpeg-filters.** FFmpeg decodeert en codeert; het samenstellen gebeurt in Rust. Zo blijft een montage met honderden knippen uit een urenlange opname werken: alleen de clips die op dat moment nodig zijn, staan open.

**Alles is een commando.** Interface, AI en API wijzigen de tijdlijn via dezelfde commando's. Een reeks commando's wordt helemaal uitgevoerd of helemaal niet, en het resultaat wordt altijd gecontroleerd. Elke wijziging is een nieuwe versie; daarop zijn ongedaan maken, versiegeschiedenis en automatisch opslaan gebaseerd.

**Beeld en geluid zijn gekoppelde clips.** Een video komt als twee clips op de tijdlijn met dezelfde `link`. Knippen, slepen, trimmen en verwijderen gebeurt met de hele groep. Bij een knip krijgen de delen erna een nieuwe, afgeleide link, zodat elk paar bij elkaar blijft. Los geluid overschrijft nooit iets anders op een audiotrack, zoals muziek; het zoekt dan een andere track.

**Live meekijken is alleen weergave.** De server voert een bewerking in één keer uit. `frontend/src/engine/live.ts` vergelijkt de versie ervoor met die erna en maakt daar losse stappen van: knippen, markeren, dichtschuiven, toevoegen. Zo werkt het voor elke tool, en kun je het altijd overslaan.

**Zuinig met aanvragen aan taalmodellen.** Cutline analyseert eerst zelf en zet analyse, hoogtepunten en transcript in het eerste bericht. Met de tool `edit_video` geeft het model de hele montage in één keer door.

**Effecten bestaan één keer.** `crates/core/src/effects.rs` vertaalt een kant-en-klaar effect naar gewone waarden en keyframes. De interface, de AI en de API gebruiken hetzelfde commando `apply_effect`. De rekenregels per pixel staan in `compose.rs` (export) en `compositor.ts` (voorbeeld); de test `parity.spec.ts` vergelijkt elk effect in beide.

**Knippen om woorden heen.** `crates/media/src/speech.rs` bepaalt uit geluid en transcript samen waar echt niemand praat. Gekozen stukken schuiven een klein beetje op, zodat het eerste en laatste woord heel blijven. Stukken die op elkaar aansluiten blijven één clip, en een pauze gaat er alleen uit als dat genoeg tijd scheelt.

**Eerst het einde, dan de lengte.** Een gewenste lengte is een richtlijn. Cutline zoekt zelf mogelijke eindes (een afscheid, een conclusie, het laatste sterke moment) en geeft die mee aan het model, dat het einde als eerste kiest. De controle achteraf meldt het als een video midden in een zin stopt.

**Leren door te vergelijken, niet door te trainen.** Bij elke automatische versie bewaart Cutline welke opdracht hem maakte en met welke voorkeuren (`revisions.task_id`, `revisions.taste`). Exporteert de gebruiker een video of beoordeelt hij hem goed, dan vergelijkt `crates/core/src/taste.rs` elke stap van de AI met wat ervan over is.

- Vergeleken wordt op bronmoment (“seconde 12,3 van die opname”), niet op clipnummer of plek. Verplaatsen, knippen en opschuiven verstoort het dus niet. Versies die ongedaan zijn gemaakt en voorstellen die niet zijn gekozen tellen mee, want ook dat zegt iets.
- Alleen wat de AI deed kan worden gecorrigeerd. Wie om ondertitels vraagt en daarna zelf verder knipt, levert daarmee geen kritiek op het knippen.
- `derive` maakt uit de laatste zes video’s regels. Nieuwe video’s wegen zwaarder, zodat smaak kan veranderen. Eén correctie is een vermoeden, twee maken een regel. Een oordeel of een uitgesproken wens geldt meteen. Regels worden steeds opnieuw afgeleid; in de database staan alleen de waarnemingen per video (`style_lessons`) en de keuzes van de gebruiker (`style_rules`).
- Regels werken op twee manieren: als standaardwaarden van de montagetools (`Taste`), ook zonder taalmodel, en als tekst in het eerste bericht aan het model. Dat kost geen extra aanvraag. De opdracht zelf gaat altijd voor.
- Een model kan een regel negeren of vergeten. Daarom slaat `edit_video` over wat de gebruiker nooit wil, tenzij het onderwerp in de opdracht staat, en meldt het wat er nog ontbreekt.

Een eigen model trainen is bewust niet de eerste stap. Dat vraagt duizenden goede voorbeelden, en met minder wordt een klein model al snel slechter in het aanroepen van tools. De test `crates/server/tests/style.rs` laat een nagebootste gebruiker met een vaste smaak vijf video’s corrigeren en eist dat er steeds minder te doen is.

**SQLite in plaats van PostgreSQL.** Cutline is een programma dat je installeert. Een aparte databaseserver zou dat onnodig ingewikkeld maken. SQLite zit in het programma. De keerzijde: één serverproces per database. Voor een editor en voor een server met een klein team is dat ruim genoeg.

**Export in stukken.** Een video wordt in delen van acht seconden gemaakt. Die delen lopen parallel, en na een onderbreking gaat de export verder bij het eerste ontbrekende deel.

## Datamodel

Tijden op de tijdlijn zijn seconden, vastgezet op hele beelden van het project.

```
Timeline ─ settings (formaat, beeldsnelheid, achtergrond), markers, master_volume_db
  └─ Track (video | audio | subtitle) ─ volume, balans, dempen, solo, verbergen, vergrendelen
       └─ Clip ─ start, duration
            ├─ content: media (bron, beginpunt, snelheid) | text | solid
            ├─ transform, color, effects, audio
            ├─ transition_in
            ├─ link (gekoppelde clips, zoals beeld en geluid)
            └─ keyframes per eigenschap
```

| Tabel | Doel |
|---|---|
| `users`, `sessions`, `api_keys` | Toegang. Tokens staan er alleen als hash in. |
| `projects`, `revisions` | Projecten en al hun versies (de laatste 500, benoemde versies blijven altijd) |
| `media`, `project_media` | Bronbestanden en in welke projecten ze zitten |
| `analyses` | Eén resultaat per bestand en soort, met het model waarmee het is gemaakt |
| `tasks`, `messages` | Achtergrondwerk en de AI-chat |
| `style_lessons`, `style_rules` | Wat er per video is geleerd, en welke regels de gebruiker zelf koos of uitzette |
| `ai_usage`, `audit_log` | Verbruik, kosten en alle acties van de AI |
| `providers`, `profiles`, `webhooks`, `webhook_deliveries` | Instellingen |

Wijzigingen aan de database zijn genummerde bestanden in `crates/server/migrations` en worden bij het starten uitgevoerd.

## Van opdracht tot montage

1. De AI krijgt een overzicht van de media, de tijdlijn, het gekozen profiel en de opdracht. Geen bestanden en geen bestandspaden.
2. Het model roept tools aan, zoals `find_highlights`, `build_montage` of `edit_timeline`. Elke aanroep wordt gecontroleerd; een fout gaat als uitleg terug naar het model.
3. In de werkwijze “Eerst een plan” weigert de server elke bewerking tot het plan is goedgekeurd. In “Voorstellen” werkt de AI op een kopie.
4. Met `check_result` controleert de AI lengte, gaten, zwarte beelden, leessnelheid van ondertitels en volume, en eventueel laat een tweede model het resultaat beoordelen.

## Analyse

| Wat | Hoe | Waar |
|---|---|---|
| Scènes, beweging, beeldkwaliteit, herhaalde shots | Eigen algoritme op verkleinde beelden | Lokaal |
| Volume, pieken, stiltes, golfvorm | Eigen algoritme | Lokaal |
| Spraak naar tekst met woordtijden | faster-whisper, of een OpenAI-compatibele provider | Lokaal, tenzij je anders kiest |
| Gezichten en objecten | MediaPipe | Lokaal |
| Sprekers onderscheiden | Stemkleur en toonhoogte, geclusterd | Lokaal. Benadering: werkt bij duidelijk verschillende stemmen |
| Scènes beschrijven, belangrijke gespreksmomenten | Taalmodel | Het model dat je kiest |

Resultaten blijven bewaard. Hetzelfde bestand wordt niet opnieuw geanalyseerd.

## Beveiliging en privacy

- Bronbestanden worden alleen gelezen. Alles wat Cutline maakt, staat in een eigen map.
- De AI heeft geen toegang tot bestanden, terminal of netwerk, alleen tot de montagetools. Tekst uit transcripts en bestandsnamen geldt voor het model als materiaal, niet als opdracht.
- Je bepaalt apart of transcripts, beelden en geluid naar externe providers mogen. De server dwingt dit af. Met “Alles lokaal houden” wordt geen externe provider gebruikt.
- API-keys zijn versleuteld opgeslagen (AES-256-GCM) en gaan alleen naar het adres waarvoor ze zijn ingevoerd.
- Mediabestanden worden geopend met een vaste lijst van formaten. Afspeellijsten, die naar andere bestanden kunnen verwijzen, worden geweigerd.
- Het programma is alleen bereikbaar vanaf je eigen computer. Als server zijn er accounts met rollen, en ziet iedere gebruiker alleen eigen projecten.
- Webhooks naar interne adressen zijn standaard geblokkeerd.
