import { useEffect, useState } from "react";
import { Editor } from "./components/Editor";
import { ExportDialog } from "./components/ExportDialog";
import { HistoryDialog } from "./components/HistoryDialog";
import { SettingsDialog } from "./components/SettingsDialog";
import { Login, Projects } from "./components/Start";
import { get } from "./lib/api";
import { attempt, loadStyle, openProject, useStore } from "./store";
import type { Profile, SystemInfo, UserInfo, UserSettings } from "./types";

interface AuthState {
  setup_required: boolean;
  registration_open: boolean;
  user: UserInfo | null;
}

async function enter(user: UserInfo) {
  await attempt(async () => {
    const [settings, profiles] = await Promise.all([get<UserSettings>("/settings"), get<Profile[]>("/profiles")]);
    useStore.setState({ user, settings, profiles });
    // Detecting encoders takes a moment; the editor does not wait for it.
    void get<SystemInfo>("/system").then((system) => useStore.setState({ system }));
    void loadStyle();
    if (location.hash.length > 1) await openProject(location.hash.slice(1));
  });
}

export function App() {
  const { user, project, settings, dialog, toasts } = useStore();
  const [auth, setAuth] = useState<AuthState | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    get<AuthState>("/auth/state").then(async (s) => {
      if (s.user) await enter(s.user);
      setAuth(s);
    }, () => setFailed(true));
  }, []);
  useEffect(() => {
    const media = matchMedia("(prefers-color-scheme: light)");
    const apply = () => {
      const t = settings?.theme ?? "dark";
      document.documentElement.dataset.theme = t === "system" ? (media.matches ? "light" : "dark") : t;
    };
    apply();
    media.addEventListener("change", apply);
    return () => media.removeEventListener("change", apply);
  }, [settings?.theme]);

  if (failed) return <p className="grid h-full place-items-center text-dim">Cutline is niet bereikbaar. Start het programma opnieuw.</p>;
  if (!auth) return null;
  return (
    <>
      {!user ? <Login setup={auth.setup_required} open={auth.registration_open} done={(u) => (setAuth({ ...auth, setup_required: false }), void enter(u))} /> : project ? <Editor key={project.id} /> : <Projects />}
      {user && dialog === "settings" && <SettingsDialog />}
      {project && dialog === "export" && <ExportDialog />}
      {project && dialog === "history" && <HistoryDialog />}
      <div className="pointer-events-none fixed bottom-4 left-1/2 z-50 flex -translate-x-1/2 flex-col gap-2" role="alert" popover="manual" ref={(e) => e && toasts.length && !e.matches(":popover-open") ? e.showPopover() : undefined}>
        {toasts.map((t) => (
          <div key={t.id} className={`pointer-events-auto max-w-lg rounded-lg border bg-panel px-4 py-2.5 shadow-xl ${t.bad ? "border-bad" : "border-line"}`}>
            {t.text}
          </div>
        ))}
      </div>
    </>
  );
}
