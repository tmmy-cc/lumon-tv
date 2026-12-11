import { createRoot } from "react-dom/client";
import { App, setStartState } from "./app";
import { loadRows } from "./data";
import { reportFrameRate } from "./fps";
import "./styles.css";

// ?stateFrom=<url>: the state to start in comes from that address (a test renders states too long for an address)
const stateFrom = new URLSearchParams(location.search).get("stateFrom");
const startState = stateFrom ? fetch(stateFrom).then((r) => r.json()).then(setStartState).catch(() => {}) : null;
void Promise.all([loadRows(), startState]).then(() => createRoot(document.getElementById("root")!).render(<App />));

if (new URLSearchParams(location.search).get("telemetry")) reportFrameRate();

