"""Leert een bestaand model monteren, op je eigen videokaart. Stoppen mag altijd; hij gaat later verder waar hij was."""
import argparse, json, os, random, sys, time
from pathlib import Path

os.environ.setdefault("PYTORCH_CUDA_ALLOC_CONF", "expandable_segments:True")
os.environ.setdefault("TOKENIZERS_PARALLELISM", "false")
# These need parts that only exist for Linux. The normal way of calculating gives the same result.
os.environ["USE_HUB_KERNELS"] = "NO"
import torch
from peft import LoraConfig, PeftModel, get_peft_model
from transformers import AutoModelForCausalLM, AutoTokenizer, BitsAndBytesConfig, logging

import spel

logging.set_verbosity_error()
HERE = Path(__file__).parent
OUT = HERE / "resultaat"


def say(*x):
    print(*x, flush=True)


def load(name, cpu, adapter=None, train=False):
    tok = AutoTokenizer.from_pretrained(name)
    if cpu:
        model = AutoModelForCausalLM.from_pretrained(name, dtype=torch.bfloat16)
    else:
        kind = torch.bfloat16 if torch.cuda.is_bf16_supported() else torch.float16
        small = BitsAndBytesConfig(load_in_4bit=True, bnb_4bit_quant_type="nf4", bnb_4bit_use_double_quant=True, bnb_4bit_compute_dtype=kind)
        model = AutoModelForCausalLM.from_pretrained(name, quantization_config=small, dtype=kind, device_map={"": 0})
    if train:
        # Uses far less memory: nothing of the model itself changes, and steps in between are worked out again.
        model.requires_grad_(False)
        model.gradient_checkpointing_enable({"use_reentrant": False})
        model.enable_input_require_grads()
        model.config.use_cache = False
    if adapter:
        model = PeftModel.from_pretrained(model, adapter, is_trainable=train)
    elif train:
        model = get_peft_model(model, LoraConfig(r=16, lora_alpha=32, lora_dropout=0.05, target_modules="all-linear", task_type="CAUSAL_LM"))
    return tok, model


def encode(tok, rows, limit):
    """The question and the answer as numbers. Only the answer counts for learning."""
    ask = tok.apply_chat_template(spel.chat(rows), tokenize=False, add_generation_prompt=True, enable_thinking=False)
    a = tok(ask, add_special_tokens=False)["input_ids"]
    b = tok(spel.answer(rows) + "<|im_end|>", add_special_tokens=False)["input_ids"]
    return (a, b) if len(a) + len(b) <= limit else None


def minutes(s):
    return f"{s / 3600:.1f} uur" if s > 5400 else f"{max(1, round(s / 60))} min"


def train(a):
    OUT.mkdir(exist_ok=True)
    state_file = OUT / "stand.pt"
    state = torch.load(state_file, map_location="cpu", weights_only=True) if state_file.exists() else {"step": 0}
    if state["step"] >= a.steps:
        return say("De training was al klaar.")
    say(f"Model laden ({a.model}). De eerste keer wordt het gedownload; dat duurt even.")
    tok, model = load(a.model, a.cpu, str(OUT / "laagje") if state["step"] else None, True)
    model.train()
    weights = [p for p in model.parameters() if p.requires_grad]
    say(f"Hij leert met {sum(p.numel() for p in weights) / 1e6:.0f} miljoen eigen gewichten bovenop het model.")
    opt = torch.optim.AdamW(weights, lr=a.lr, weight_decay=0.01)
    if state["step"]:
        opt.load_state_dict(state["opt"])
        say(f"Verder vanaf stap {state['step']}.")
    videos = spel.videos(HERE / "oefenen.jsonl")
    device = next(model.parameters()).device

    def save(step):
        model.save_pretrained(OUT / "laagje")
        tmp = OUT / "stand.tmp"
        torch.save({"step": step, "opt": opt.state_dict()}, tmp)
        os.replace(tmp, state_file)

    first, start, saved, losses = state["step"], time.time(), time.time(), []
    step = first
    try:
        for step in range(first, a.steps):
            if a.proef and step - first == 10:
                return say("Proef klaar. Er is niets bewaard. Stuur de laatste regel met de tijd en het geheugen naar Claude.")
            r = random.Random(f"stap-{step}")
            lr = a.lr * min(1, (step + 1) / 50) * max(0.05, 1 - step / a.steps)
            for g in opt.param_groups:
                g["lr"] = lr
            total, n = 0.0, 0
            while n < a.batch:
                x = encode(tok, spel.make(r.choice(videos), r.choice(videos), r, size=tuple(a.size)), a.limit)
                if not x:
                    continue
                q, b = x
                ids = torch.tensor([q + b], device=device)
                # Only the last part matters, where the answer is predicted.
                logits = model(input_ids=ids, logits_to_keep=len(b) + 1).logits[0, :-1].float()
                loss = torch.nn.functional.cross_entropy(logits, ids[0, -len(b) :])
                (loss / a.batch).backward()
                total += loss.item()
                n += 1
            torch.nn.utils.clip_grad_norm_(weights, 1.0)
            opt.step()
            opt.zero_grad(set_to_none=True)
            losses = (losses + [total / n])[-50:]
            done = step + 1 - first
            if done in (1, 3, 10) or (step + 1) % 25 == 0:
                each = (time.time() - start) / done
                mem = "" if a.cpu else f", geheugen {torch.cuda.max_memory_allocated() / 2**30:.1f} GB"
                say(f"stap {step + 1} van {a.steps}, fout {sum(losses) / len(losses):.3f}, nog ongeveer {minutes(each * (a.steps - step - 1))}{mem}")
            if time.time() - saved > 600:
                save(step + 1)
                saved = time.time()
                say("  (bewaard)")
        save(a.steps)
        say("Klaar met leren.")
    except KeyboardInterrupt:
        if a.proef:
            sys.exit(3)
        # The step that was busy is done again next time.
        save(step)
        say(f"Gestopt en bewaard bij stap {step}. Start opnieuw om verder te gaan.")
        sys.exit(3)


