import { useEffect, useRef, useState } from "react";
import { Check, ChevronDown, ListFilter } from "lucide-react";
import { Input } from "@/components/ui/primitives";
import { cn } from "@/lib/utils";
import { IntegrationIcon, matchesSearch, useCatalog } from "./Catalog";

export function ToolFilter({
  selected,
  onChange,
  single,
  traces,
}: {
  selected: string[];
  onChange: (next: string[]) => void;
  single?: boolean;
  traces?: boolean;
}) {
  const { tools, meta } = useCatalog();
  const [open, setOpen] = useState(false);
  const [search, setSearch] = useState("");
  const container = useRef<HTMLDivElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const items = traces ? tools.filter((t) => t.capabilities.includes("traces")) : tools;
  const matches = items.filter((item) => matchesSearch(item, search));
  const quick = single
    ? items.filter((t) => t.machines.some((m) => m.status === "detected")).slice(0, 3)
    : [];

  useEffect(() => {
    if (!open) return;
    const clickAway = (event: MouseEvent) => {
      if (!container.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", clickAway);
    return () => document.removeEventListener("mousedown", clickAway);
  }, [open]);

  function choose(id: string) {
    if (!id || single) {
      onChange(id ? [id] : []);
      setOpen(false);
      toggle.current?.focus();
    } else {
      onChange(selected.includes(id) ? selected.filter((v) => v !== id) : [...selected, id]);
    }
  }

  const summary =
    selected.length === 0
      ? "All Tools"
      : selected.length === 1
        ? meta(selected[0]).label
        : selected.length + " tools";
  return (
    <div
      ref={container}
      className="relative flex max-w-full flex-wrap items-center gap-1 text-xs"
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          setOpen(false);
          toggle.current?.focus();
        }
      }}
    >
      <button
        type="button"
        ref={toggle}
        onClick={() => {
          setOpen(!open);
          setSearch("");
        }}
        aria-expanded={open}
        aria-label={"Filter tools · " + summary}
        className="inline-flex h-[34px] max-w-full cursor-pointer items-center gap-2 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-panel)] px-2.5 text-[13px] font-normal"
      >
        <ListFilter size={14} />
        <span className="max-w-40 truncate">{summary}</span>
        <ChevronDown size={12} />
      </button>
      {quick.map(({ id }) => (
        <button
          key={id}
          type="button"
          aria-pressed={selected.includes(id)}
          className={cn(
            "max-w-40 cursor-pointer truncate rounded-md px-2 py-1.5 text-[var(--text-secondary)] hover:bg-[var(--bg-elevated)]",
            selected.includes(id) && "bg-[var(--bg-elevated)] text-[var(--text-primary)]",
          )}
          onClick={() => choose(selected.includes(id) ? "" : id)}
        >
          {meta(id).shortLabel}
        </button>
      ))}
      {open && (
        <div className="absolute left-0 top-full z-30 mt-1.5 w-64 max-w-[calc(100vw-2rem)] rounded-lg border border-[var(--border-strong)] bg-[var(--bg-panel)] p-2 shadow-xl">
          <Input
            autoFocus
            aria-label="Search tools"
            placeholder="Search tools…"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
          <div className="mt-1 max-h-64 space-y-0.5 overflow-y-auto">
            <button
              type="button"
              className="w-full cursor-pointer rounded px-2 py-2 text-left hover:bg-[var(--bg-elevated)]"
              onClick={() => choose("")}
            >
              All Tools
            </button>
            {matches.map(({ id, name }) => (
              <button
                key={id}
                type="button"
                aria-label={name}
                aria-pressed={selected.includes(id)}
                className="flex w-full cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-left hover:bg-[var(--bg-elevated)]"
                onClick={() => choose(id)}
              >
                <IntegrationIcon id={id} className="size-5" />
                <span className="min-w-0 flex-1 truncate">{name}</span>
                {selected.includes(id) && <Check size={14} />}
              </button>
            ))}
            {!matches.length && <p className="p-2 text-[var(--text-muted)]">No matching tools</p>}
          </div>
        </div>
      )}
    </div>
  );
}
