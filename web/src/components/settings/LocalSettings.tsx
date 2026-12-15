import type { CapturePolicy, TokonomiConfig, WatcherSettings } from "@/api/hub/config";
import { Input, Switch } from "@/components/ui/primitives";
import { exactInteger, parseAmount } from "@/lib/amounts";
import { StringListEditor } from "./StringListEditor";

const watcherFields = [
  ["debounce_ms", "Debounce (ms)", 300],
  ["rescan_interval_secs", "Full rescan interval (seconds)", 300],
  ["wake_jump_threshold_secs", "Wake threshold (seconds)", 30],
] as const satisfies readonly [keyof WatcherSettings, string, number][];

export function Toggle({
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

type NumberField = keyof WatcherSettings | "trace_retention_days";
export type InvalidNumbers = Partial<Record<NumberField, string>>;

export interface SettingsProps {
  config: TokonomiConfig;
  invalid?: InvalidNumbers;
  update: (change: (current: TokonomiConfig) => TokonomiConfig, invalid?: InvalidNumbers) => void;
}

function NumberSetting({
  field, label, value, invalid, update,
}: Pick<SettingsProps, "invalid" | "update"> & {
  field: NumberField;
  label: string;
  value?: number | bigint | null;
}) {
  const retention = field === "trace_retention_days";
  const error = invalid?.[field] !== undefined;
  function edit(input: HTMLInputElement) {
    const next = { ...invalid };
    const digits = parseAmount(input.value, 0);
    const unlimited = retention && !input.value && !input.validity.badInput;
    if (!unlimited && (digits == null || (retention && digits === "0"))) {
      next[field] = input.value;
      update((c) => c, next);
      return;
    }
    delete next[field];
    update((c) => {
      if (retention) {
        c.capture ??= {};
        c.capture.trace_retention_days = digits == null ? null : exactInteger(digits);
      } else if (digits != null) {
        c.watcher ??= {};
        c.watcher[field] = exactInteger(digits);
      }
      return c;
    }, next);
  }
  return (
    <div className="grid content-start gap-1 text-xs font-medium">
      <label htmlFor={field}>{label}</label>
      <Input
        id={field}
        type="number"
        min={retention ? 1 : 0}
        step={1}
        required={!retention}
        placeholder={retention ? "Keep indefinitely" : undefined}
        value={invalid?.[field] ?? String(value ?? "")}
        aria-invalid={error}
        aria-describedby={error ? field + "-error" : undefined}
        onChange={(e) => edit(e.currentTarget)}
        onInput={(e) => {
          // A malformed number and an empty input both have value "", so change can be skipped.
          if (retention && !e.currentTarget.value) edit(e.currentTarget);
        }}
      />
      {error && (
        <p id={field + "-error"} role="alert" className="text-[var(--status-err)]">
          {retention
            ? "Enter at least one day or clear the field to keep traces indefinitely."
            : "Enter a whole number of zero or more."}
        </p>
      )}
    </div>
  );
}

const zones =
  typeof Intl.supportedValuesOf === "function" ? Intl.supportedValuesOf("timeZone") : [];

export function GeneralSettings({ config, update, invalid }: SettingsProps) {
  const { watcher = {} } = config;
  return (
    <div className="divide-y divide-[var(--border-hairline)] [&>section]:py-6 [&>section:first-child]:pt-0">
      <section className="space-y-4">
        <h2 className="text-base font-semibold">Reporting &amp; Hub</h2>
        <div className="grid gap-4 sm:grid-cols-2">
          <div>
            <label htmlFor="reporting-zone" className="text-xs font-medium">
              Reporting time zone
            </label>
            <Input
              id="reporting-zone"
              className="mt-1 font-mono"
              list="zone-names"
              value={config.reporting_time_zone ?? ""}
              placeholder="Automatic"
              onChange={(e) =>
                update((c) => ({ ...c, reporting_time_zone: e.target.value || null }))
              }
            />
            <datalist id="zone-names">
              <option value="UTC" />
              {zones.map((name) => (
                <option key={name} value={name} />
              ))}
            </datalist>
            <p className="mt-2 max-w-prose text-xs leading-5 text-[var(--text-secondary)]">
              Leave blank to use the browser time zone here and UTC in the CLI. A named zone applies
              to both.
            </p>
          </div>
          <div>
            <label className="grid gap-1 text-xs font-medium">
              Hub URL
              <Input
                className="font-mono"
                aria-label="hub.server.url"
                value={config.hub?.server?.url ?? "http://127.0.0.1:7742"}
                onChange={(e) =>
                  update((c) => ({
                    ...c,
                    hub: { ...c.hub, server: { ...c.hub?.server, url: e.target.value } },
                  }))
                }
              />
            </label>
            <p className="mt-2 text-xs leading-5 text-[var(--text-secondary)]">
              Used when enrolling a remote machine.
            </p>
          </div>
        </div>
      </section>
      <section className="space-y-4">
        <div>
          <h2 className="text-base font-semibold">Local collection</h2>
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
          checked={config.hub?.local_collection}
          change={(local_collection) =>
            update((c) => ({ ...c, hub: { ...c.hub, local_collection } }))
          }
        />
      </section>
      <section className="space-y-3">
        <h2 className="text-base font-semibold">File watcher</h2>
        <div className="grid gap-4 md:grid-cols-3">
          {watcherFields.map(([key, label, fallback]) => (
            <NumberSetting
              key={key}
              field={key}
              label={label}
              value={watcher[key] ?? fallback}
              invalid={invalid}
              update={update}
            />
          ))}
        </div>
      </section>
    </div>
  );
}

export function LocalPrivacy({ config, update, invalid }: SettingsProps) {
  const { capture = {}, sync = {} } = config;
  const setCapture = (patch: CapturePolicy) =>
    update((c) => ({ ...c, capture: { ...c.capture, ...patch } }));
  return (
    <>
      <section className="space-y-4">
        <h2 className="text-base font-semibold">Local capture</h2>
        <p className="text-xs text-[var(--text-secondary)]">
          Captured and synced transcripts can contain secrets, including credentials in prompts and tool output.
        </p>
        <div className="grid items-center gap-4 md:grid-cols-2">
          <Toggle
            label="Capture local traces"
            checked={capture.traces}
            change={(traces) => setCapture({ traces })}
          />
          <NumberSetting
            field="trace_retention_days"
            label="Trace retention (days)"
            value={capture.trace_retention_days}
            invalid={invalid}
            update={update}
          />
          <p className="text-xs text-[var(--text-secondary)] md:col-span-2">
            Excluding a project stops transcript capture and all uploads for it. Local usage totals
            remain available. To stop collecting usage too, disable the integration or narrow its source folders.
          </p>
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
        </div>
      </section>
      <section className="space-y-3">
        <h2 className="text-base font-semibold">Agent sync</h2>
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
      </section>
    </>
  );
}
