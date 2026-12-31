const el = (tag, text, parent, cls) => {
  const e = document.createElement(tag);
  if (text) e.textContent = text;
  if (cls) e.className = cls;
  parent?.append(e);
  return e;
};
fetch("/api/openapi.json").then((r) => r.json()).then((doc) => {
  document.getElementById("intro").textContent = doc.info.description;
  const groups = {};
  for (const [path, ops] of Object.entries(doc.paths))
    for (const [method, op] of Object.entries(ops)) (groups[op.tags[0]] ??= []).push({ path, method, op });
  // Follow references one level at a time so recursive types stay readable.
  const resolve = (s, depth = 0) => {
    if (s?.$ref) return depth > 3 ? s.$ref.split("/").pop() : resolve(doc.components.schemas[s.$ref.split("/").pop()], depth + 1);
    if (Array.isArray(s)) return s.map((x) => resolve(x, depth));
    if (s && typeof s === "object") return Object.fromEntries(Object.entries(s).map(([k, v]) => [k, resolve(v, depth)]));
    return s;
  };
  const main = document.getElementById("list");
  for (const [tag, items] of Object.entries(groups)) {
    el("h2", tag, main);
    for (const { path, method, op } of items) {
      const d = el("details", "", main);
      const s = el("summary", "", d);
      el("b", method, s, "m");
      el("code", path, s);
      s.append(" " + op.summary);
      if (op.description) el("p", op.description, d);
      d.addEventListener("toggle", () => {
        if (d.dataset.done) return;
        d.dataset.done = "1";
        const show = (title, v) => v && (el("h4", title, d), el("pre", JSON.stringify(resolve(v), null, 2), d));
        if (op.parameters.length) show("Parameters", op.parameters.map((p) => `${p.name} (${p.in})`));
        show("Verzoek", op.requestBody?.content);
        show("Antwoord", op.responses["200"].content);
      });
    }
  }
});
