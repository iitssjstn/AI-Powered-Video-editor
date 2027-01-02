# Cutline

Een video-editor waarin een AI-assistent het montagewerk kan doen, terwijl jij de controle houdt. Je monteert zelf op een tijdlijn, of je typt wat er moet gebeuren: “haal de stiltes eruit en maak er drie verticale video’s van”.

Cutline is een gewoon programma dat je installeert. Alles draait op je eigen computer: je video’s, de analyse en de export.

## Installeren

1. Ga naar [Releases](../../releases) en open **Nieuwste versie**.
2. Download het bestand voor jouw computer:
   - **Windows 10 of 11:** het bestand dat eindigt op `-setup.exe`
   - **Ubuntu, Debian of Linux Mint:** het bestand dat eindigt op `.deb`
3. Open het bestand en volg de stappen.

Windows kan waarschuwen voor een onbekende uitgever, omdat de installer niet digitaal ondertekend is. Kies dan **Meer informatie** en **Toch uitvoeren**. FFmpeg en de onderdelen voor beeld- en geluidsanalyse zitten in het programma.

Bij het eerste gebruik van spraakherkenning wordt eenmalig een spraakmodel gedownload (ongeveer 500 MB voor de standaardinstelling).

## Beginnen

1. Maak een project en klik op **Importeren**.
2. Sleep je video naar de tijdlijn.
3. Knip met `S`, verwijder met `Delete`, speel af met de spatiebalk. Alle toetsen staan onder Instellingen en zijn aan te passen.
4. Klik op **Exporteren**.

**Effecten** (tabblad Effecten links) zet je met één klik op een clip, of alleen op een moment vanaf de afspeelkop: looks zoals film, VHS en zwart-wit, effecten zoals glitch, schudden en greenscreen, bewegingen en overgangen. De AI kan ze ook gebruiken: “zet een glitch op het moment dat hij schrikt”.

**Snelle acties** (tabblad AI) werken meteen, zonder account of AI-model: stiltes verwijderen, ondertitelen, geluid verbeteren, verticaal maken, effecten, hoogtepunten en shorts.

Voor de **AI-chat** kies je onder Instellingen, AI-modellen een provider: Claude, OpenAI, Gemini, OpenRouter, Nvidia, of een model op je eigen computer via Ollama of LM Studio. Je bepaalt zelf hoeveel vrijheid de AI krijgt:

| Werkwijze | Wat er gebeurt |
|---|---|
| Voorstellen | De AI doet suggesties, jij vinkt aan wat wordt toegepast |
| Eerst een plan | De AI maakt een plan; jij past het aan of keurt het goed, daarna voert de AI het uit |
| Autopilot | De AI doet de hele montage en controleert het resultaat |

Je kunt live meekijken op de tijdlijn: elke knip, elk stuk dat verdwijnt en elke ondertitel die erbij komt. De snelheid kies je boven de tijdlijn.

**Mijn stijl.** Cutline leert van wat jij aan het werk van de AI verandert. Zet je knippen steeds iets later, haal je bepaalde effecten telkens weg of geef je ondertitels je eigen opmaak, dan wordt dat een regel waar de AI en de snelle acties zich aan houden. Eén keer iets veranderen valt op, twee keer maakt een regel. Je ziet alle regels onder Instellingen, Mijn stijl. Daar kun je ze aanpassen, uitzetten, vergeten of er zelf een bij typen. Je kunt het ook gewoon zeggen: “voortaan geen muziek onder de intro”. Is een video niet goed, klik dan op **Kan beter**, kies wat er mis was en laat hem opnieuw maken. Wat Cutline leert, blijft op je eigen computer.

**Opschonen met je eigen AI.** In het AI-paneel staat een knop die een ruwe opname opschoont: versprekingen, mislukte takes, herhalingen, gepraat dat niet voor de kijker is en lange stiltes gaan eruit. Dit doet een eigen model van Cutline, op je eigen computer, zonder provider en zonder kosten. De eerste keer wordt het basismodel gedownload (3 GB). Het werkt het snelst met een videokaart met 6 GB geheugen of meer. Je ziet wat er is weggehaald en kunt alles terugdraaien. Het model let op wat er gezegd wordt en niet op het beeld, en is getraind op Engelse video's. Zie [models](models/README.md).

**Lesmateriaal voor een eigen AI.** Cutline bewaart ook je verbeterde montages: wat de AI maakte, wat jij ervan maakte en wat er over de opname bekend is, zoals de uitgeschreven tekst. Daar kan later een eigen model mee worden getraind. De opname zelf wordt niet gekopieerd en er wordt niets verstuurd. Onder Instellingen, Mijn stijl zet je dit uit, sla je alles op als bestand of wis je het. Het bestand bevat wat er in je video's gezegd wordt, dus deel het alleen met wie je vertrouwt.

Elke stap van de AI is terug te draaien. Je originele bestanden worden nooit gewijzigd.

## Documentatie

- [Architectuur](docs/architectuur.md): opbouw, datamodel, beveiliging en keuzes
- [API](docs/api.md): Cutline aansturen vanuit andere programma’s
- [Ontwikkelen](docs/ontwikkelen.md): bouwen, testen en als server draaien
- [Roadmap](docs/roadmap.md): wat er is en wat nog komt
