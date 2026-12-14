import { useState } from "react";
import { Button, Input } from "@/components/ui/primitives";
import { IntegrationIcon, matchesSearch, useCatalog } from "./Catalog";

export function ToolAllowlist({
  value,
  inherited,
  onChange,
  machine,
}: {
  value?: string[];
  inherited: string[];
  machine?: string;
  onChange: (value?: string[]) => void;
}) {
  const { tools, meta } = useCatalog();
  const [search, setSearch] = useState("");
  const selected = value ?? inherited;
  const choices = [...new Set([...tools.map((t) => t.id), ...selected])].filter((id) => {
    const item = tools.find((t) => t.id === id);
    return item ? matchesSearch(item, search) : id.includes(search);
  });
  return (
    <details className="w-full min-w-0 space-y-2 text-xs" open={!machine}>
      <summary className="cursor-pointer font-medium">
        {machine ? "Machine" : "Hub"} collection allowlist · {selected.length} tools
        <span className="ml-1 text-[var(--text-secondary)]">
          {value == null ? (machine ? "Inherited" : "Built-in defaults") : "Explicit"}
        </span>
      </summary>
      <p className="text-[var(--text-secondary)]">
        {machine
          ? "This setting replaces the Hub list for this machine."
          : "Controls uploads from enrolled machines. Local sources are managed in Integrations."}
      </p>
      <div className="flex flex-wrap items-center gap-2">
        <Input
          aria-label={"Find tools in " + (machine ?? "Hub") + " allowlist"}
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          placeholder="Find a tool…"
          className="max-w-64"
        />
        {value != null && (
          <Button size="sm" onClick={() => onChange(undefined)}>
            {machine ? "Inherit Hub list" : "Use built-in defaults"}
          </Button>
        )}
      </div>
      <div className="flex max-h-56 flex-wrap gap-2 overflow-y-auto">
        {choices.map((id) => (
          <label
            key={id}
            className="flex max-w-full cursor-pointer items-center gap-2 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-2.5 py-1.5"
          >
            <input
              type="checkbox"
              checked={selected.includes(id)}
              aria-label={"Allow " + meta(id, machine).label + " on " + (machine ?? "Hub")}
              onChange={(e) =>
                onChange(
                  e.target.checked ? [...selected, id] : selected.filter((tool) => tool !== id),
                )
              }
            />
            <IntegrationIcon id={id} machine={machine} className="size-4 rounded" />
            <span className="truncate">{meta(id, machine).label}</span>
          </label>
        ))}
        {!choices.length && <span className="text-[var(--text-muted)]">No matches</span>}
      </div>
    </details>
  );
}
