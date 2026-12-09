/** Posts the frame rate of the running page to /telemetry every two seconds. */
export function reportFrameRate() {
  const frames: number[] = [];
  let last = performance.now();
  let reported = last;
  const tick = (now: number) => {
    frames.push(now - last);
    last = now;
    if (now - reported >= 2000) {
      const sorted = frames.slice().sort((a, b) => a - b);
      const pick = (p: number) => sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * p))];
      const sum = frames.reduce((a, b) => a + b, 0);
      const report = {
        fps: +((frames.length * 1000) / sum).toFixed(1),
        p50: +pick(0.5).toFixed(1),
        p95: +pick(0.95).toFixed(1),
        max: +sorted[sorted.length - 1].toFixed(1),
        frames: frames.length,
      };
      void fetch("/telemetry", { method: "POST", body: JSON.stringify(report) }).catch(() => {});
      frames.length = 0;
      reported = now;
    }
    requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
}
