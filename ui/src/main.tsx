import { createRoot } from "react-dom/client";
import { App } from "./app";
import { loadRows } from "./data";
import { reportFrameRate } from "./fps";
import "./styles.css";

void loadRows().then(() => createRoot(document.getElementById("root")!).render(<App />));

if (new URLSearchParams(location.search).get("telemetry")) reportFrameRate();

