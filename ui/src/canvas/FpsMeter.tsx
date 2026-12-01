import { useEffect, useRef } from "react";

/** Frames per second and the worst frame time over the last half second. */
export function FpsMeter() {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let raf = 0;
    let frames = 0;
    let worst = 0;
    let last = performance.now();
    let windowStart = last;
    const tick = (now: number) => {
      frames += 1;
      worst = Math.max(worst, now - last);
      last = now;
      if (now - windowStart >= 500 && ref.current) {
        const fps = Math.round((frames * 1000) / (now - windowStart));
        ref.current.textContent = `${fps} fps · worst ${worst.toFixed(1)} ms`;
        ref.current.dataset.slow = String(fps < 50);
        frames = 0;
        worst = 0;
        windowStart = now;
      }
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, []);
  return (
    <div
      ref={ref}
      className="fps-meter pointer-events-none absolute top-3 right-3 rounded-md border border-line bg-surface px-2 py-1 font-mono text-[11px] text-muted shadow-pop"
    >
      – fps
    </div>
  );
}
