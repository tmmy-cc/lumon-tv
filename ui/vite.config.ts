import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig({
  plugins: [react()],
  // WPE WebKit 2.48 (Safari 18 level) is the oldest engine the UI has to run on.
  build: { target: "safari16", cssTarget: "safari16" },
});
