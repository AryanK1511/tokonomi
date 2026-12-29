import { LoadingRows } from "@/components/ui/Loading";
import { useState, type FormEvent } from "react";
import {
  useIntegrationQuery,
  useSaveIntegrationMutation,
  type CustomManifest,
  type IntegrationSettings,
} from "@/api/hub/integrations";
import { Button, Input, Modal, Switch } from "@/components/ui/primitives";
import { IntegrationIcon, safeIcon, useCatalog } from "./Catalog";
import { saveError } from "./errors";

const required = [
  "timestamp",
  "session_id",
  "response_id",
  "model",
  "input_tokens",
  "output_tokens",
];
const optional = [
  "project",
  "provider",
  "thinking_tokens",
  "cache_read_tokens",
  "cache_write_5m_tokens",
  "cache_write_1h_tokens",
];

function blankManifest(): CustomManifest {
  return {
    id: "",
    name: "",
    color: "#4F7BE7",
    fields: Object.fromEntries(required.map((field) => [field, "/" + field])),
  };
}

interface Props {
  id?: string;
  revision: string | null;
  close: () => void;
  saved: (message: string) => void;
}

export function SourceEditor(props: Props) {
  const { meta } = useCatalog();
  const settings = useIntegrationQuery(props.id ?? "");
  return (
    <Modal
      open
      onOpenChange={(open) => {
        if (!open) props.close();
      }}
      title={props.id ? "Configure " + meta(props.id).label : "Add custom JSONL tool"}
      description="These settings apply to the local machine. The Agent picks them up on its next scan."
    >
      {props.id && !settings.data ? (
        settings.isError ? (
          <div role="alert" className="flex items-center gap-2 text-sm">
            Could not load the source settings.
            <Button onClick={() => void settings.refetch()}>Retry</Button>
          </div>
        ) : (
          <LoadingRows label="Loading settings" kind="settings" count={3} />
        )
      ) : (
        <SourceForm {...props} initial={settings.data} />
      )}
    </Modal>
  );
}

