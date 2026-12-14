import { Trash2 } from "lucide-react";
import type { HubLoggingOverride, HubMachineConfigEntry, HubSettings } from "@/api/hub/config";
import { ToolAllowlist } from "@/components/integrations/ToolAllowlist";
import { Button, Input, Switch } from "@/components/ui/primitives";
import { StringListEditor } from "./StringListEditor";

export function MachineOverride({
  id,
  entry,
  defaults,
  defaultTools,
  change,
}: {
  id: string;
  entry: HubMachineConfigEntry;
  defaults: HubSettings["logging"];
  defaultTools: string[];
  change: (next?: HubMachineConfigEntry) => void;
}) {
  const logging = entry.logging ?? {};
  const redaction = logging.redaction ?? {};
  const patch = (values: HubLoggingOverride) =>
    change({ ...entry, logging: { ...logging, ...values } });
  return (
    <div className="space-y-3 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-3.5 py-2.5 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="font-mono">
          {id}
          {entry.hostname && entry.hostname !== id && (
            <div className="text-[var(--text-muted)]">{entry.hostname}</div>
          )}
        </div>
        <div className="flex items-center gap-4">
          <label className="flex items-center gap-2">
            Traces enabled
            <Switch
              aria-label={`Traces for ${id}`}
              checked={logging.traces ?? defaults.traces}
              onCheckedChange={(traces) => patch({ traces })}
            />
          </label>
          <Button
            size="icon"
            variant="ghost"
            aria-label={`Remove override ${id}`}
            onClick={() => change()}
          >
            <Trash2 className="h-3.5 w-3.5" />
          </Button>
        </div>
      </div>
      <ToolAllowlist
        machine={id}
        inherited={defaults.tools ?? defaultTools}
        value={logging.tools}
        onChange={(tools) => patch({ tools })}
      />
      <details className="space-y-3">
        <summary className="cursor-pointer font-medium">Hostname, exclusions and redaction</summary>
        <p className="text-[var(--text-secondary)]">
          Unset fields inherit the Hub defaults. Editing a list replaces it for this machine.
        </p>
        <div className="grid items-center gap-4 md:grid-cols-2">
          <label className="grid gap-1">
            Hostname for {id}
            <Input
              value={entry.hostname ?? ""}
              onChange={(e) => change({ ...entry, hostname: e.target.value })}
            />
          </label>
          <label className="flex items-center gap-2">
            Redact secrets
            <Switch
              aria-label={`Redact secrets for ${id}`}
              checked={redaction.enabled ?? defaults.redaction.enabled}
              onCheckedChange={(enabled) => patch({ redaction: { ...redaction, enabled } })}
            />
          </label>
          <StringListEditor
            label={`Exclude projects for ${id}`}
            placeholder="github.com/org/private"
            values={logging.exclude_projects ?? defaults.exclude_projects}
            onChange={(exclude_projects) => patch({ exclude_projects })}
          />
          <StringListEditor
            label={`Exclude traces only for ${id}`}
            placeholder="github.com/org/usage-only"
            values={logging.exclude_trace_projects ?? defaults.exclude_trace_projects}
            onChange={(exclude_trace_projects) => patch({ exclude_trace_projects })}
          />
          <StringListEditor
            label={`Extra redaction patterns for ${id}`}
            placeholder="SECRET_[0-9]+"
            values={redaction.extra_patterns ?? defaults.redaction.extra_patterns}
            onChange={(extra_patterns) => patch({ redaction: { ...redaction, extra_patterns } })}
          />
        </div>
        <Button
          size="sm"
          variant="secondary"
          onClick={() => change({ ...entry, logging: undefined })}
        >
          Reset all logging to Hub defaults
        </Button>
      </details>
    </div>
  );
}
