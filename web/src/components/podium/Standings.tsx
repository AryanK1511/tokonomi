import { useEffect, useMemo, useRef, useState } from "react";
import { Pause, Play } from "lucide-react";
import type { ToolRoiSummary } from "@/api/hub/overview";
import { Button, Panel } from "@/components/ui/primitives";
import { useCatalog } from "@/components/integrations/Catalog";
import { formatUsdFromNanodollars } from "@/lib/format";
import type { Podium } from "./scene";

function rankTools(tools: ToolRoiSummary[]) {
  return tools
    .filter((item) => item.api_cost_nanodollars > 0)
    .sort(
      (a, b) =>
        Number(BigInt(b.api_cost_nanodollars) - BigInt(a.api_cost_nanodollars)) ||
        a.tool.localeCompare(b.tool),
    )
    .slice(0, 3);
}

function Stage({ leaders }: { leaders: ToolRoiSummary[] }) {
  const catalog = useCatalog();
  const canvas = useRef<HTMLCanvasElement>(null);
  const [scene, setScene] = useState<Podium | null>(null);
  const [failed, setFailed] = useState(false);
  const [playing, setPlaying] = useState(
    () => !window.matchMedia?.("(prefers-reduced-motion: reduce)").matches,
  );

  useEffect(() => {
    const element = canvas.current;
    if (!element || !window.WebGL2RenderingContext) {
      setFailed(true);
      return;
    }
    let disposed = false;
    let stage: Podium | undefined;
    import("./scene")
      .then(async ({ createPodium }) => {
        if (disposed) return;
        const result = await createPodium(element);
        if (disposed) return result.dispose();
        stage = result;
        setScene(stage);
      })
      .catch(() => {
        if (!disposed) setFailed(true);
      });
    return () => {
      disposed = true;
      stage?.dispose();
    };
  }, []);

  useEffect(() => {
    scene?.update(
      leaders.map(({ tool }) => ({ id: tool, color: catalog.meta(tool).color })),
      playing,
    );
  }, [leaders, scene, playing, catalog]);

  return (
    <>
      {scene && (
        <Button
          className="absolute right-3 top-3"
          size="icon"
          variant="ghost"
          aria-label={playing ? "Pause robot animations" : "Play robot animations"}
          onClick={() => setPlaying(!playing)}
        >
          {playing ? <Pause size={15} /> : <Play size={15} />}
        </Button>
      )}
      {!failed && (
        <canvas ref={canvas} aria-hidden="true" className="my-auto aspect-[2/1] w-full" />
      )}
      <ol aria-label="Standings by API-equivalent cost" className="mt-3 grid grid-cols-3 gap-1">
        {leaders.map((item, index) => (
          <li
            key={item.tool}
            className="row-start-1 min-w-0 break-words text-center text-xs"
            style={{ gridColumn: [2, 1, 3][index] }}
          >
            <span className="font-mono text-[var(--text-muted)]">#{index + 1} </span>
            {catalog.meta(item.tool).label}
            <div className="mt-1 font-mono tabular-nums text-[var(--text-secondary)]">
              {formatUsdFromNanodollars(item.api_cost_nanodollars)}
            </div>
          </li>
        ))}
      </ol>
    </>
  );
}

export function Standings({ tools }: { tools: ToolRoiSummary[] }) {
  const leaders = useMemo(() => rankTools(tools), [tools]);
  return (
    <Panel className="relative flex min-w-0 flex-col justify-center p-4">
      <h2 className="text-sm font-semibold">Agent standings</h2>
      <p className="mb-2 text-xs text-[var(--text-secondary)]">Ranked by API-equivalent cost</p>
      {leaders.length ? (
        <Stage leaders={leaders} />
      ) : (
        <p className="py-6 text-sm text-[var(--text-muted)]">No priced usage in this period.</p>
      )}
    </Panel>
  );
}