function SourceForm({
  id,
  revision,
  initial,
  close,
  saved,
}: Props & { initial?: IntegrationSettings }) {
  const { byId } = useCatalog();
  // Hold the revision from the same snapshot as the draft, even after an SSE update.
  const [base] = useState(() => ({
    revision: initial?.revision ?? revision,
    manifest: initial?.manifest_revision,
  }));
  const [enabled, setEnabled] = useState(initial?.enabled ?? true);
  const [directories, setDirectories] = useState(
    (initial?.dirs ?? initial?.default_dirs ?? []).join("\n"),
  );
  const [defaults, setDefaults] = useState(initial?.dirs == null);
  const [manifest, setManifest] = useState<CustomManifest | null>(
    initial ? initial.manifest : blankManifest(),
  );
  const [error, setError] = useState("");
  const [reading, setReading] = useState(false);
  const mutation = useSaveIntegrationMutation({
    onSuccess: (_, change) =>
      saved((manifest?.name ?? byId.get(change.id)?.name ?? change.id) + " saved"),
    onError: (err) => setError(saveError(err)),
  });

  function readIcon(file?: File) {
    if (!manifest || !file) return;
    if (file.type !== "image/png" || file.size > 65536) {
      setError("Choose a static PNG up to 64 KiB.");
      return;
    }
    setReading(true);
    const reader = new FileReader();
    reader.onload = () => {
      const icon = safeIcon(String(reader.result));
      if (!icon) return setError("Choose a valid PNG.");
      setManifest((current) => current && { ...current, icon });
      setError("");
    };
    reader.onerror = () => setError("Unable to read the image.");
    reader.onloadend = () => setReading(false);
    reader.readAsDataURL(file);
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    if (!base.revision) return setError("A local config file is required to save sources.");
    const tool = id ?? manifest?.id ?? "";
    const existing = byId.get(tool);
    if (!id && (existing?.built_in || existing?.editable))
      return setError("This ID is already in use on this machine.");
    const dirs =
      !manifest && defaults
        ? null
        : directories
            .split("\n")
            .map((s) => s.trim())
            .filter(Boolean);
    if (dirs && enabled && !dirs.length)
      return setError("Enter a source directory or disable this source.");
    if (
      dirs?.some((s) => !s.startsWith("/") || !s.replaceAll("/", "") || s.split("/").includes(".."))
    ) {
      return setError("Use absolute directories without parent traversal.");
    }
    if (manifest && (!manifest.name.trim() || /[\\/]/.test(manifest.name)))
      return setError("Enter a display name without path separators.");
    setError("");
    mutation.mutate({
      id: tool,
      revision: base.revision,
      settings: {
        enabled,
        dirs,
        manifest_revision: base.manifest,
        create_only: !id,
        manifest: manifest && {
          ...manifest,
          name: manifest.name.trim(),
          fields: Object.fromEntries(Object.entries(manifest.fields).filter(([, v]) => v !== "")),
        },
      },
    });
  }

  return (
    <form onSubmit={submit} className="space-y-4 text-xs">
      <label className="flex items-center justify-between gap-2 font-medium">
        Enabled on this machine
        <Switch
          checked={enabled}
          onCheckedChange={setEnabled}
          aria-label="Enabled on this machine"
        />
      </label>
      {manifest && (
        <>
          <div className="grid gap-3 sm:grid-cols-2">
            <label className="grid min-w-0 gap-1">
              Tool ID
              <Input
                required
                readOnly={!!id}
                maxLength={64}
                pattern="[a-z][a-z0-9_]{0,63}"
                title="Lowercase letters, digits and underscores, starting with a letter"
                className="font-mono"
                placeholder="my_tool"
                value={manifest.id}
                onChange={(e) => setManifest({ ...manifest, id: e.target.value })}
              />
            </label>
            <label className="grid min-w-0 gap-1">
              Display name
              <Input
                required
                maxLength={64}
                value={manifest.name}
                placeholder="My tool"
                onChange={(e) => setManifest({ ...manifest, name: e.target.value })}
              />
            </label>
          </div>
          {!id &&
            byId.has(manifest.id) &&
            !byId.get(manifest.id)?.built_in &&
            !byId.get(manifest.id)?.editable && (
              <p className="text-[var(--text-secondary)]">
                This ID already has fleet or historical data. Use it only for the same tool. Enter
                your mappings and paths locally.
              </p>
            )}
          <div className="flex flex-wrap items-end gap-3">
            <label className="grid gap-1">
              Color
              <Input
                type="color"
                className="w-14 cursor-pointer p-1"
                value={manifest.color}
                onChange={(e) => setManifest({ ...manifest, color: e.target.value })}
              />
            </label>
            <label className="grid min-w-0 flex-1 gap-1">
              Logo · PNG up to 64 KiB
              <input
                type="file"
                accept="image/png"
                className="h-8 w-full min-w-0 text-[11px] file:mr-2 file:h-8 file:cursor-pointer file:rounded-md file:bg-[var(--bg-elevated)] file:px-2"
                onChange={(e) => readIcon(e.target.files?.[0])}
              />
            </label>
            <IntegrationIcon
              id={manifest.id}
              className="size-8"
              name={manifest.name || manifest.id || "Tool"}
              color={manifest.color}
              src={
                manifest.icon && !manifest.icon.startsWith("data:")
                  ? undefined
                  : (manifest.icon ?? null)
              }
            />
            {manifest.icon && (
              <Button
                type="button"
                variant="ghost"
                onClick={() => setManifest({ ...manifest, icon: undefined })}
              >
                Remove logo
              </Button>
            )}
          </div>
        </>
      )}
      {!manifest && (
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            checked={defaults}
            onChange={(e) => setDefaults(e.target.checked)}
          />
          Use registered source locations
        </label>
      )}
      {(manifest || !defaults) && (
        <label className="grid gap-1">
          Source directories
          <textarea
            className="rounded-md border bg-[var(--bg-canvas)] px-2.5 py-2 font-mono text-xs"
            rows={2}
            placeholder="/absolute/path/to/logs"
            value={directories}
            onChange={(e) => setDirectories(e.target.value)}
          />
          <span className="text-[11px] text-[var(--text-secondary)]">
            One absolute directory per line. Paths stay on this machine.
          </span>
        </label>
      )}
      {manifest && (
        <fieldset className="space-y-2">
          <legend className="font-semibold">JSONL field mappings</legend>
          <p className="leading-relaxed text-[var(--text-secondary)]">
            Use JSON Pointers such as /usage/input. Map an RFC 3339 timestamp and separate token
            counts. Use stable IDs. Never map message content or secrets. Changing mappings rescans
            history.
          </p>
          {[required, optional].map((fields, index) => (
            <details key={index} open={!index}>
              <summary className="cursor-pointer py-1 font-medium">
                {index ? "Optional" : "Required"} fields
              </summary>
              <div className="grid grid-cols-1 gap-2 pt-1 sm:grid-cols-2">
                {fields.map((field) => (
                  <label className="grid min-w-0 gap-1 font-mono text-[11px]" key={field}>
                    {field}
                    <Input
                      className="font-mono"
                      required={!index}
                      maxLength={512}
                      pattern="/.*"
                      placeholder={"/" + field}
                      value={manifest.fields[field] ?? ""}
                      onChange={(e) =>
                        setManifest({
                          ...manifest,
                          fields: { ...manifest.fields, [field]: e.target.value },
                        })
                      }
                    />
                  </label>
                ))}
              </div>
            </details>
          ))}
          <p className="text-[11px] text-[var(--text-secondary)]">
            To reuse this tool elsewhere, copy its integrations/{manifest.id || "tool_id"}/ folder
            next to config.json and choose directories on the other machine.
          </p>
        </fieldset>
      )}
      {!enabled && (
        <p className="text-[var(--text-secondary)]">
          Disabling collection keeps previous usage and sessions.
        </p>
      )}
      {error && (
        <p role="alert" className="text-[var(--status-err)]">
          {error}
        </p>
      )}
      <div className="flex justify-end gap-2">
        <Button type="button" onClick={close}>
          Cancel
        </Button>
        <Button variant="default" type="submit" disabled={reading} busy={mutation.isPending}>
          {id ? "Save source" : "Create tool"}
        </Button>
      </div>
    </form>
  );
}
