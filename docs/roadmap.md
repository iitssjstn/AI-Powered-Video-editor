# Roadmap

Status van de vier fasen, en wat er bewust nog niet in zit.

## Wat er is

**Fase 1, fundament.** Projecten, import (video, audio, afbeeldingen), realtime voorbeeld, tijdlijn met meerdere tracks, knippen, trimmen, splitsen, samenvoegen, slepen met magnetisch uitlijnen, overgangen, effecten en looks, tekst, ongedaan maken, versiegeschiedenis, automatisch opslaan, export, REST API.

**Fase 2, AI.** Acht soorten providers met eigen keys en een model per taak, transcriptie, analyse van beeld en geluid, AI-chat, 27 montagetools, kosten per opdracht, privacy-instellingen.

**Fase 3, professioneel.** Keyframes met verloop, kleurcorrectie en looks, vervaging en vignet, mixer met solo en meters, ruisonderdrukking en stemverbetering, voorbeeldversies van grote bestanden, hardwarematige codering met terugval op de processor.

**Fase 4, automatisering.** Drie werkwijzen (voorstellen, eerst een plan, autopilot), live meekijken terwijl de AI monteert, leren van wat de gebruiker verandert (Mijn stijl), hoogtepunten, shorts die gezichten volgen, tien ingebouwde montageprofielen plus eigen profielen, webhooks.

## Nog niet op echte systemen getest

De code is er, maar deze onderdelen konden tijdens de ontwikkeling niet in het echt worden uitgeprobeerd:

- **Video-encoders van NVIDIA, Intel en AMD.** Het programma test bij het starten welke encoder werkt en valt anders terug op de processor.
- **De AI-providers zelf.** De drie protocollen zijn getest tegen een nagebouwde server, niet met echte accounts.

## Volgende stappen

1. Snelheidsverloop binnen een clip en eigen LUT-bestanden.
2. Tekst bewerken als transcript: woorden verwijderen in de tekst en zo de video knippen.
3. Installers digitaal ondertekenen, en automatisch bijwerken.
4. macOS-versie.
5. Projecten delen tussen gebruikers op een server.
6. Betere sprekerherkenning met een getraind stemmodel.
7. Onderbroken uploads hervatten.
8. Verschillende stijlen naast elkaar, bijvoorbeeld per kanaal. Nu is er alleen onderscheid tussen horizontaal en verticaal.

9. Een eigen AI die leert monteren van bewaarde montages. Een eerste model, getraind op 9.000 openbare video's (Mr. HiSum, CC BY 4.0, kenmerken van TripleSumm), was op 50 door mensen beoordeelde video's (TVSum) niet beter dan de huidige puntentelling: 0,13 tegen 0,14. Het zit daarom niet in Cutline. Openbare voorbeelden laten zien wat kijkers terugspoelen, niet hoe een editor knipt.

## Afwijkingen van het oorspronkelijke plan

- **SQLite in plaats van PostgreSQL, en geen Docker.** Cutline is een programma dat je installeert. Een databaseserver of container past daar niet bij. Zie [architectuur](architectuur.md#belangrijke-keuzes).
- **MediaPipe in plaats van ONNX-modellen** voor gezichten en objecten: kant-en-klare, vrij te gebruiken modellen die snel zijn op een gewone processor.
