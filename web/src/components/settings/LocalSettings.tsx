import type { CapturePolicy, TokonomiConfig, WatcherSettings } from "@/api/hub/config";
import { Input, Panel, Switch } from "@/components/ui/primitives";
import { exactInteger, parseAmount } from "@/lib/amounts";
import { StringListEditor } from "./StringListEditor";

const watcherFields = [
  ["debounce_ms", "Debounce (ms)", 300],
  ["rescan_interval_secs", "Full rescan interval (seconds)", 300],
  ["wake_jump_threshold_secs", "Wake threshold (seconds)", 30],
] as const satisfies readonly [keyof WatcherSettings, string, number][];

function Toggle({
  label,
  checked,
  change,
}: {
  label: string;
  checked?: boolean;
  change: (value: boolean) => void;
}) {
  return (
    <label className="flex items-center justify-between gap-3 text-xs font-medium">
      {label}
      <Switch aria-label={label} checked={checked ?? true} onCheckedChange={change} />
    </label>
  );
}

export function LocalSettings({
  config,
  update,
}: {
  config: TokonomiConfig;
  update: (change: (current: TokonomiConfig) => TokonomiConfig) => void;
}) {
  const { capture = {}, watcher = {}, sync = {} } = config;
  const setCapture = (patch: CapturePolicy) =>
    update((c) => ({ ...c, capture: { ...c.capture, ...patch } }));

  return (
    <>
      <Panel className="space-y-4 p-4">
        <div>
          <h2 className="text-sm font-semibold">Local Machine</h2>
          <p className="mt-1 text-xs text-[var(--text-secondary)]">
            The database path and local collection setting take effect on restart. Command-line
            flags --db and --no-scan take precedence.
          </p>
        </div>
        <label className="grid gap-1 text-xs font-medium">
          Database path
          <Input
            className="font-mono"
            placeholder="~/.local/share/tokonomi/tokonomi.sqlite"
            value={config.db_path ?? ""}
            onChange={(e) => {
              const path = e.target.value;
              update((c) => ({ ...c, db_path: path || null }));
            }}
          />
        </label>
        <Toggle
          label="Collect local logs on this Hub"
          checked={config.hub.local_collection}
          change={(local_collection) =>
            update((c) => ({ ...c, hub: { ...c.hub, local_collection } }))
          }
        />
      </Panel>

      <Panel className="space-y-4 p-4">
        <h2 className="text-sm font-semibold">Local capture</h2>
        <div className="grid items-center gap-4 md:grid-cols-2">
          <Toggle
            label="Capture local traces"
            checked={capture.traces}
            change={(traces) => setCapture({ traces })}
          />
          <label className="grid gap-1 text-xs font-medium">
            Trace retention (days)
            <Input
              type="number"
              min={1}
              step={1}
              placeholder="Keep indefinitely"
              value={String(capture.trace_retention_days ?? "")}
              onChange={(e) => {
                const days = e.target.value;
                if (!days) setCapture({ trace_retention_days: null });
                else if (parseAmount(days, 0) !== null)
                  setCapture({ trace_retention_days: exactInteger(days) });
              }}
            />
          </label>
          {capture.trace_retention_days === 0 && (
            <p role="alert" className="text-xs text-[var(--status-err)] md:col-span-2">
              Enter at least one day or clear the field to keep traces indefinitely.
            </p>
          )}
          <StringListEditor
            label="Exclude local projects"
            placeholder="github.com/org/private"
            values={capture.exclude_projects ?? []}
            onChange={(exclude_projects) => setCapture({ exclude_projects })}
          />
          <StringListEditor
            label="Exclude local traces only"
            placeholder="github.com/org/usage-only"
            values={capture.exclude_trace_projects ?? []}
            onChange={(exclude_trace_projects) => setCapture({ exclude_trace_projects })}
          />
          <Toggle
            label="Redact secrets in local traces"
            checked={capture.redaction?.enabled}
            change={(enabled) => setCapture({ redaction: { ...capture.redaction, enabled } })}
          />
          <StringListEditor
            label="Extra local redaction patterns"
            placeholder="SECRET_[0-9]+"
            values={capture.redaction?.extra_patterns ?? []}
            onChange={(extra_patterns) =>
              setCapture({ redaction: { ...capture.redaction, extra_patterns } })
            }
          />
        </div>
      </Panel>

      <Panel className="space-y-3 p-4">
        <h2 className="text-sm font-semibold">File watcher</h2>
        <div className="grid gap-4 md:grid-cols-3">
          {watcherFields.map(([key, label, fallback]) => (
            <label key={key} className="grid gap-1 text-xs font-medium">
              {label}
              <Input
                type="number"
                min={0}
                step={1}
                placeholder={String(fallback)}
                value={String(key in watcher ? (watcher[key] ?? "") : fallback)}
                onChange={(e) => {
                  const value = e.target.value;
                  if (value && parseAmount(value, 0) == null) return;
                  update((c) => ({
                    ...c,
                    watcher: { ...c.watcher, [key]: value ? exactInteger(value) : undefined },
                  }));
                }}
              />
            </label>
          ))}
        </div>
      </Panel>

      <Panel className="space-y-3 p-4">
        <h2 className="text-sm font-semibold">Agent sync</h2>
        <p className="text-xs text-[var(--text-secondary)]">
          Only an enrolled standalone Agent uploads data. The Hub does not forward local data.
        </p>
        <div className="grid gap-4 md:grid-cols-2">
          <Toggle
            label="Sync usage"
            checked={sync.usage}
            change={(usage) => update((c) => ({ ...c, sync: { ...c.sync, usage } }))}
          />
          <Toggle
            label="Sync traces"
            checked={sync.traces}
            change={(traces) => update((c) => ({ ...c, sync: { ...c.sync, traces } }))}
          />
        </div>
      </Panel>
    </>
  );
}
