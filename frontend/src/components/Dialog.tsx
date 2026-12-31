import { X } from "lucide-react";
import { type ReactNode, useEffect, useRef } from "react";
import { useStore } from "../store";

export function Dialog({ title, wide, children }: { title: string; wide?: boolean; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  const close = () => useStore.setState({ dialog: null });
  useEffect(() => ref.current?.showModal(), []);
  return (
    <dialog
      ref={ref}
      aria-label={title}
      onClose={close}
      onPointerDown={(e) => e.target === ref.current && close()}
      className={`m-auto max-h-[86vh] w-full ${wide ? "max-w-4xl" : "max-w-xl"} overflow-hidden rounded-xl border border-line bg-panel text-ink shadow-2xl backdrop:bg-black/60`}
    >
      <div className="flex max-h-[86vh] flex-col">
        <header className="flex h-12 shrink-0 items-center justify-between border-b border-line pr-2 pl-4">
          <h2 className="text-sm font-semibold">{title}</h2>
          <button className="tool" title="Sluiten" onClick={close}>
            <X size={17} />
          </button>
        </header>
        <div className="min-h-0 flex-1 overflow-auto">{children}</div>
      </div>
    </dialog>
  );
}
