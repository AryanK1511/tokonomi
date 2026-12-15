import { useState } from "react";
import { type HubMachineConfigEntry, type HubSettings } from "@/api/hub/config";
import { useMachinesQuery } from "@/api/hub/machines";
import { useCatalog } from "@/components/integrations/Catalog";
import { ToolAllowlist } from "@/components/integrations/ToolAllowlist";
import { Button, Input } from "@/components/ui/primitives";
import { DeleteTranscripts } from "./DeleteTranscripts";
import { LocalPrivacy, type SettingsProps, Toggle } from "./LocalSettings";
import { MachineOverride } from "./MachineOverride";
import { StringListEditor } from "./StringListEditor";

export function PrivacySettings({ config, update }: SettingsProps) {
  const [machineId, setMachineId] = useState("");
  const { tools } = useCatalog();
  const { data: machines } = useMachinesQuery();
  const defaultTools = tools.filter((t) => t.built_in).map((t) => t.id);
  const overrides = config.hub?.machines ?? {};
  const configured = config.hub?.logging;
  const defaults = {
    traces: configured?.traces ?? true,
    tools: configured?.tools,
    exclude_projects: configured?.exclude_projects ?? [],
    exclude_trace_projects: configured?.exclude_trace_projects ?? [],
    redaction: {
      enabled: configured?.redaction?.enabled ?? true,
      extra_patterns: configured?.redaction?.extra_patterns ?? [],
    },
  };
  function logging(patch: Partial<HubSettings["logging"]>) {
    update((c) => ({ ...c, hub: { ...c.hub, logging: { ...c.hub?.logging, ...patch } } }));
  }
  function setOverride(id: string, entry?: HubMachineConfigEntry) {
    const next = entry ? { ...overrides, [id]: entry } : { ...overrides };
    if (!entry) delete next[id];
    update((c) => ({ ...c, hub: { ...c.hub, machines: next } }));
  }
  const id = machineId.trim();
  return (
    <div className="divide-y divide-[var(--border-hairline)] [&>section]:py-6 [&>section:first-child]:pt-0">
      <LocalPrivacy config={config} update={update} />
      <section className="space-y-4">
        <h2 className="text-base font-semibold">Remote collection defaults</h2>
        <div className="grid gap-4 md:grid-cols-2">
          <Toggle
            label="Accept remote traces"
            checked={defaults.traces}
            change={(traces) => logging({ traces })}
          />
          <Toggle
            label="Redact secrets in remote traces"
            checked={defaults.redaction.enabled}
            change={(enabled) => logging({ redaction: { ...defaults.redaction, enabled } })}
          />
          <StringListEditor
            label="Exclude remote projects"
            placeholder="github.com/org/private"
            values={defaults.exclude_projects}
            onChange={(exclude_projects) => logging({ exclude_projects })}
          />
          <StringListEditor
            label="Exclude remote traces only"
            placeholder="github.com/org/work"
            values={defaults.exclude_trace_projects}
            onChange={(exclude_trace_projects) => logging({ exclude_trace_projects })}
          />
          <StringListEditor
            label="Extra remote redaction patterns"
            placeholder="SECRET_[0-9]+"
            values={defaults.redaction.extra_patterns}
            onChange={(extra_patterns) =>
              logging({ redaction: { ...defaults.redaction, extra_patterns } })
            }
          />
        </div>
        <ToolAllowlist
          inherited={defaultTools}
          value={defaults.tools}
          onChange={(tools) => logging({ tools })}
        />
      </section>
      <section className="space-y-4">
        <h2 className="text-base font-semibold">Machine overrides</h2>
        <div className="flex flex-wrap gap-2">
          <Input
            aria-label="New machine ID"
            className="max-w-md font-mono"
            placeholder="Machine ID"
            value={machineId}
            onChange={(e) => setMachineId(e.target.value)}
            list="machine-ids"
          />
          <datalist id="machine-ids">
            {machines
              ?.filter((m) => !m.is_local && !Object.hasOwn(overrides, m.machine_id))
              .map((m) => (
                <option key={m.machine_id} value={m.machine_id}>
                  {m.hostname}
                </option>
              ))}
          </datalist>
          <Button
            disabled={!id || Object.hasOwn(overrides, id)}
            onClick={() => {
              setOverride(id, {
                hostname: machines?.find((m) => m.machine_id === id)?.hostname ?? id,
              });
              setMachineId("");
            }}
          >
            Add override
          </Button>
        </div>
        {Object.entries(overrides).map(([machine, entry]) => (
          <MachineOverride
            key={machine}
            id={machine}
            entry={entry}
            defaults={defaults}
            defaultTools={defaultTools}
            change={(next) => setOverride(machine, next)}
          />
        ))}
      </section>
      <DeleteTranscripts />
    </div>
  );
}
