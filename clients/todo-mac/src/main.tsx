import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App.tsx";
import { memoryBackend, tauriBackend } from "./backend.ts";
import { sampleDocs } from "./sample.ts";
import "./styles.css";

// The IdealOS rules use Temporal; WebKit may not have it yet.
if (!("Temporal" in globalThis)) {
  const { Temporal } = await import("temporal-polyfill");
  Object.assign(globalThis, { Temporal });
}

// Under Tauri, the app's own database; alone in a browser, sample documents in memory.
const backend = "__TAURI_INTERNALS__" in window ? await tauriBackend() : memoryBackend(sampleDocs(Date.now()));

const root = document.getElementById("root");
if (!root) throw new Error("index.html has no #root");
createRoot(root).render(
  <StrictMode>
    <App backend={backend} />
  </StrictMode>,
);
