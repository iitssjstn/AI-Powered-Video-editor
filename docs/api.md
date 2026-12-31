# API

Alles wat de interface doet, loopt via de REST API onder `/api/v1`. De volledige beschrijving staat in het draaiende programma:

- `/api/docs`: leesbare documentatie
- `/api/openapi.json`: OpenAPI 3

In het geïnstalleerde programma is het adres `http://127.0.0.1:47321`, zolang Cutline open is. Is die poort bezet, dan kiest het programma een andere; het actuele adres en de knop voor een API-key staan onder Instellingen, API en webhooks. Zonder venster draaien kan [als server](ontwikkelen.md#als-server-draaien), standaard op poort 8080.

## Toegang

Stuur bij elke aanvraag `Authorization: Bearer <API-key>`. Een key heeft een of meer rechten: `read`, `write`, `render`, `ai`, `admin`. Bij te veel aanvragen volgt status 429 met een `Retry-After`.

Fouten hebben altijd deze vorm:

```json
{ "error": { "status": 422, "message": "opdracht 1: op 500.00 s ligt geen clip om te splitsen" } }
```

## Een complete montage

```bash
API=http://127.0.0.1:47321/api/v1
AUTH="Authorization: Bearer $CUTLINE_KEY"

PROJECT=$(curl -s -H "$AUTH" -H 'Content-Type: application/json' \
  -d '{"name":"Automatisch"}' $API/projects | jq -r .id)

curl -s -H "$AUTH" -F file=@opname.mp4 "$API/media/upload?project_id=$PROJECT"

# De AI doet de montage
TASK=$(curl -s -H "$AUTH" -H 'Content-Type: application/json' \
  -d "{\"project_id\":\"$PROJECT\",\"prompt\":\"Maak een samenvatting van 3 minuten\",\"mode\":\"autopilot\"}" \
  $API/ai/tasks | jq -r .id)

curl -s -H "$AUTH" $API/tasks/$TASK

# Exporteren en downloaden
RENDER=$(curl -s -H "$AUTH" -H 'Content-Type: application/json' \
  -d '{"settings":{"container":"mp4","loudness_lufs":-14}}' $API/projects/$PROJECT/render | jq -r .id)

curl -s -H "$AUTH" -OJ $API/tasks/$RENDER/download
```

Zonder taalmodel kan het ook: voer losse tools uit met `POST /projects/{id}/tools/{tool}`, bijvoorbeeld `remove_silences`, `add_captions` of `make_shorts`. `GET /tools` geeft de lijst met hun invoer.

## Bewerken

`PATCH /projects/{id}/timeline` voert een reeks commando's uit, alles of niets:

```json
{
  "base_revision": 42,
  "commands": [
    { "type": "split", "time": 12.5 },
    { "type": "delete_ranges", "ranges": [{ "start": 3, "end": 5 }], "ripple": true }
  ]
}
```

Een video die je met `add_media` op een videotrack zet, krijgt vanzelf een gekoppelde geluidsclip op een audiotrack. Gekoppelde clips worden samen geknipt, verplaatst en verwijderd. Wil je dat niet, geef dan `"separate_audio": false` mee, of ontkoppel ze met `set_link`.

Een effect zet je erop met `{"type": "apply_effect", "effect": "glitch", "strength": 0.8, "start": 12.0, "end": 12.5}`. Zonder `start` en `end` geldt het voor hele clips, met `clip_ids` alleen voor die clips, en `"effect": "none"` haalt alles weer weg.

De tool `build_montage` schuift de randen van stukken een klein beetje op, zodat woorden heel blijven. Met `"exact": true` gebruikt hij precies jouw tijden.

`base_revision` is optioneel. Is het project intussen gewijzigd, dan krijg je status 409 en verandert er niets.

## Mijn stijl

`GET /style` geeft de regels die Cutline heeft geleerd (`rules`), wat pas één keer is opgevallen (`noticed`) en per video hoeveel van het werk van de AI bleef staan (`videos`, met `kept` van 0 tot 1).

| Aanvraag | Wat het doet |
|---|---|
| `POST /style/rules` met `{"text": "Geen muziek onder de intro"}` | Eigen regel toevoegen |
| `PUT /style/rules/{id}` met `{"enabled": false}`, `{"value": 0.4}` of `{"text": "…"}` | Regel uitzetten, het getal of de tekst wijzigen; `{"enabled": true}` bevestigt een vermoeden |
| `DELETE /style/rules/{id}` of `DELETE /style` | Eén regel of alles vergeten |
| `GET /style/examples` of `DELETE /style/examples` | Bewaarde montages downloaden (`made`, `final` en `recordings` per video) of wissen |
| `POST /tasks/{id}/rating` met `{"good": false, "reasons": ["cut_off"], "note": "…"}` | Een AI-opdracht beoordelen |

Montagetools volgen deze voorkeuren als je een instelling weglaat. Geef je zelf bijvoorbeeld `min_seconds` mee, dan geldt dat. Van exports met een API-key leert Cutline niet uit zichzelf, omdat daar meestal geen mens naar kijkt. Een beoordeling telt wel.

## Voortgang

- **WebSocket** `/api/v1/events`: berichten `task.updated`, `task.removed`, `project.updated`, `media.updated`, `style.updated` en `ai.message`.
- **Webhooks**: `task.completed`, `task.failed`, `task.cancelled` en `task.waiting_approval`. Controleer de afzender met `X-Cutline-Signature`: `sha256=` gevolgd door de HMAC-SHA256 van `<X-Cutline-Timestamp>.<body>` met het geheim van de webhook. Mislukte leveringen worden zes keer geprobeerd.

## Versies

Binnen `/api/v1` komen er alleen velden en adressen bij. Wijzigingen die bestaande programma's breken, krijgen `/api/v2`.
