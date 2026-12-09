/** Posts the frame rate of the running page to /telemetry every two seconds. */
let label = "";
let labelUntil = 0;
/** Tags the frames of the next 800 ms (a key press and its animations) in the telemetry. */
export function markFrames(name: string) {
  label = name;
  labelUntil = performance.now() + 800;
}

export function reportFrameRate() {
  const frames: number[] = [];
  const steps: Record<string, { n: number; sum: number; max: number }> = {};
  let last = performance.now();
  let reported = last;
  const tick = (now: number) => {
    const dt = now - last;
    frames.push(dt);
    const name = now < labelUntil ? label : "idle";
    const step = (steps[name] ??= { n: 0, sum: 0, max: 0 });
    step.n++;
    step.sum += dt;
    step.max = Math.max(step.max, dt);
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
        steps: Object.fromEntries(Object.entries(steps).map(([k, v]) => [k, [v.n, +(v.sum / v.n).toFixed(1), +v.max.toFixed(1)]])),
      };
      void fetch("/telemetry", { method: "POST", body: JSON.stringify(report) }).catch(() => {});
      frames.length = 0;
      for (const k of Object.keys(steps)) delete steps[k];
      reported = now;
    }
    requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
}
