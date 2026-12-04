import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource/ibm-plex-sans/latin-400.css";
import "@fontsource/ibm-plex-sans/latin-500.css";
import "@fontsource/ibm-plex-sans/latin-600.css";
import "@fontsource/ibm-plex-mono/latin-400.css";
import "@fontsource/ibm-plex-mono/latin-500.css";
import "@fontsource/ibm-plex-mono/latin-600.css";
import "./styles.css";
import "./features/projects/board.css";
import "./features/app-shell/shared/drawer.css";
import "./features/canvas/canvas.css";
import App from "./App";
import { applyLegacyRedirect, installClientNav } from "./lib/useLocation";
import { installChunkPreloadRecovery } from "./lib/chunkRecovery";
import { initTheme } from "./lib/theme";
import { captureLoginNonce } from "./features/auth/session";
import { LocaleProvider } from "./lib/locale";

declare const __CADENCE_BUILD__: string | undefined;

// Keep the `<version>+<sha>` build stamp in the entry bundle (`assets/index.js`)
// so board-assets publish/activate provenance checks find it after code-splitting.
(globalThis as { __CADENCE_UI_BUILD__?: string }).__CADENCE_UI_BUILD__ =
  typeof __CADENCE_BUILD__ === "string" ? __CADENCE_BUILD__ : "unknown";

// The stored theme pick, before the first paint of the app.
initTheme();

// A pre-router link (`/?tab=board&project=cadence`) opens at its route.
applyLegacyRedirect();

// Same-origin links stay in the SPA (CAD-609). A full load would drop
// the wiki tree's expanded folders.
installClientNav();

// Stale code-split chunks from an older deploy recover via one guarded reload.
installChunkPreloadRecovery();

// A `cadence ui login` link: take its nonce out of the address bar
// before anything renders (CAD-313).
captureLoginNonce();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <LocaleProvider><App /></LocaleProvider>
  </StrictMode>,
);
