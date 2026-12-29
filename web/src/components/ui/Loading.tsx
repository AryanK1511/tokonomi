import { LoaderCircle } from "lucide-react";
import type { ReactNode } from "react";
import "./loading.css";

export function Spinner() {
  return <LoaderCircle aria-hidden="true" size={15} className="shrink-0 motion-safe:animate-spin" />;
}

export function InlineLoading({ label }: { label: string }) {
  return (
    <div role="status" className="flex items-center gap-2 py-2 text-sm text-[var(--text-secondary)]">
      <Spinner />
      {label}
    </div>
  );
}

export function Skeleton({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div role="status" className="h-full">
      <span className="sr-only">{label}</span>
      <div aria-hidden="true" className="loading-preview h-full pointer-events-none">{children}</div>
    </div>
  );
}

export function Line({ className }: { className: string }) {
  return <span className={"block rounded-sm bg-[var(--border-hairline)] " + className} />;
}

const widths = ["w-48", "w-32", "w-56", "w-40", "w-52", "w-28"];

export function LoadingRows({ label, kind = "table", count = 6 }: {
  label: string;
  kind?: "table" | "sessions" | "settings" | "transcript";
  count?: number;
}) {
  return (
    <Skeleton label={label}>
      {widths.slice(0, count).map((width) => (
        <div key={width} className="flex items-center gap-4 border-t py-4">
          {kind === "sessions" && <Line className="size-5" />}
          <div className="min-w-0 flex-1 space-y-2">
            <Line className={width + " h-2.5 max-w-[85%]"} />
            {kind !== "table" && <Line className="h-2 w-2/3 max-w-sm opacity-60" />}
            {kind === "transcript" && <Line className="h-2 w-4/5 opacity-60" />}
          </div>
          {kind === "settings" ? (
            <Line className="h-5 w-9" />
          ) : kind !== "transcript" && (
            <>
              <Line className="hidden h-2 w-16 sm:block" />
              <Line className="h-2 w-12" />
              <Line className="h-2 w-8 opacity-70" />
            </>
          )}
        </div>
      ))}
    </Skeleton>
  );
}

export function LoadingChart({ overview = false }: { overview?: boolean }) {
  return (
    <Skeleton label={overview ? "Loading activity" : "Drawing chart"}>
      {overview && (
        <div className="my-6 flex gap-8">
          {[1, 2, 3].map((key) => (
            <div key={key} className="min-w-0 w-32 space-y-3">
              <Line className="h-2 w-2/3" />
              <Line className="h-6 w-full" />
            </div>
          ))}
        </div>
      )}
      <div className={overview ? "h-[252px]" : "h-full"}>
        <div className="flex h-full flex-col justify-between py-3">
          {[1, 2, 3, 4, 5].map((key) => (
            <div key={key} className="flex items-center gap-3">
              <Line className="h-2 w-9" />
              <Line className="h-px flex-1" />
            </div>
          ))}
        </div>
      </div>
    </Skeleton>
  );
}
