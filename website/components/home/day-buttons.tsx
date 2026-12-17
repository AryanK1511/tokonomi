import { useRef, type CSSProperties, type ReactNode } from "react";
import { date, tokens } from "./usage";
import { clamp } from "./motion";

export interface DaySelection {
  day: number;
  select: (day: number) => void;
}

export function DayButtons({
  day,
  select,
  labels,
  children,
}: DaySelection & { labels: string[]; children?: (index: number) => ReactNode }) {
  const start = useRef<{ x: number; y: number } | null>(null);
  const dragged = useRef(false);
  const last = tokens.length - 1;
  return (
    <div
      className={children ? "towers" : "days"}
      onPointerDown={(e) => {
        if (e.isPrimary && e.button === 0) {
          start.current = { x: e.clientX, y: e.clientY };
          dragged.current = false;
        }
      }}
      onPointerMove={(e) => {
        if (!start.current || !e.buttons || !e.isPrimary) return;
        const dx = Math.abs(e.clientX - start.current.x);
        const dy = Math.abs(e.clientY - start.current.y);
        if (!dragged.current) {
          if (dy > dx && dy > 6) {
            start.current = null;
            return;
          }
          if (dx < 6) return;
          dragged.current = true;
          e.currentTarget.setPointerCapture(e.pointerId);
        }
        const r = e.currentTarget.getBoundingClientRect();
        select(Math.min(last, Math.floor(tokens.length * clamp((e.clientX - r.left) / r.width))));
      }}
      onPointerUp={() => (start.current = null)}
      onPointerCancel={() => (start.current = null)}
    >
      {labels.map((label, i) => (
        <button
          key={i}
          className={children ? "tower" : undefined}
          style={{ "--lag": i * 27 + "ms" } as CSSProperties}
          aria-label={date(i) + ", " + label}
          aria-pressed={day === i}
          tabIndex={day === i ? 0 : -1}
          onClick={(e) => {
            if (!dragged.current || !e.detail) select(i);
          }}
          onPointerMove={(e) => {
            if (!children && e.pointerType === "mouse" && !e.buttons) select(i);
          }}
          onKeyDown={(e) => {
            const next: Record<string, number> = {
              ArrowRight: i + 1,
              ArrowLeft: i - 1,
              Home: 0,
              End: last,
            };
            if (!Object.hasOwn(next, e.key)) return;
            e.preventDefault();
            const index = Math.min(last, Math.max(0, next[e.key]));
            select(index);
            (e.currentTarget.parentElement!.children[index] as HTMLElement).focus({
              preventScroll: true,
            });
          }}
        >
          {children?.(i)}
        </button>
      ))}
    </div>
  );
}
