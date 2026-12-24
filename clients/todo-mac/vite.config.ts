import { fileURLToPath } from "node:url";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

const repo = fileURLToPath(new URL("../..", import.meta.url));

// The to-do rules come from the IdealOS Todo app (apps/todo/src/todo.ts), so both
// file a to-do the same way: Vite serves them from the repo, outside this folder.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  resolve: { alias: { "@idealos/sdk": fileURLToPath(new URL("src/sdk-types.ts", import.meta.url)) } },
  server: { port: 5174, strictPort: true, fs: { allow: [repo] } },
  build: { target: "safari16", outDir: "dist" },
  test: { environment: "jsdom", setupFiles: ["src/test-setup.ts"], globals: false },
});
