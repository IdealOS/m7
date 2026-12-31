import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App.tsx";
import { memoryBackend, tauriBackend } from "./backend.ts";
import { sampleConversations, sampleDevices, sampleDocs, sampleFeeds, sampleLibrary, sampleOutbox } from "./sample.ts";
import "./styles.css";

// The Moxon rules use Temporal; WebKit may not have it yet.
if (!("Temporal" in globalThis)) {
  const { Temporal } = await import("temporal-polyfill");
  Object.assign(globalThis, { Temporal });
}

// Under Tauri, the app's own database; alone in a browser, sample documents in memory.
const samples = () => {
  const { docs, library } = sampleLibrary(Date.now());
  const memory = memoryBackend(
    [...sampleDocs(Date.now()), ...sampleFeeds(Date.now()), ...docs],
    Date.now,
    library,
    sampleDevices,
  );
  memory.messagesAre({ contacts: "unasked", conversations: sampleConversations(Date.now()) });
  memory.setOutbox(sampleOutbox(Date.now()));
  return memory;
};
const backend = "__TAURI_INTERNALS__" in window ? await tauriBackend() : samples();

const root = document.getElementById("root");
if (!root) throw new Error("index.html has no #root");
createRoot(root).render(
  <StrictMode>
    <App backend={backend} />
  </StrictMode>,
);
