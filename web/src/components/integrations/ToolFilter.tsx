import { useEffect, useRef, useState } from "react";
import { Check, ChevronDown, ListFilter } from "lucide-react";
import { Input } from "@/components/ui/primitives";
import { IntegrationIcon, matchesSearch, useCatalog } from "./Catalog";

export function ToolFilter({
  selected,
  onChange,
}: {
  selected: string[];
  onChange: (next: string[]) => void;
}) {
  const { tools, meta } = useCatalog();
  const [open, setOpen] = useState(false);
  const [search, setSearch] = useState("");
  const container = useRef<HTMLDivElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const matches = tools.filter((item) => matchesSearch(item, search));

  useEffect(() => {
    if (!open) return;
    function closeOutside(event: Event) {
      if (!container.current?.contains(event.target as Node)) setOpen(false);
    }
    document.addEventListener("pointerdown", closeOutside);
    document.addEventListener("focusin", closeOutside);
    return () => {
      document.removeEventListener("pointerdown", closeOutside);
      document.removeEventListener("focusin", closeOutside);
    };
  }, [open]);

  function choose(id: string) {
    if (!id) {
      onChange([]);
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
      className="tool-filter relative flex max-w-full flex-wrap items-center gap-1 text-xs"
      onMouseDown={(event) => {
        // WebKit focuses the containing main on button press, closing the menu before click.
        if (open && event.target instanceof Element && event.target.closest("button")) {
          event.preventDefault();
        }
      }}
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
        {selected.length === 1 ? (
          <IntegrationIcon id={selected[0]} className="size-4 rounded-sm" />
        ) : (
          <ListFilter size={14} />
        )}
        <span className="max-w-40 truncate">{summary}</span>
        <ChevronDown size={12} />
      </button>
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
