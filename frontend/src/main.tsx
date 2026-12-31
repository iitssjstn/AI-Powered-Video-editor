import { createRoot } from "react-dom/client";
import { App } from "./App";
import { player } from "./engine/player";
import "./index.css";

// Used by the parity test to compare the preview with the export.
Object.assign(window, { cutlinePlayer: player });

createRoot(document.getElementById("root")!).render(<App />);
