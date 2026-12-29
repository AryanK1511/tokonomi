import { LoadingRows } from "@/components/ui/Loading";
import { ChevronDown, ChevronUp, Trash2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { HttpError } from "@/api/http";
import type { SessionSummary, TranscriptMatch } from "@/api/hub/sessions";
import { useDeleteTracesMutation, useTraceSessionQuery, type TraceTurn } from "@/api/hub/traces";
import { useCatalog } from "@/components/integrations/Catalog";
import { Button, Modal } from "@/components/ui/primitives";
import { useActivity } from "@/lib/activity";
import { formatInteger } from "@/lib/format";
import { formatTimestamp } from "@/lib/time";
import { Highlight, roleLabel } from "./Highlight";

export function Transcript({
  session: s,
  matches,
  truncated,
}: {
  session: SessionSummary;
  matches: TranscriptMatch[];
  truncated: boolean;
}) {
  const { params, zone } = useActivity();
  const { state } = useLocation();
  const navigate = useNavigate();
  const [confirm, setConfirm] = useState(false);
  const tool = useCatalog().meta(s.tool, s.machine_id);
  const remove = useDeleteTracesMutation({ onSuccess: () => setConfirm(false) });
  const { data, error, refetch } = useTraceSessionQuery(
    s.has_traces && !remove.isSuccess
      ? { machineId: s.machine_id, sessionId: s.session_id, tool: s.tool }
      : null,
  );
  const missing =
    !s.has_traces || remove.isSuccess || (error instanceof HttpError && error.status === 404);
  const query = params.get("q") ?? "";
  const hits = [...new Set(matches.map((m) => m.turn_index))].sort((a, b) => a - b);
  const turn = params.has("turn") ? Number(params.get("turn")) : hits[0];
  const index = hits.indexOf(turn);
  function jump(target: number) {
    const next = new URLSearchParams(params);
    next.set("turn", String(target));
    navigate({ search: next.toString() }, { replace: true, state });
  }

  return (
    <section aria-label="Transcript" className="min-w-0 space-y-3 lg:border-l lg:pl-7">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-lg font-semibold">Transcript</h2>
        {!missing && data && !error && (
          <Button
            variant="ghost"
            size="sm"
            onClick={() => {
              remove.reset();
              setConfirm(true);
            }}
          >
            <Trash2 className="size-3.5" />
            Delete transcript
          </Button>
        )}
      </div>
      {missing ? (
        <p role="status" className="border-y py-4 text-sm text-[var(--text-secondary)]">
          No transcript available for this session.
        </p>
      ) : error ? (
        <div role="alert" className="flex items-center gap-3 border-y py-4 text-sm">
          Couldn’t load this transcript. <Button onClick={() => void refetch()}>Retry</Button>
        </div>
      ) : !data ? (
        <LoadingRows label="Loading transcript" kind="transcript" count={3} />
      ) : (
        <>
          {data.skipped_chunks > 0 && (
            <p role="status" className="border-l-2 border-[var(--status-warn)] pl-3 text-[13px]">
              Incomplete transcript. {formatInteger(data.skipped_chunks)}{" "}
              {data.skipped_chunks === 1 ? "chunk was" : "chunks were"} unreadable.
            </p>
          )}
          {data.turns.length === 0 ? (
            <p className="border-y py-4 text-sm text-[var(--text-secondary)]">No readable turns.</p>
          ) : (
            <>
              <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-[var(--text-secondary)]">
                <span>
                  {formatInteger(data.turn_count)} {data.turn_count === 1 ? "turn" : "turns"}
                </span>
                {hits.length > 0 && (
                  <div className="flex items-center gap-1">
                    <span role="status" className="mr-1">
                      {index >= 0 && `${index + 1} of `}
                      {hits.length} {hits.length === 1 ? "match" : "matches"}
                    </span>
                    <Button
                      size="icon"
                      aria-label="Previous match"
                      disabled={index <= 0}
                      onClick={() => jump(hits[index - 1])}
                    >
                      <ChevronUp className="size-4" />
                    </Button>
                    <Button
                      size="icon"
                      aria-label="Next match"
                      disabled={index >= hits.length - 1}
                      onClick={() => jump(hits[index + 1])}
                    >
                      <ChevronDown className="size-4" />
                    </Button>
                  </div>
                )}
              </div>
              {truncated && (
                <p className="text-xs">More matches may exist outside the search results.</p>
              )}
              <Turns key={turn} turns={data.turns} selected={turn} query={query} zone={zone} />
            </>
          )}
        </>
      )}
      <Modal
        open={confirm}
        onOpenChange={(open) => {
          if (!remove.isPending) setConfirm(open);
        }}
        title="Delete transcript?"
        description="This permanently removes the stored transcript and all its subagent transcripts from this Hub. Session and usage totals stay intact."
      >
        <div className="space-y-1 text-sm [overflow-wrap:anywhere]">
          <p>
            {tool.label} · {s.machine_hostname}
          </p>
          <p className="font-mono text-xs">{s.session_id}</p>
        </div>
        {remove.isError && (
          <p role="alert" className="mt-3 text-sm">
            Couldn’t delete the transcript. Try again.
          </p>
        )}
        <div className="mt-5 flex justify-end gap-2">
          <Button disabled={remove.isPending} onClick={() => setConfirm(false)}>
            Cancel
          </Button>
          <Button
            variant="danger"
            busy={remove.isPending}
            onClick={() =>
              remove.mutate({ machine_id: s.machine_id, session_id: s.session_id, tool: s.tool })
            }
          >
            {remove.isPending ? "Deleting" : "Delete transcript"}
          </Button>
        </div>
      </Modal>
    </section>
  );
}

const page = 32;

function Turns({
  turns,
  selected,
  query,
  zone,
}: {
  turns: TraceTurn[];
  selected?: number;
  query: string;
  zone: string;
}) {
  const position = turns.findIndex((t) => t.turn_index === selected);
  const [start, setStart] = useState(Math.max(0, position - 8));
  const [end, setEnd] = useState(start + page);
  const current = useRef<HTMLLIElement>(null);
  useEffect(() => {
    const turn = current.current;
    if (!turn) return;
    turn.focus({ preventScroll: true });
    // A single tool result can span many screens.
    (turn.querySelector("mark") ?? turn).scrollIntoView?.({ block: "center" });
  }, [selected]);

  return (
    <div className="max-h-[68dvh] overflow-y-auto border-y">
      {selected != null && position < 0 && (
        <p role="status" className="py-2 text-sm">
          This matching turn is no longer available.
        </p>
      )}
      {start > 0 && (
        <Button className="my-2" onClick={() => setStart(Math.max(0, start - page))}>
          Show earlier turns
        </Button>
      )}
      <ol className="divide-y">
        {turns.slice(start, end).map((turn) => {
          const active = selected === turn.turn_index;
          return (
            <li
              key={turn.turn_index}
              ref={active ? current : null}
              tabIndex={active ? -1 : undefined}
              aria-current={active || undefined}
              className="space-y-2 px-4 py-4 [overflow-wrap:anywhere] aria-[current=true]:bg-[var(--bg-subtle)] aria-[current=true]:shadow-[inset_2px_0_var(--accent)]"
            >
              <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs">
                <span className="font-mono text-[var(--text-muted)]">
                  <span className="sr-only">Turn </span>{turn.turn_index + 1}
                </span>
                <span className="font-medium">{roleLabel(turn.role)}</span>
                {(turn.tool_name || turn.model) && (
                  <span className="font-mono text-[var(--text-secondary)]">
                    {turn.tool_name ? <Highlight text={turn.tool_name} query={query} /> : turn.model}
                  </span>
                )}
                {turn.timestamp && (
                  <time
                    className="font-mono text-[11px] text-[var(--text-muted)] sm:ml-auto"
                    dateTime={turn.timestamp}
                  >
                    {formatTimestamp(turn.timestamp, zone)}
                  </time>
                )}
              </div>
              <p
                className={
                  turn.role.startsWith("tool_")
                    ? "font-mono text-xs leading-relaxed whitespace-pre-wrap"
                    : "text-sm leading-relaxed whitespace-pre-wrap"
                }
              >
                <Highlight text={turn.content} query={query} />
              </p>
            </li>
          );
        })}
      </ol>
      {end < turns.length && (
        <Button className="my-2" onClick={() => setEnd(end + page)}>
          Show later turns
        </Button>
      )}
    </div>
  );
}
