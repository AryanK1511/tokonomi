import { InlineLoading } from "@/components/ui/Loading";
import { useState } from "react";
import { Check, SlidersHorizontal, X } from "lucide-react";
import { useAttributionQuery, type AttributionGroupBy } from "@/api/hub/attribution";
import { useMachinesQuery } from "@/api/hub/machines";
import type { Dimension } from "@/api/hub/types";
import { ToolFilter } from "@/components/integrations/ToolFilter";
import { Button, Input, Modal } from "@/components/ui/primitives";
import { clearBucket, useActivity } from "@/lib/activity";
import { groupLabel } from "@/lib/format";
import { TimePicker } from "./TimePicker";

const fields = {
  machine_id: "Machine",
  project: "Project",
  model: "Model",
  provider: "Provider",
  subagents: "Subagents",
};
type Field = keyof typeof fields;
const names = Object.keys(fields) as Field[];

function useFilterOptions(field: Field) {
  const { filters, params } = useActivity();
  const selected = params.getAll(field);
  const scoped = { ...filters };
  delete scoped[field];
  const by: AttributionGroupBy =
    field === "machine_id" ? "machine" : field === "subagents" ? "subagent" : field;
  const rows = useAttributionQuery(by, scoped, field !== "subagents" && field !== "machine_id");
  const machines = useMachinesQuery(scoped, field === "machine_id");
  const request = field === "machine_id" ? machines : rows;
  const options =
    field === "subagents"
      ? [
          { key: "only", label: "Subagents only" },
          { key: "exclude", label: "Primary sessions only" },
        ]
      : field === "machine_id"
        ? machines.data?.map((m) => ({ key: m.machine_id, label: m.hostname }))
        : rows.data?.rows;
  return { options, request, selected };
}

function FilterLabel({ field, value }: { field: Field; value: string }) {
  const { options } = useFilterOptions(field);
  const label = options?.find(({ key }) => key === value)?.label ?? value;
  return (
    <span className="truncate font-mono" title={value}>
      {groupLabel(field, value, label)}
    </span>
  );
}

function FilterValues({ field, onChange }: { field: Field; onChange: (values: string[]) => void }) {
  const [search, setSearch] = useState("");
  const { options, request, selected } = useFilterOptions(field);

  function toggle(value: string) {
    if (selected.includes(value)) onChange(selected.filter((v) => v !== value));
    else onChange(field === "subagents" ? [value] : [...selected, value]);
  }

  if (field !== "subagents" && request.isError) {
    return (
      <p role="alert">
        Couldn’t load {fields[field].toLowerCase()}s.{" "}
        <Button onClick={() => void request.refetch()}>Retry</Button>
      </p>
    );
  }
  const matches = options?.filter(({ key, label }) =>
    (key + " " + label).toLowerCase().includes(search.trim().toLowerCase()),
  );
  return (
    <div className="min-w-0 flex-1">
      {field !== "subagents" && (
        <Input
          autoFocus
          type="search"
          aria-label={"Search " + fields[field].toLowerCase() + "s"}
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          placeholder="Search…"
        />
      )}
      <div className="mt-1 max-h-64 overflow-y-auto">
        {!matches && (
          <div className="px-2"><InlineLoading label="Loading options" /></div>
        )}
        {matches?.length === 0 && <p className="p-2 text-sm">No matches</p>}
        {matches?.map(({ key, label }) => (
          <button
            type="button"
            key={key}
            aria-pressed={selected.includes(key)}
            onClick={() => toggle(key)}
            className="flex w-full items-center gap-2 rounded px-2 py-2 text-left text-[13px] hover:bg-[var(--bg-subtle)]"
          >
            <span className="min-w-0 flex-1 break-words">
              {groupLabel(field, key, label)}
              {key !== label && field !== "subagents" && (
                <span className="block break-all font-mono text-[11px] text-[var(--text-muted)]">
                  {key}
                </span>
              )}
            </span>
            {selected.includes(key) && <Check className="size-4 shrink-0" aria-hidden />}
          </button>
        ))}
      </div>
    </div>
  );
}

export function ActivityHeader({ title }: { title: string }) {
  const { params, setParams, zone } = useActivity();
  const [open, setOpen] = useState(false);
  const [field, setField] = useState<Field>("machine_id");
  const active = names.flatMap((key) => params.getAll(key).map((value) => ({ key, value })));
  function update(key: Dimension, values: string[]) {
    const next = clearBucket(new URLSearchParams(params));
    next.delete(key);
    for (const value of values) next.append(key, value);
    setParams(next);
  }

  return (
    <header className="activity-header">
      <div className="page-line">
        <h1>{title}</h1>
        <div className="page-controls">
          <ToolFilter
            selected={params.getAll("tool")}
            onChange={(values) => update("tool", values)}
          />
          <Button
            className="h-[34px] bg-[var(--bg-panel)] text-[13px] font-normal"
            onClick={() => setOpen(true)}
          >
            <SlidersHorizontal size={14} aria-hidden /> Filters
            {active.length ? " · " + active.length : ""}
          </Button>
          <TimePicker params={params} zone={zone} onChange={setParams} />
        </div>
      </div>
      {!!active.length && (
        <div className="mt-3 flex flex-wrap gap-2">
          {active.map(({ key, value }) => (
            <Button
              key={key + "-" + value}
              size="sm"
              className="max-w-full bg-[var(--bg-subtle)]"
              onClick={() =>
                update(
                  key,
                  params.getAll(key).filter((v) => v !== value),
                )
              }
            >
              {fields[key]}{" "}
              <FilterLabel field={key} value={value} />
              <X size={13} />
            </Button>
          ))}
        </div>
      )}
      <Modal
        open={open}
        onOpenChange={setOpen}
        title="Filter activity"
        description="Selections within a filter are combined. Activity must match each active filter."
      >
        <div className="flex min-h-48 gap-3">
          <div className="flex shrink-0 flex-col">
            {names.map((name) => (
              <Button
                key={name}
                variant={field === name ? "secondary" : "ghost"}
                className="justify-start"
                aria-pressed={field === name}
                onClick={() => setField(name)}
              >
                {fields[name]}
                {params.has(name) && " · " + params.getAll(name).length}
              </Button>
            ))}
          </div>
          <FilterValues key={field} field={field} onChange={(values) => update(field, values)} />
        </div>
        <div className="mt-4 flex justify-between border-t pt-3">
          <Button
            variant="ghost"
            disabled={!active.length}
            onClick={() => {
              const next = clearBucket(new URLSearchParams(params));
              for (const name of names) next.delete(name);
              setParams(next);
            }}
          >
            Clear filters
          </Button>
          <Button variant="default" onClick={() => setOpen(false)}>
            Done
          </Button>
        </div>
      </Modal>
    </header>
  );
}
