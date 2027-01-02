# Training van de eigen AI, en waar we gebleven zijn

Dit zijn de scripts zoals ze zijn gebruikt. Ze horen niet bij het programma en staan hier zodat het werk niet verloren gaat. Sommige bevatten nog vaste mappen die je moet aanpassen. De lesbestanden zelf staan er niet bij; `teksten_ophalen.py` en `fetch.py` halen ze opnieuw op.

- `opschonen/`: het laagje bovenop Qwen3.5-4B dat versprekingen en rommel weghaalt. Draait op een NVIDIA-kaart vanaf 12 GB; duurde ongeveer 5 uur. Resultaat: `models/cutline-editor.gguf`. Voor het omzetten naar GGUF moeten in llama.cpp (`conversion/qwen.py`) de twee regels van `_SHARED_INPUT_MERGES` bij Qwen3.5 leeg zijn, anders past het laagje niet op het basismodel.
- `smaak/`: het model dat hoort wat kijkers graag terugzien. Resultaat: `models/cutline-taste.npz`, gemaakt met `train.py` en `export.py`.

## Stand

Versie 0.5.1 is uitgebracht. Op de branch `claude/jolly-hopper-qn23yv` staat daarna nog, niet uitgebracht:

- **Cutline AI (Local)** in het keuzemenu van de chat: een opdracht met een lengte, een profiel en aanwijzingen.
- Momenten kiezen op gehoor, met `cutline-taste.npz`.

Dit is getest met een nagemaakt model, nog niet van begin tot eind met de echte modellen.

## Nog te doen

1. Een hele opdracht proberen met de echte modellen, zoals een video van 25 minuten uit een stream.
2. Nagaan of `rate` in `own.rs` een gevraagd onderwerp echt terugvindt. Zonder onderwerp scoorde tekst niet beter dan gokken.
3. `smaak/train_a.py` afmaken: een versie die alleen op geluid is getraind. De huidige leerde van geluid en beeld samen.
4. Dan de versie ophogen, uitbrengen en testen op een echte stream.
