import tailwind from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

const api = process.env.CUTLINE_API ?? "http://127.0.0.1:8080";

export default defineConfig({
  plugins: [react(), tailwind()],
  server: { proxy: { "/api": { target: api, ws: true } } },
  build: { chunkSizeWarningLimit: 900 },
  test: { include: ["src/**/*.test.ts"] },
});
