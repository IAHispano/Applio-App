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
    let glowCanvas: HTMLCanvasElement | null = null;
    let glowDoneState: boolean | null = null;

    const spacing = 22;
    const WHITE_PEAK_ALPHA = 0.043;
    const DONE_PEAK_ALPHA = 0.045;

    // Pre-render a dithered smoothstep radial glow offscreen so low-alpha
    // dark gradients (only ~11 8-bit levels) do not show concentric banding.
    const rebuildGlow = (targetDone: boolean) => {
      const gw = Math.max(1, Math.min(width, 960));
      const gh = Math.max(1, Math.round((gw / Math.max(1, width)) * height));
      const off = document.createElement("canvas");
      off.width = gw;
      off.height = gh;
      const octx = off.getContext("2d");
      if (!octx) {
        glowCanvas = null;
        return;
      }

      const img = octx.createImageData(gw, gh);
      const data = img.data;
      const cx = gw * 0.5;
      const cy = gh * 0.44;
      const radius = Math.max(gw, gh) * 0.58;
      const peak = (targetDone ? DONE_PEAK_ALPHA : WHITE_PEAK_ALPHA) * 255;
      const rCol = targetDone ? 74 : 255;
      const gCol = targetDone ? 222 : 255;
      const bCol = targetDone ? 128 : 255;

      for (let y = 0; y < gh; y++) {
        const dy = y - cy;
        const row = y * gw;
        for (let x = 0; x < gw; x++) {
          const dx = x - cx;
          const d = Math.hypot(dx, dy) / radius;
          if (d >= 1) continue;
          const t = 1 - d;
          const falloff = t * t * (3 - 2 * t);
          const h1 = Math.sin(x * 12.9898 + y * 78.233) * 43758.5453;
          const h2 = Math.sin(x * 39.3468 + y * 11.135) * 24634.6345;
          const dither = h1 - Math.floor(h1) - (h2 - Math.floor(h2));
          const a = Math.max(0, Math.min(255, Math.round(falloff * peak + dither * 0.75)));
          if (a === 0) continue;
          const i = (row + x) * 4;
          data[i] = rCol;
          data[i + 1] = gCol;
          data[i + 2] = bCol;
          data[i + 3] = a;
        }
      }

      octx.putImageData(img, 0, 0);
      glowCanvas = off;
      glowDoneState = targetDone;
    };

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

      if (!glowCanvas || glowDoneState !== isDone) {
        rebuildGlow(isDone);
      }
      if (glowCanvas) {
        ctx.save();
        ctx.globalAlpha = isDone ? 1 : (0.028 + motionRamp * 0.015) / WHITE_PEAK_ALPHA;
        ctx.drawImage(glowCanvas, 0, 0, width, height);
        ctx.restore();
      }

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
      glowCanvas = null;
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
