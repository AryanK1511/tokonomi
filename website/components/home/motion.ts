import { useLayoutEffect } from "react";

export const clamp = (x: number) => Math.max(0, Math.min(1, x));
export function ramp(time: number, start: number, end: number) {
  const x = clamp((time - start) / (end - start));
  return x * x * (3 - 2 * x);
}

export function fade(el: HTMLElement, opacity: number, interactive = false) {
  el.style.opacity = String(opacity);
  el.style.visibility = opacity <= 0 ? "hidden" : "visible";
  if (interactive) {
    el.inert = opacity < 0.86;
    el.style.pointerEvents = el.inert ? "none" : "auto";
  }
}

// Only write the current scroll position once per paint, including on history restore.
export function useScrollScene(setup: () => (reduced: boolean, resize: boolean) => void) {
  useLayoutEffect(() => {
    const render = setup();
    const motion = matchMedia("(prefers-reduced-motion: reduce)");
    let frame = 0;
    function paint() {
      frame = 0;
      render(motion.matches, false);
    }
    function scroll() {
      if (!frame) frame = requestAnimationFrame(paint);
    }
    function size() {
      render(motion.matches, true);
    }
    const observer = new ResizeObserver(size);
    observer.observe(document.body);
    size();
    motion.addEventListener("change", size);
    window.addEventListener("resize", size);
    window.addEventListener("scroll", scroll, { passive: true });
    window.addEventListener("pageshow", size);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      window.removeEventListener("scroll", scroll);
      window.removeEventListener("resize", size);
      window.removeEventListener("pageshow", size);
      motion.removeEventListener("change", size);
    };
  }, [setup]);
}
