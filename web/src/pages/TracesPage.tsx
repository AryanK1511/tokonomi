import * as Collapsible from "@radix-ui/react-collapsible";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  Bot,
  Brain,
  ChevronDown,
  ChevronRight,
  Search,
  Terminal,
  Trash2,
  User,
  Wrench,
} from "lucide-react";
import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { useSearchParams } from "react-router-dom";
import { hubApi } from "@/api/client";
import type { TraceTurn } from "@/api/types";
import { CodeBlock } from "@/components/code/CodeBlock";
import {
  Button,
  HubUnavailableBanner,
  Input,
  Modal,
  PageHeader,
  Panel,
  ToolBadge,
} from "@/components/ui/primitives";
import {
  ALL_TOOLS,
  formatInteger,
  formatRelativeTime,
  formatTokens,
  shortProjectName,
  TOOL_META,
} from "@/lib/format";
import { cn } from "@/lib/utils";

function escapeRegex(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function renderSafeHighlightedSnippet(snippet: string, query: string) {
  if (/<mark>.*?<\/mark>/i.test(snippet)) {
    const parts = snippet.split(/(<mark>.*?<\/mark>)/gi);
    return parts.map((part, idx) => {
      const match = part.match(/^<mark>(.*)<\/mark>$/i);
      if (match) {
        return (
          <mark key={idx} className="trace-hit">
            {match[1]}
          </mark>
        );
      }
      return <Fragment key={idx}>{part}</Fragment>;
    });
  }
  const terms = query
    .trim()
    .split(/\s+/)
    .filter((t) => t.length > 0);
  if (terms.length === 0) {
    return snippet;
  }
  const pattern = new RegExp(`(${terms.map(escapeRegex).join("|")})`, "gi");
  const parts = snippet.split(pattern);
  return parts.map((part, idx) => {
    const isHit = terms.some((t) => t.toLowerCase() === part.toLowerCase());
    if (isHit) {
      return (
        <mark key={idx} className="trace-hit">
          {part}
        </mark>
      );
    }
    return <Fragment key={idx}>{part}</Fragment>;
  });
}

const ROLE_META: Record<
  TraceTurn["role"],
  { label: string; icon: typeof User; colorClass: string }
> = {
  user: { label: "Prompt", icon: User, colorClass: "text-sky-400" },
  assistant: { label: "Assistant", icon: Bot, colorClass: "text-emerald-400" },
  thinking: { label: "Thinking", icon: Brain, colorClass: "text-indigo-400" },
  tool_call: { label: "Tool Call", icon: Wrench, colorClass: "text-amber-400" },
  tool_result: { label: "Tool Output", icon: Terminal, colorClass: "text-zinc-400" },
};

function VirtualizedTranscript({
  turns,
  highlightedTurn,
}: {
  turns: TraceTurn[];
  highlightedTurn: number | null;
}) {
  const parentRef = useRef<HTMLDivElement | null>(null);
  const [collapsed, setCollapsed] = useState<Record<number, boolean>>({});

  const virtualizer = useVirtualizer({
    count: turns.length,
    getScrollElement: () => parentRef.current,
    estimateSize: () => 170,
    overscan: 5,
    initialRect: { width: 720, height: 560 },
  });

  useEffect(() => {
    if (highlightedTurn !== null) {
      const idx = turns.findIndex((t) => t.turn_index === highlightedTurn);
      if (idx >= 0) {
        virtualizer.scrollToIndex(idx, { align: "start" });
      }
    }
  }, [highlightedTurn, turns, virtualizer]);

  const toggleTurn = (turnIndex: number) => {
    setCollapsed((prev) => ({ ...prev, [turnIndex]: !prev[turnIndex] }));
  };

  const virtualItems = virtualizer.getVirtualItems();
  const itemsToRender =
    virtualItems.length > 0
      ? virtualItems
      : turns.map((_, idx) => ({ index: idx, key: idx, start: 0, size: 160 }));

  return (
    <div
      ref={parentRef}
      className="h-[600px] overflow-y-auto pr-1"
      data-testid="trace-transcript-viewport"
    >
      <div
        className="relative w-full space-y-2.5"
        style={{
          minHeight: virtualItems.length > 0 ? virtualizer.getTotalSize() : undefined,
        }}
      >
        {itemsToRender.map((vItem) => {
          const turn = turns[vItem.index];
          if (!turn) return null;
          const meta = ROLE_META[turn.role];
          const Icon = meta.icon;
          const isOpen = !collapsed[turn.turn_index];
          const isHighlighted = highlightedTurn === turn.turn_index;
          const isCodeBlock =
            turn.role === "tool_call" ||
            turn.role === "tool_result" ||
            Boolean(turn.language);

          return (
            <div key={turn.turn_index} data-index={vItem.index}>
              <Collapsible.Root
                open={isOpen}
                onOpenChange={() => toggleTurn(turn.turn_index)}
                className={cn(
                  "rounded-lg border bg-[var(--bg-canvas)] transition-colors",
                  isHighlighted
                    ? "border-amber-500/50 ring-1 ring-amber-500/25"
                    : "border-[var(--border-hairline)]",
                )}
              >
                <Collapsible.Trigger className="flex w-full items-center justify-between gap-2 px-3.5 py-2 text-left text-xs hover:bg-[var(--bg-elevated)]/40 cursor-pointer">
                  <div className="flex items-center gap-2">
                    {isOpen ? (
                      <ChevronDown className="h-3.5 w-3.5 text-[var(--text-muted)]" />
                    ) : (
                      <ChevronRight className="h-3.5 w-3.5 text-[var(--text-muted)]" />
                    )}
                    <Icon className={cn("h-3.5 w-3.5", meta.colorClass)} />
                    <span className="font-medium text-[var(--text-primary)]">
                      {meta.label}
                    </span>
                    {turn.tool_name && (
                      <span className="rounded bg-[var(--bg-elevated)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-secondary)]">
                        {turn.tool_name}
                      </span>
                    )}
                    {turn.model && (
                      <span className="font-mono text-[10px] text-[var(--text-muted)]">
                        {turn.model}
                      </span>
                    )}
                  </div>
                  <div className="flex items-center gap-3 font-mono text-[10px] text-[var(--text-muted)] tabular-nums">
                    <span>#{turn.turn_index}</span>
                    <span>{formatRelativeTime(turn.timestamp)}</span>
                  </div>
                </Collapsible.Trigger>

                <Collapsible.Content className="border-t border-[var(--border-hairline)] px-3.5 py-3">
                  {isCodeBlock ? (
                    <CodeBlock
                      code={turn.content}
                      language={turn.language ?? (turn.role === "tool_result" ? "bash" : "text")}
                    />
                  ) : (
                    <p className="whitespace-pre-wrap text-xs leading-relaxed text-[var(--text-primary)]">
                      {turn.content}
                    </p>
                  )}

                  {turn.tokens && (
                    <div className="mt-2.5 flex flex-wrap items-center gap-3 font-mono text-[10px] text-[var(--text-muted)] tabular-nums">
                      {turn.tokens.input_tokens ? (
                        <span>in {formatTokens(turn.tokens.input_tokens)}</span>
                      ) : null}
                      {turn.tokens.output_tokens ? (
                        <span>out {formatTokens(turn.tokens.output_tokens)}</span>
                      ) : null}
                      {turn.tokens.thinking_tokens ? (
                        <span>think {formatTokens(turn.tokens.thinking_tokens)}</span>
                      ) : null}
                      {turn.tokens.cache_read_tokens ? (
                        <span>cache {formatTokens(turn.tokens.cache_read_tokens)}</span>
                      ) : null}
                    </div>
                  )}
                </Collapsible.Content>
              </Collapsible.Root>
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function TracesPage({
  demoMode,
  onEnableDemo,
}: {
  demoMode: boolean;
  onEnableDemo: () => void;
}) {
  const queryClient = useQueryClient();
  const [searchParams, setSearchParams] = useSearchParams();
  const [query, setQuery] = useState(searchParams.get("q") ?? "");
  const [toolFilter, setToolFilter] = useState("all");
  const [machineFilter, setMachineFilter] = useState("all");
  const [selected, setSelected] = useState<{
    machineId: string;
    sessionId: string;
    turnIndex: number | null;
  } | null>(() => {
    const m = searchParams.get("machine");
    const s = searchParams.get("session");
    return m && s ? { machineId: m, sessionId: s, turnIndex: null } : null;
  });
  const [deleteDialogOpen, setDeleteDialogOpen] = useState(false);
  const [deleteNotice, setDeleteNotice] = useState<string | null>(null);

  const machinesQuery = useQuery({
    queryKey: ["machines", demoMode],
    queryFn: () => hubApi.getMachines(),
  });

  const searchQuery = useQuery({
    queryKey: ["traces-search", query, toolFilter, machineFilter, demoMode],
    queryFn: () =>
      hubApi.searchTraces(query, {
        tool: toolFilter,
        machine_id: machineFilter,
      }),
  });

  const effectiveSelected = useMemo(() => {
    if (selected) return selected;
    const first = searchQuery.data?.hits[0];
    if (!first) return null;
    return {
      machineId: first.machine_id,
      sessionId: first.session_id,
      turnIndex: first.turn_index,
    };
  }, [selected, searchQuery.data]);

  const transcriptQuery = useQuery({
    queryKey: [
      "trace-session",
      effectiveSelected?.machineId,
      effectiveSelected?.sessionId,
      demoMode,
    ],
    queryFn: () =>
      hubApi.getTraceSession(
        effectiveSelected!.machineId,
        effectiveSelected!.sessionId,
      ),
    enabled: Boolean(effectiveSelected),
  });

  const deleteMutation = useMutation({
    mutationFn: (req: { machine_id?: string; session_id?: string }) =>
      hubApi.deleteTraces(req),
    onSuccess: (res) => {
      setDeleteDialogOpen(false);
      setSelected(null);
      setSearchParams({});
      setDeleteNotice(
        `Deleted ${res.deleted_chunks} trace chunks across ${res.deleted_sessions} session(s). Usage events & subscription ROI were preserved.`,
      );
      void queryClient.invalidateQueries({ queryKey: ["traces-search"] });
      void queryClient.invalidateQueries({ queryKey: ["trace-session"] });
      void queryClient.invalidateQueries({ queryKey: ["sessions"] });
    },
  });

  if (searchQuery.error) {
    return (
      <div>
        <PageHeader
          title="Traces"
          subtitle="Instant cross-machine FTS5 transcript search and collapsible inspection"
        />
        <HubUnavailableBanner
          error={searchQuery.error as Error}
          onEnableDemo={onEnableDemo}
          onRetry={() => void searchQuery.refetch()}
        />
      </div>
    );
  }

  return (
    <div className="space-y-4">
      <PageHeader
        title="Traces"
        subtitle="Cross-machine FTS5 search with highlighted snippets, syntax-highlighted tool blocks, and safe trace deletion"
      />

      {deleteNotice && (
        <div
          role="status"
          className="flex items-center justify-between rounded-lg border border-emerald-500/30 bg-emerald-500/10 px-4 py-2 text-xs text-emerald-300"
        >
          <span>{deleteNotice}</span>
          <button
            type="button"
            onClick={() => setDeleteNotice(null)}
            className="text-[11px] underline cursor-pointer"
          >
            Dismiss
          </button>
        </div>
      )}

      <div className="flex flex-wrap items-center gap-2.5">
        <div className="relative min-w-[280px] flex-1">
          <Search className="pointer-events-none absolute top-2.5 left-3 h-3.5 w-3.5 text-[var(--text-muted)]" />
          <Input
            aria-label="Search traces"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Instant FTS5 search across prompts, replies, tool calls (e.g. ETag, FTS5, resolve_asset)…"
            className="h-9 pl-9 font-mono text-xs"
          />
        </div>

        <div className="inline-flex items-center gap-0.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-panel)] p-0.5">
          <button
            type="button"
            onClick={() => setToolFilter("all")}
            className={cn(
              "rounded-md px-2.5 py-1 text-xs font-medium cursor-pointer",
              toolFilter === "all"
                ? "bg-[var(--bg-elevated)] text-[var(--text-primary)]"
                : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]",
            )}
          >
            All
          </button>
          {ALL_TOOLS.map((tool) => (
            <button
              key={tool}
              type="button"
              onClick={() => setToolFilter(tool)}
              className={cn(
                "rounded-md px-2.5 py-1 text-xs font-medium cursor-pointer",
                toolFilter === tool
                  ? "bg-[var(--bg-elevated)] text-[var(--text-primary)]"
                  : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]",
              )}
            >
              {TOOL_META[tool].shortLabel}
            </button>
          ))}
        </div>

        <select
          aria-label="Filter traces by machine"
          value={machineFilter}
          onChange={(e) => setMachineFilter(e.target.value)}
          className="h-9 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-panel)] px-2.5 font-mono text-xs text-[var(--text-primary)]"
        >
          <option value="all">All Machines</option>
          {(machinesQuery.data ?? []).map((m) => (
            <option key={m.machine_id} value={m.machine_id}>
              {m.hostname}
            </option>
          ))}
        </select>
      </div>

      <div className="grid grid-cols-1 gap-4 lg:grid-cols-12">
        <Panel className="flex flex-col overflow-hidden lg:col-span-5">
          <div className="flex items-center justify-between border-b border-[var(--border-hairline)] px-3.5 py-2.5 text-xs">
            <span className="font-semibold">Search Matches</span>
            {searchQuery.data && (
              <span className="font-mono text-[11px] text-[var(--text-muted)] tabular-nums">
                {formatInteger(searchQuery.data.total_hits)} hits ·{" "}
                {searchQuery.data.elapsed_ms}ms
              </span>
            )}
          </div>

          <div className="max-h-[640px] divide-y divide-[var(--border-hairline)] overflow-y-auto">
            {searchQuery.isLoading ? (
              <div className="p-6 text-center text-xs text-[var(--text-muted)]">
                Searching trace archive…
              </div>
            ) : (searchQuery.data?.hits.length ?? 0) === 0 ? (
              <div className="p-8 text-center text-xs text-[var(--text-muted)]">
                No trace matches found. Try clearing filters or searching another term.
              </div>
            ) : (
              searchQuery.data!.hits.map((hit) => {
                const isSelected =
                  effectiveSelected?.machineId === hit.machine_id &&
                  effectiveSelected?.sessionId === hit.session_id &&
                  effectiveSelected?.turnIndex === hit.turn_index;
                return (
                  <button
                    key={hit.hit_id}
                    type="button"
                    onClick={() =>
                      setSelected({
                        machineId: hit.machine_id,
                        sessionId: hit.session_id,
                        turnIndex: hit.turn_index,
                      })
                    }
                    className={cn(
                      "w-full p-3.5 text-left transition-colors cursor-pointer hover:bg-[var(--bg-elevated)]/60",
                      isSelected && "bg-[var(--bg-elevated)]",
                    )}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex items-center gap-1.5">
                        <ToolBadge tool={hit.tool} compact />
                        <span className="font-mono text-[11px] text-[var(--text-secondary)]">
                          {hit.machine_hostname}
                        </span>
                      </div>
                      <span className="font-mono text-[10px] text-[var(--text-muted)]">
                        turn #{hit.turn_index} · {formatRelativeTime(hit.timestamp)}
                      </span>
                    </div>

                    <p className="mt-2 line-clamp-3 font-mono text-[11px] leading-relaxed text-[var(--text-primary)]">
                      {renderSafeHighlightedSnippet(hit.snippet, query)}
                    </p>

                    <div className="mt-2 flex items-center justify-between font-mono text-[10px] text-[var(--text-muted)]">
                      <span>
                        {hit.session_id} · {shortProjectName(hit.project)}
                      </span>
                      <span>{hit.role}</span>
                    </div>
                  </button>
                );
              })
            )}
          </div>
        </Panel>

        <Panel className="flex flex-col overflow-hidden lg:col-span-7">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border-hairline)] px-4 py-2.5">
            {transcriptQuery.data ? (
              <div className="flex items-center gap-2">
                <ToolBadge tool={transcriptQuery.data.tool} compact />
                <div>
                  <div className="font-mono text-xs font-semibold">
                    {transcriptQuery.data.session_id}
                  </div>
                  <div className="font-mono text-[10px] text-[var(--text-muted)]">
                    {transcriptQuery.data.machine_hostname} ·{" "}
                    {shortProjectName(transcriptQuery.data.project)} ·{" "}
                    {transcriptQuery.data.turn_count} turns
                  </div>
                </div>
              </div>
            ) : (
              <div className="text-xs font-semibold text-[var(--text-secondary)]">
                Transcript Viewer
              </div>
            )}

            {effectiveSelected && transcriptQuery.data && (
              <Button
                variant="danger"
                size="sm"
                onClick={() => setDeleteDialogOpen(true)}
              >
                <Trash2 className="h-3.5 w-3.5" />
                Delete Trace
              </Button>
            )}
          </div>

          <div className="p-3.5">
            {!effectiveSelected ? (
              <div className="py-16 text-center text-xs text-[var(--text-muted)]">
                Select a search hit to inspect its transcript.
              </div>
            ) : transcriptQuery.isLoading ? (
              <div className="py-16 text-center text-xs text-[var(--text-muted)]">
                Loading transcript chunks…
              </div>
            ) : transcriptQuery.error || !transcriptQuery.data ? (
              <div className="py-16 text-center text-xs text-[var(--text-muted)]">
                No transcript available for this session (traces may have been deleted).
              </div>
            ) : (
              <VirtualizedTranscript
                turns={transcriptQuery.data.turns}
                highlightedTurn={effectiveSelected.turnIndex}
              />
            )}
          </div>
        </Panel>
      </div>

      <Modal
        open={deleteDialogOpen}
        onOpenChange={setDeleteDialogOpen}
        title="Delete Trace Transcript?"
        description="This permanently removes archived trace chunks and FTS5 index rows for this session."
      >
        <div className="space-y-4 text-xs">
          <div className="rounded-md border border-emerald-500/25 bg-emerald-500/8 p-3 text-emerald-300">
            Usage statistics, token totals, API-equivalent costs, and subscription ROI are{" "}
            <strong>never</strong> deleted by trace removal.
          </div>

          {effectiveSelected && (
            <div className="font-mono text-[11px] text-[var(--text-secondary)]">
              Target: {effectiveSelected.machineId} / {effectiveSelected.sessionId}
            </div>
          )}

          <div className="flex justify-end gap-2">
            <Button variant="secondary" onClick={() => setDeleteDialogOpen(false)}>
              Cancel
            </Button>
            <Button
              variant="danger"
              disabled={deleteMutation.isPending}
              onClick={() => {
                if (!effectiveSelected) return;
                deleteMutation.mutate({
                  machine_id: effectiveSelected.machineId,
                  session_id: effectiveSelected.sessionId,
                });
              }}
            >
              {deleteMutation.isPending ? "Deleting…" : "Confirm Delete Trace"}
            </Button>
          </div>
        </div>
      </Modal>
    </div>
  );
}
