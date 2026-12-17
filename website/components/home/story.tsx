"use client";

import { useCallback, useRef, useState, type CSSProperties } from "react";
import { tools } from "./samples";
import { clamp, fade, ramp, useScrollScene } from "./motion";
import { Walkthrough } from "./walkthrough";
import { Graph, ToolField } from "./graph";
import { Spike } from "./spike";

// The pin ends at the last drawn point, even if the graph timing changes.
const graphStart = 0.45,
  graphSpan = 0.62,
  drawEnd = 0.68;
const end = graphStart + graphSpan * drawEnd;

export function Story({ children }: { children: React.ReactNode }) {
  const [day, setDay] = useState(11);
  const trackRef = useRef<HTMLDivElement>(null);
  // The server renders a complete walkthrough for static and reduced-motion layouts.
  const [step, setStep] = useState<number | null>(null);
  const setup = useCallback(() => {
    const track = trackRef.current!;
    const get = (selector: string) => track.querySelector<HTMLElement>(selector)!;
    const mast = document.getElementById("mast")!;
    const stage = get("#stage"),
      pitch = get("#pitch"),
      lake = get("#lake"),
      opening = get("#opening");
    const tour = get("#walkthrough"),
      field = get("#scatter"),
      verse = get("#verse");
    const board = get("#board"),
      mount = get("#mount"),
      plot = get(".ridge");
    const marker = get(".marker"),
      readout = get("#readout"),
      rail = get("#rail");
    const pieces = Array.from(field.querySelectorAll<HTMLElement>(".piece"));
    let fit = 1,
      edge = 0,
      initial = 0,
      w = 0,
      h = 0,
      distance = 1,
      last = -1;
    return (reduced: boolean, resize: boolean) => {
      if (reduced || window.innerHeight <= 360) {
        if (!resize) return;
        last = -1;
        setStep(null);
        for (const el of [
          mast,
          pitch,
          lake,
          opening,
          tour,
          field,
          verse,
          board,
          mount,
          readout,
          rail,
        ]) {
          el.removeAttribute("style");
          el.inert = false;
        }
        marker.style.removeProperty("opacity");
        marker.style.removeProperty("visibility");
        for (const piece of pieces) {
          piece.style.removeProperty("transform");
          piece.style.removeProperty("opacity");
        }
        plot.style.removeProperty("--draw");
        return;
      }
      if (resize) {
        w = stage.clientWidth;
        h = stage.clientHeight;
        distance = Math.max(1, track.offsetHeight - h);
        edge = pitch.offsetLeft;
        initial = pitch.offsetTop + pitch.offsetHeight + Math.min(h * 0.055, 65);
        fit = Math.min(1, (h - 116) / mount.offsetHeight);
      }
      const t = clamp(-track.getBoundingClientRect().top / distance) * end;
      rail.style.transform = `scaleX(${t < 0.6 ? 0 : scrollY / Math.max(1, document.documentElement.scrollHeight - h)})`;
      if (t === last && !resize) return;
      last = t;
      const move = ramp(t, 0, 0.11),
        shrink = ramp(t, 0, 0.035);
      const width = w - 2 * edge;
      mast.style.width = width - (width - Math.min(width, w <= 700 ? 410 : 820)) * shrink + "px";
      mast.style.setProperty("--collapsed", String(shrink));
      fade(pitch, 1 - shrink, true);
      pitch.style.translate = `0 ${-move * 180}px`;
      const top = initial * (1 - move),
        inset = edge * (1 - move);
      lake.style.inset = `${top}px ${inset}px 0`;
      const imageWidth = Math.max(w - 2 * inset, (h - top) * 1.78);
      const crop =
        Math.min(w * 0.046, h * 0.08, Math.max(0, imageWidth / 1.78 - h + top)) * (1 - move);
      lake.style.backgroundSize = imageWidth + "px auto";
      lake.style.backgroundPosition = `${w <= 700 ? 30 : 50}% ${-crop}px`;
      opening.style.transform = `translateY(${-101 * ramp(t, 0.476, 0.6)}%)`;
      opening.style.visibility = t >= 0.6 ? "hidden" : "visible";
      fade(tour, ramp(t, 0.051, 0.1) * (1 - ramp(t, 0.5, 0.6)), true);
      // Only the terminal and the pointer need React updates during the scrub.
      setStep(t < 0.09 ? 0 : t >= 0.6 ? 0.6 : Math.min(0.45, t));
      const p = clamp((t - graphStart) / graphSpan),
        enter = ramp(p, 0.39, 0.62);
      fade(field, ramp(p, 0.08, 0.19) * (1 - ramp(p, 0.56, 0.63)));
      fade(verse, ramp(p, 0.14, 0.24) * (1 - ramp(p, 0.38, 0.45)));
      verse.style.translate = `0 ${22 * (1 - ramp(p, 0.11, 0.25)) - 50 * ramp(p, 0.38, 0.47)}px`;
      fade(board, ramp(p, 0.47, 0.6), true);
      mount.style.transform = `translateY(${(1 - enter) * h * 0.17}px) scale(${fit * (0.86 + 0.14 * enter)})`;
      plot.style.setProperty("--draw", String(ramp(p, 0.49, drawEnd)));
      fade(marker, ramp(p, 0.62, drawEnd));
      fade(readout, ramp(p, 0.6, drawEnd));
      field.style.setProperty("--float-state", p > 0.065 && p < 0.62 ? "running" : "paused");
      if (p <= 0.08 || p >= 0.63) return;
      const rect = plot.getBoundingClientRect();
      const height = h - 68;
      pieces.forEach((piece, i) => {
        const [nx, ny] = (w <= h ? tools[i].compact : tools[i].wide).map((n) => n / 100);
        const lag = (1 - ny) * 0.075 + ((i * 7) % 11) * 0.004;
        const appear = ramp(p, 0.076 + lag, 0.178 + lag),
          merge = ramp(p, 0.39 + lag * 0.55, 0.558 + lag * 0.55);
        const target = rect.left + rect.width * (0.05 + 0.9 * nx);
        const x = nx * w + (target - nx * w) * merge + (nx - 0.5) * w * 0.22 * (1 - appear);
        const lift = height * (0.31 - p) * (0.1 + 0.04 * (i % 4));
        const y =
          ny * height +
          lift +
          (rect.top - 68 + rect.height * 0.72 - ny * height) * merge +
          (1 - appear) * height * 0.095;
        piece.style.transform = `translate(${x}px,${y}px) translate(-50%,-50%) scale(${(0.48 + 0.52 * appear) * (1 - merge * 0.94)})`;
        piece.style.opacity = String(appear * (1 - ramp(merge, 0.45, 0.94)));
      });
    };
  }, []);
  useScrollScene(setup);
  return (
    <>
      <div id="track" ref={trackRef} style={{ "--timeline-end": end } as CSSProperties}>
        <div id="demo" />
        <div id="stage">
          <div id="opening">
            {children}
            <div id="lake" />
            <div id="walkthrough">
              <Walkthrough time={step ?? 0.45} stacked={step === null} />
            </div>
          </div>
          <ToolField />
          <Graph day={day} select={setDay} />
        </div>
        <div id="rail" aria-hidden />
      </div>
      <div className="rest">
        <Spike day={day} select={setDay} />
      </div>
    </>
  );
}
