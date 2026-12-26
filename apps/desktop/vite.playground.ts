import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
const local = (path: string) => fileURLToPath(new URL(path, import.meta.url));
// Builds the website's playground: the app with `invoke` served by SQLite WASM.
export default defineConfig({
  root: local("playground"),
  base: "./",
  plugins: [react()],
  resolve: {
    alias: {
      "@tauri-apps/api/core": local("playground/backend.ts"),
      "@tauri-apps/api/window": local("playground/window.ts"),
    },
  },
  server: { port: 1421, strictPort: true, fs: { allow: [local("../..")] } },
  build: {
    target: "es2022",
    outDir: local("../../site/play"),
    emptyOutDir: true,
  },
});
