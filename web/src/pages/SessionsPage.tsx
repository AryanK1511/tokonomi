import { Search, X } from "lucide-react";
import { startTransition, useEffect, useOptimistic, useRef, useState } from "react";
import { useSessionsQuery } from "@/api/hub/sessions";
import { SessionRows } from "@/components/sessions/SessionRows";
import { sessionFilters } from "@/components/sessions/navigation";
import { Button, Input } from "@/components/ui/primitives";
import { useActivity } from "@/lib/activity";
import { formatInteger } from "@/lib/format";

export function SessionsPage() {
  const { params: urlParams, setParams, filters } = useActivity();
  const [params, setOptimisticParams] = useOptimistic(urlParams);
  const query = params.get("q") ?? "";
  const [settled, setSettled] = useState(query);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (settled === query) return;
    const timer = window.setTimeout(() => setSettled(query), 180);
    return () => window.clearTimeout(timer);
  }, [query, settled]);

  const scope = sessionFilters(filters, params);
  const { data, error, refetch } = useSessionsQuery(scope, settled === query);
  const loading = settled !== query || (!data && !error);
  function search(value: string) {
    const next = new URLSearchParams(params);
    if (value) next.set("q", value);
    else next.delete("q");
    startTransition(() => {
      setOptimisticParams(next);
      setParams(next, { replace: true });
    });
  }

  return (
    <section aria-label="Session history" className="min-w-0 space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="relative w-full max-w-lg">
          <Search className="pointer-events-none absolute top-2.5 left-3 size-4 text-[var(--text-secondary)]" />
          <Input
            ref={input}
            type="search"
            aria-label="Search sessions and transcripts"
            placeholder="Search sessions and transcripts"
            value={query}
            onChange={(e) => search(e.target.value)}
            className="h-9 pr-10 pl-9 text-[13px] [&::-webkit-search-cancel-button]:hidden"
          />
          {query && (
            <Button
              size="icon"
              variant="ghost"
              className="absolute top-0.5 right-0.5"
              aria-label="Clear search"
              onClick={() => {
                search("");
                input.current?.focus();
              }}
            >
              <X className="size-4" />
            </Button>
          )}
        </div>
        {!loading && !error && data && (
          <span role="status" className="font-mono text-xs text-[var(--text-secondary)]">
            {formatInteger(data.total)} {data.total === 1 ? "session" : "sessions"}
          </span>
        )}
      </div>
      {loading ? (
        <div role="status" className="border-y py-5 text-sm text-[var(--text-secondary)]">
          Loading sessions…
        </div>
      ) : error ? (
        <div role="alert" className="flex items-center gap-4 border-y py-5 text-sm">
          Couldn’t load sessions. <Button onClick={() => void refetch()}>Retry</Button>
        </div>
      ) : !data?.sessions.length ? (
        <div className="border-y py-8">
          <h2 className="font-medium">
            {query.trim() ? "No matching sessions" : "No sessions in this selection"}
          </h2>
          <p className="mt-1 text-sm text-[var(--text-secondary)]">
            {query.trim()
              ? "Try another keyword or widen the time range."
              : "Widen the time range or check the filters."}
          </p>
        </div>
      ) : (
        <>
          {data.matches_truncated && (
            <p role="status" className="text-sm text-[var(--text-secondary)]">
              Search results are limited. More matches may exist. Narrow the time range to see them.
            </p>
          )}
          <SessionRows sessions={data.sessions} query={query.trim()} />
        </>
      )}
    </section>
  );
}
