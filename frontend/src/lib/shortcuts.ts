export const ACTIONS = {
  play: ["Afspelen of pauzeren", "Space"],
  split: ["Splitsen op afspeelkop", "S"],
  delete: ["Selectie verwijderen", "Delete"],
  ripple_delete: ["Verwijderen en gat sluiten", "Shift+Delete"],
  undo: ["Ongedaan maken", "Ctrl+Z"],
  redo: ["Opnieuw uitvoeren", "Ctrl+Shift+Z"],
  prev_frame: ["Eén frame terug", "ArrowLeft"],
  next_frame: ["Eén frame vooruit", "ArrowRight"],
  prev_cut: ["Naar vorige knip", "ArrowUp"],
  next_cut: ["Naar volgende knip", "ArrowDown"],
  start: ["Naar begin", "Home"],
  end: ["Naar einde", "End"],
  trim_start: ["Begin trimmen tot afspeelkop", "Q"],
  trim_end: ["Einde trimmen tot afspeelkop", "W"],
  marker: ["Marker plaatsen", "M"],
  snap: ["Magnetisch uitlijnen aan of uit", "N"],
  zoom_in: ["Tijdlijn inzoomen", "+"],
  zoom_out: ["Tijdlijn uitzoomen", "-"],
  select_all: ["Alles selecteren", "Ctrl+A"],
  export: ["Exporteren", "Ctrl+E"],
} as const;

export type Action = keyof typeof ACTIONS;

export function combo(e: KeyboardEvent): string {
  const key = e.key === " " ? "Space" : e.key === "=" ? "+" : e.key.length === 1 ? e.key.toUpperCase() : e.key;
  if (["Control", "Shift", "Alt", "Meta"].includes(key)) return "";
  const shift = e.shiftKey && key !== "+";
  return [(e.ctrlKey || e.metaKey) && "Ctrl", e.altKey && "Alt", shift && "Shift", key].filter(Boolean).join("+");
}

export const keyFor = (a: Action, own: Record<string, string>) => own[a] ?? ACTIONS[a][1];

export function actionFor(e: KeyboardEvent, own: Record<string, string>): Action | undefined {
  const c = combo(e);
  return c ? (Object.keys(ACTIONS) as Action[]).find((a) => keyFor(a, own) === c) : undefined;
}
