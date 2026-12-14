"use client";

import { useEffect, useRef } from "react";

interface SetupAmbientDotsProps {
  /** Whether installation is actively running (dots stay still during step 1, animate on step 2). */
  active: boolean;
  /** Normalized progress 0..1 to subtly advance the illuminated dot field. */
  progress: number;
  /** True once installation is complete. */
  done: boolean;
}

/**
 * Refined, ultra-subtle dot-matrix atmosphere for the welcome and setup flow.
 * Small, softly feathered dots blend seamlessly into Applio's dark studio canvas
 * with a gentle radial vignette; still on Step 1 and softly flowing on Step 2.
 */
export default function SetupAmbientDots({ active, progress, done }: SetupAmbientDotsProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const activeRef = useRef(active);
  const progressRef = useRef(progress);
  const doneRef = useRef(done);
  const activatedAtRef = useRef<number | null>(active ? performance.now() : null);

  if (active && activatedAtRef.current === null) {
    activatedAtRef.current = typeof performance !== "undefined" ? performance.now() : 0;
  } else if (!active) {
    activatedAtRef.current = null;
  }

  activeRef.current = active;
  progressRef.current = progress;
  doneRef.current = done;

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    let raf = 0;
    let width = 0;
    let height = 0;
    let dpr = 1;

    const spacing = 22;

    const drawFrame = (now: number) => {
      ctx.clearRect(0, 0, width, height);

      const isActive = activeRef.current && !reducedMotion;
      const isDone = doneRef.current;
      const p = Math.max(0.08, Math.min(1, progressRef.current));

      const sinceActive =
        activatedAtRef.current !== null ? Math.max(0, (now - activatedAtRef.current) * 0.001) : 0;
      const motionRamp = isActive ? Math.min(1, sinceActive / 1.4) : 0;
      const elapsed = isActive ? sinceActive : 0;

      const cx = width * 0.5;
      const cy = height * 0.45;
      const maxDist = Math.hypot(cx, cy) || 1;
      const cols = Math.ceil(width / spacing) + 1;
      const rows = Math.ceil(height / spacing) + 1;
      const offsetX = (width - (cols - 1) * spacing) * 0.5;
      const offsetY = (height - (rows - 1) * spacing) * 0.5;

      // Subtle atmospheric studio glow matching the rest of Applio's dark canvas
      const glow = ctx.createRadialGradient(
        width * 0.5,
        height * 0.42,
        24,
        width * 0.5,
        height * 0.45,
        Math.max(width, height) * 0.55,
      );
      if (isDone) {
        glow.addColorStop(0, "rgba(74, 222, 128, 0.045)");
      } else {
        glow.addColorStop(0, `rgba(255, 255, 255, ${(0.028 + motionRamp * 0.015).toFixed(3)})`);
      }
      glow.addColorStop(1, "rgba(255, 255, 255, 0)");
      ctx.fillStyle = glow;
      ctx.fillRect(0, 0, width, height);

      for (let r = 0; r < rows; r++) {
        const y = offsetY + r * spacing;
        for (let c = 0; c < cols; c++) {
          const x = offsetX + c * spacing;
          const dx = x - cx;
          const dy = y - cy;
          const distNorm = Math.hypot(dx, dy) / maxDist;

          // Smooth quadratic radial fade so dots feather gracefully into the edges
          const linearFade = Math.max(0, 1 - distNorm * 1.12);
          const edgeFade = linearFade * linearFade;
          if (edgeFade <= 0.008) continue;

          // Step 1 (still): quiet feathered texture
          if (!activeRef.current) {
            const alpha = 0.11 * edgeFade;
            ctx.fillStyle = `rgba(255, 255, 255, ${alpha.toFixed(3)})`;
            ctx.beginPath();
            ctx.arc(x, y, 0.72, 0, Math.PI * 2);
            ctx.fill();
            continue;
          }

          const seed = Math.sin(c * 12.9898 + r * 78.233) * 43758.5453;
          const frac = seed - Math.floor(seed);

          const wave = reducedMotion
            ? 0.5
            : 0.5 + 0.5 * Math.sin(elapsed * 1.05 - distNorm * 4.8 + frac * 3.1);
          const sweep = reducedMotion ? 0.5 : 0.5 + 0.5 * Math.sin(elapsed * 0.5 + (c * 0.16 + r * 0.11));

          const threshold = Math.min(1, p * 1.08);
          const lit = isDone || frac * 0.65 + distNorm * 0.35 <= threshold;

          const stillAlpha = 0.11 * edgeFade;
          const movingAlpha = Math.min(
            0.22,
            0.045 * edgeFade +
              (lit ? (0.055 + wave * 0.085 + sweep * 0.035) * edgeFade : wave * 0.02 * edgeFade),
          );
          const alpha = stillAlpha + (movingAlpha - stillAlpha) * (reducedMotion ? 1 : motionRamp);
          const radius = 0.72 + (lit ? 0.08 + wave * 0.28 : -0.05) * (reducedMotion ? 1 : motionRamp);

          ctx.fillStyle = isDone
            ? `rgba(110, 231, 183, ${(alpha * 0.9).toFixed(3)})`
            : `rgba(255, 255, 255, ${alpha.toFixed(3)})`;
          ctx.beginPath();
          ctx.arc(x, y, Math.max(0.55, radius), 0, Math.PI * 2);
          ctx.fill();
        }
      }
    };

    const resize = () => {
      const rect = canvas.getBoundingClientRect();
      dpr = Math.min(window.devicePixelRatio || 1, 2);
      width = Math.max(1, Math.floor(rect.width));
      height = Math.max(1, Math.floor(rect.height));
      canvas.width = Math.floor(width * dpr);
      canvas.height = Math.floor(height * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      drawFrame(performance.now());
    };

    resize();
    const observer = new ResizeObserver(resize);
    observer.observe(canvas);

    if (!active || reducedMotion) {
      return () => observer.disconnect();
    }

    const tick = (now: number) => {
      if (!document.hidden) drawFrame(now);
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);

    return () => {
      cancelAnimationFrame(raf);
      observer.disconnect();
    };
  }, [active]);

  return (
    <div aria-hidden="true" className="pointer-events-none fixed inset-0 z-0 opacity-95">
      <canvas ref={canvasRef} className="w-full h-full block" />
    </div>
  );
}