@torch.no_grad()
def exam(a):
    videos = spel.videos(HERE / "examen.jsonl")
    adapter = OUT / "laagje"
    tok, model = load(a.model, a.cpu, str(adapter) if adapter.exists() else None)
    model.eval()
    stop = tok.convert_tokens_to_ids("<|im_end|>")
    report = {}
    for title, kinds in (("bekende fouten", spel.OEFEN), ("nieuwe fouten", spel.EXAMEN)):
        score = {"alles laten staan": [], "vaste regels": [], "model zonder training": [], "jouw eigen AI": []}
        r = random.Random("examen " + title)
        for i in range(a.exam):
            x = None
            while not x:
                rows = spel.make(r.choice(videos), r.choice(videos), r, kinds, tuple(a.size))
                x = encode(tok, rows, a.limit)
            ids = torch.tensor([x[0]], device=model.device)

            def ask():
                out = model.generate(input_ids=ids, attention_mask=torch.ones_like(ids), max_new_tokens=160, do_sample=False, eos_token_id=stop, pad_token_id=stop)
                return spel.points(spel.read(tok.decode(out[0, ids.shape[1] :], skip_special_tokens=True), len(rows)), rows)

            score["alles laten staan"].append(spel.points([True] * len(rows), rows))
            score["vaste regels"].append(spel.points(spel.rule(rows), rows))
            if adapter.exists():
                score["jouw eigen AI"].append(ask())
                with model.disable_adapter():
                    score["model zonder training"].append(ask())
            else:
                score["model zonder training"].append(ask())
            if (i + 1) % 10 == 0:
                say(f"examen {title}: {i + 1} van {a.exam}")
        report[title] = {k: round(sum(v) / len(v), 1) for k, v in score.items() if v}
    OUT.mkdir(exist_ok=True)
    (OUT / "uitslag.json").write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
    say("\nUITSLAG (0 tot 100 punten)")
    for title, s in report.items():
        say(f"  {title}")
        for k, v in s.items():
            say(f"    {k:<24}{v:>6}")


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("wat", choices=["leren", "examen", "controle"])
    p.add_argument("--model", default="Qwen/Qwen3.5-4B")
    p.add_argument("--steps", type=int, default=1500)
    p.add_argument("--batch", type=int, default=4)
    p.add_argument("--lr", type=float, default=1e-4)
    p.add_argument("--limit", type=int, default=3072)
    p.add_argument("--size", type=int, nargs=2, default=[30, 80])
    p.add_argument("--exam", type=int, default=60)
    p.add_argument("--cpu", action="store_true")
    p.add_argument("--proef", action="store_true", help="tien stappen, niets bewaren")
    a = p.parse_args()
    if not a.cpu and not torch.cuda.is_available():
        sys.exit("Geen NVIDIA-kaart gevonden. Werk het NVIDIA-stuurprogramma bij en probeer het opnieuw.")
    if a.wat == "controle":
        c = torch.cuda.get_device_properties(0)
        gb = c.total_memory / 2**30
        say(f"Gevonden: {c.name}, {gb:.0f} GB.")
        if gb < 11:
            sys.exit("Dit is minder dan 12 GB. Stuur deze regel naar Claude, dan kiezen we een kleiner model.")
    elif a.wat == "leren":
        train(a)
    else:
        exam(a)
