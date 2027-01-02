# Het eigen model van Cutline

`cutline-editor.gguf` is wat de eigen AI van Cutline heeft geleerd: een laagje (LoRA, rang 16) bovenop [Qwen3.5-4B](https://huggingface.co/Qwen/Qwen3.5-4B) (Apache 2.0). Het basismodel zelf wordt bij het eerste gebruik gedownload, zie `crates/server/src/own.rs`.

**Training.** Transcripties van ruim 10.000 YouTube-video's met een Creative Commons-licentie, uit [FineVideo](https://huggingface.co/datasets/HuggingFaceFV/finevideo). De computer maakte ze expres rommelig met valse starts, mislukte takes, herhalingen, gepraat achter de camera, vreemde stukken en stiltes. Het model leerde aanwijzen wat er weer uit moet.

**Examen** met 2 × 60 opnames van makers die niet in de training zaten, in punten van 0 tot 100:

| | Bekende fouten | Nieuwe soorten fouten |
|---|---|---|
| Niets doen | 43 | 46 |
| Vaste regels | 66 | 40 |
| Qwen3.5-4B zonder training | 49 | 60 |
| Dit model | 94 | 72 |

**Grenzen.** De fouten in het examen zijn door de computer gemaakt, niet door mensen. De voorbeelden zijn Engels. Het model leest alleen tekst en stiltes: het ziet geen beeld, en kiest niet welke stukken het leukst zijn.

## De smaak: `cutline-taste.npz`

Een klein model dat hoort welke momenten kijkers graag terugzien. Het krijgt per seconde de kenmerken van de [Audio Spectrogram Transformer](https://huggingface.co/MIT/ast-finetuned-audioset-10-10-0.4593), die bij het eerste gebruik wordt gedownload (91 MB).

**Training.** 9.000 YouTube-video's met per seconde hoe vaak kijkers dat stuk terugkeken: [Mr. HiSum](https://github.com/MRHiSum/MR.HiSum) in de bewerking van [TripleSumm](https://huggingface.co/datasets/hminjeong/TripleSumm-Mr.HiSum) (CC BY 4.0).

**Grenzen.** De voorbeelden duren 2 tot 5 minuten; een stream van uren wordt in stukken beoordeeld. Wat kijkers terugkijken is niet altijd wat een maker zou kiezen.
