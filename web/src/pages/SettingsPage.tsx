import {
  AlertTriangle,
  Check,
  Code2,
  FileWarning,
  Plus,
  RefreshCw,
  Save,
  SlidersHorizontal,
  Trash2,
} from "lucide-react";
import { useEffect, useState } from "react";
import {
  ConfigConflictError,
  formatConfigJson,
  parseConfigJson,
  type HubConfigResponse,
  type HubSettings,
  type HubSubscription,
  type TokonomiConfig,
  useConfigQuery,
  useSaveConfigMutation,
} from "@/api/hub/config";
import { useCatalog } from "@/components/integrations/Catalog";
import { ToolAllowlist } from "@/components/integrations/ToolAllowlist";
import { ModelPricing } from "@/components/integrations/ModelPricing";
import { Link } from "react-router-dom";
import {
  Button,
  HubUnavailableBanner,
  Input,
  PageHeader,
  Panel,
  Switch,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  ToolBadge,
} from "@/components/ui/primitives";
import { plansForProvider } from "@/lib/plans";

function StringListEditor({
  label,
  placeholder,
  values,
  onChange,
}: {
  label: string;
  placeholder: string;
  values: string[];
  onChange: (next: string[]) => void;
}) {
  const [draft, setDraft] = useState("");

  const addValue = () => {
    const trimmed = draft.trim();
    if (!trimmed || values.includes(trimmed)) return;
    onChange([...values, trimmed]);
    setDraft("");
  };

  return (
    <div className="space-y-2">
      <div className="text-xs font-medium text-[var(--text-primary)]">{label}</div>
      <div className="flex gap-2">
        <Input
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              addValue();
            }
          }}
          placeholder={placeholder}
          className="font-mono"
        />
        <Button type="button" variant="secondary" onClick={addValue}>
          <Plus className="h-3.5 w-3.5" />
          Add
        </Button>
      </div>
      {values.length > 0 && (
        <div className="flex flex-wrap gap-1.5">
          {values.map((item) => (
            <span
              key={item}
              className="inline-flex items-center gap-1.5 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-2 py-1 font-mono text-[11px]"
            >
              <span>{item}</span>
              <button
                type="button"
                aria-label={`Remove ${item}`}
                onClick={() => onChange(values.filter((v) => v !== item))}
                className="text-[var(--text-muted)] hover:text-rose-400 cursor-pointer"
              >
                ×
              </button>
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

function getProviderSubscription(
  subscriptions: HubSubscription[],
  provider: string,
): HubSubscription {
  return (
    subscriptions.find((s) => s.provider === provider) ?? {
      provider,
      plan: "free",
    }
  );
}

function upsertProviderSubscription(
  subscriptions: HubSubscription[],
  provider: string,
  patch: Partial<Pick<HubSubscription, "plan" | "custom_monthly_usd">>,
): HubSubscription[] {
  const existingIdx = subscriptions.findIndex((s) => s.provider === provider);
  const base = existingIdx >= 0 ? { ...subscriptions[existingIdx] } : { provider, plan: "free" };
  const updated: HubSubscription = {
    provider,
    plan: patch.plan ?? base.plan,
  };
  const customUsd =
    "custom_monthly_usd" in patch ? patch.custom_monthly_usd : base.custom_monthly_usd;
  if (customUsd != null) {
    updated.custom_monthly_usd = customUsd;
  }
  const next = [...subscriptions];
  if (existingIdx >= 0) {
    next[existingIdx] = updated;
  } else {
    next.push(updated);
  }
  return next;
}

function editableConfig(raw: TokonomiConfig): TokonomiConfig {
  const config = structuredClone(raw);
  const logging = config.hub?.logging;
  return {
    ...config,
    subscriptions: config.subscriptions ?? [],
    hub: {
      ...config.hub,
      server: config.hub?.server ?? { url: "http://127.0.0.1:7742" },
      machines: config.hub?.machines ?? {},
      logging: {
        ...logging,
        traces: logging?.traces ?? true,
        exclude_projects: logging?.exclude_projects ?? [],
        exclude_trace_projects: logging?.exclude_trace_projects ?? [],
        redaction: {
          enabled: logging?.redaction?.enabled ?? true,
          extra_patterns: logging?.redaction?.extra_patterns ?? [],
        },
      },
    },
  };
}

export function SettingsPage() {
  const catalog = useCatalog();
  const defaultTools = catalog.tools.filter((t) => t.built_in).map((t) => t.id);
  const [activeTab, setActiveTab] = useState("structured");
  const [draft, setDraft] = useState<TokonomiConfig | null>(null);
  const [rawText, setRawText] = useState("");
  const [rawError, setRawError] = useState<string | null>(null);
  const [loadedEtag, setLoadedEtag] = useState<string>("");
  const [isDirty, setIsDirty] = useState(false);
  const [savedBanner, setSavedBanner] = useState(false);
  const [conflict, setConflict] = useState<{
    message: string;
    latest: HubConfigResponse | null;
  } | null>(null);
  const [newOverrideMachineId, setNewOverrideMachineId] = useState("");

  const configQuery = useConfigQuery();

  useEffect(() => {
    const remote = configQuery.data;
    if (!remote) return;
    if (!isDirty) {
      setDraft(editableConfig(remote.config));
      setRawText(remote.raw_json);
      setLoadedEtag(remote.etag);
      setRawError(null);
    }
  }, [configQuery.data, isDirty]);

  const saveMutation = useSaveConfigMutation({
    onSuccess: (res) => {
      setDraft(editableConfig(res.config));
      setRawText(res.raw_json);
      setLoadedEtag(res.etag);
      setIsDirty(false);
      setConflict(null);
      setRawError(null);
      setSavedBanner(true);
      window.setTimeout(() => setSavedBanner(false), 2500);
    },
    onError: (err) => {
      if (err instanceof ConfigConflictError) {
        setConflict({ message: err.message, latest: err.latest });
      }
    },
  });

  const updateDraft = (updater: (current: TokonomiConfig) => TokonomiConfig) => {
    setDraft((prev) => {
      if (!prev) return prev;
      const next = updater(structuredClone(prev));
      setRawText(formatConfigJson(next));
      setRawError(null);
      setIsDirty(true);
      return next;
    });
  };

  const updateHub = (updater: (hub: HubSettings) => HubSettings) =>
    updateDraft((c) => ({ ...c, hub: updater(c.hub) }));

  const handleRawChange = (value: string) => {
    setRawText(value);
    setIsDirty(true);
    try {
      const parsed = parseConfigJson(value);
      setDraft(editableConfig(parsed));
      setRawError(null);
    } catch (e) {
      setRawError((e as Error).message);
    }
  };

  const handleSave = async (overrideEtag?: string) => {
    const targetEtag = overrideEtag ?? loadedEtag;
    if (activeTab === "raw") {
      try {
        const parsed = parseConfigJson(rawText);
        setRawError(null);
        saveMutation.mutate({
          nextConfig: parsed,
          etag: targetEtag,
        });
      } catch (e) {
        setRawError((e as Error).message);
      }
      return;
    }
    if (!draft) return;
    saveMutation.mutate({
      nextConfig: draft,
      etag: targetEtag,
    });
  };

  const handleOverwriteRemote = async () => {
    const etag = conflict?.latest?.etag ?? (await configQuery.refetch()).data?.etag;
    if (!etag) return;
    await handleSave(etag);
  };

  const handleReloadRemote = async () => {
    setConflict(null);
    setIsDirty(false);
    const refreshed = await configQuery.refetch();
    if (refreshed.data) {
      setDraft(editableConfig(refreshed.data.config));
      setRawText(refreshed.data.raw_json);
      setLoadedEtag(refreshed.data.etag);
      setRawError(null);
    }
  };

  if (configQuery.error) {
    return (
      <div>
        <PageHeader
          title="Settings"
          subtitle="Live-synced config.json editor with ETag optimistic locking"
        />
        <HubUnavailableBanner
          error={configQuery.error as Error}
          onRetry={() => void configQuery.refetch()}
        />
      </div>
    );
  }

  const remote = configQuery.data;

  return (
    <div className="space-y-5">
      <PageHeader
        title="Settings"
        subtitle={
          remote
            ? `Live-synced config.json · ETag ${loadedEtag.replaceAll('"', "").slice(0, 12)}`
            : "Live-synced config.json editor with ETag optimistic locking"
        }
        actions={
          <div className="flex flex-wrap items-center gap-2">
            {isDirty && (
              <span className="rounded-full border border-amber-500/30 bg-amber-500/10 px-2.5 py-1 text-[11px] font-medium text-amber-300">
                Unsaved changes
              </span>
            )}
            {savedBanner && (
              <span className="inline-flex items-center gap-1 rounded-full border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-1 text-[11px] font-medium text-emerald-300">
                <Check className="h-3 w-3" />
                Saved
              </span>
            )}
            <Button variant="secondary" size="sm" onClick={() => void handleReloadRemote()}>
              <RefreshCw className="h-3.5 w-3.5" />
              Reload
            </Button>
            <Button
              variant="default"
              size="sm"
              disabled={saveMutation.isPending || Boolean(rawError) || !draft}
              onClick={() => void handleSave()}
            >
              <Save className="h-3.5 w-3.5" />
              {saveMutation.isPending ? "Saving…" : "Save config.json"}
            </Button>
          </div>
        }
      />

      {saveMutation.error && !(saveMutation.error instanceof ConfigConflictError) && (
        <p
          role="alert"
          className="break-words rounded-lg border border-rose-500/35 bg-rose-500/10 p-3 text-xs text-[var(--status-err)]"
        >
          Could not save settings. {saveMutation.error.message}
        </p>
      )}

      {remote?.error && (
        <div
          role="alert"
          data-testid="broken-json-banner"
          className="flex flex-wrap items-start justify-between gap-3 rounded-lg border border-rose-500/35 bg-rose-500/10 p-4 text-xs"
        >
          <div className="flex items-start gap-2.5">
            <FileWarning className="mt-0.5 h-4 w-4 shrink-0 text-rose-400" />
            <div>
              <div className="font-semibold text-rose-300">
                External config.json contains invalid JSON
              </div>
              <p className="mt-1 font-mono text-[11px] text-rose-200/90">{remote.error}</p>
              <p className="mt-1 text-[11px] text-[var(--text-secondary)]">
                Tokonomi preserved the broken file on disk without overwriting it. Inspect and fix
                it in the Raw JSON tab or repair it locally and reload.
              </p>
            </div>
          </div>
          <Button variant="secondary" size="sm" onClick={() => setActiveTab("raw")}>
            Inspect Raw JSON
          </Button>
        </div>
      )}

      {conflict && (
        <div
          role="alert"
          data-testid="config-conflict-banner"
          className="flex flex-wrap items-start justify-between gap-3 rounded-lg border border-amber-500/40 bg-amber-500/10 p-4 text-xs"
        >
          <div className="flex items-start gap-2.5">
            <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0 text-amber-400" />
            <div>
              <div className="font-semibold text-amber-300">
                409 Conflict — config.json changed externally
              </div>
              <p className="mt-1 text-[11px] text-[var(--text-secondary)]">
                Your local edits were kept intact. Remote ETag is now{" "}
                <code className="break-all font-mono text-[var(--text-primary)]">
                  {conflict.latest?.etag ?? "updated"}
                </code>{" "}
                (loaded <code className="break-all font-mono">{loadedEtag}</code>). Choose whether
                to reload remote values or force-save your current draft.
              </p>
            </div>
          </div>
          <div className="flex items-center gap-2">
            <Button variant="secondary" size="sm" onClick={() => void handleReloadRemote()}>
              Reload Remote
            </Button>
            <Button variant="danger" size="sm" onClick={() => void handleOverwriteRemote()}>
              Overwrite Remote
            </Button>
          </div>
        </div>
      )}

      {!draft ? (
        <Panel className="p-8 text-center text-xs text-[var(--text-muted)]">
          Loading config.json…
        </Panel>
      ) : (
        <Tabs value={activeTab} onValueChange={setActiveTab} className="space-y-4">
          <TabsList>
            <TabsTrigger value="structured" className="inline-flex items-center gap-1.5">
              <SlidersHorizontal className="h-3.5 w-3.5" />
              Structured Editor
            </TabsTrigger>
            <TabsTrigger value="raw" className="inline-flex items-center gap-1.5">
              <Code2 className="h-3.5 w-3.5" />
              Raw JSON
            </TabsTrigger>
          </TabsList>

          <TabsContent value="structured" className="space-y-4">
            <Panel className="p-4">
              <h2 className="text-sm font-semibold">Hub Server</h2>
              <p className="mt-0.5 text-xs text-[var(--text-secondary)]">
                Canonical Hub URL embedded into generated 15-minute join commands.
              </p>
              <div className="mt-3 max-w-xl">
                <label
                  htmlFor="server-url"
                  className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
                >
                  hub.server.url
                </label>
                <Input
                  id="server-url"
                  value={draft.hub.server.url}
                  onChange={(e) =>
                    updateHub((c) => ({
                      ...c,
                      server: { url: e.target.value },
                    }))
                  }
                  className="font-mono"
                  placeholder="https://hub.tokonomi.ts.net"
                />
              </div>
            </Panel>

            <Panel className="p-4">
              <h2 className="text-sm font-semibold">Subscriptions & Plan Catalog</h2>
              <p className="mt-0.5 text-xs text-[var(--text-secondary)]">
                Select your flat-rate plans or set a custom monthly USD override for exact ROI math.
              </p>

              <Link
                className="mt-2 inline-block text-xs font-medium underline underline-offset-4"
                to="/integrations?tab=accounts"
              >
                Manage billing accounts and historical prices
              </Link>
              <div className="mt-3.5 grid grid-cols-1 gap-3 lg:grid-cols-3">
                {catalog.tools.map(({ id: tool, subscription_provider: provider }) => {
                  if (!provider) return null;
                  const sub = getProviderSubscription(draft.subscriptions, provider);
                  const plans = plansForProvider(catalog.plans, provider);
                  return (
                    <div
                      key={tool}
                      className="space-y-3 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-3.5"
                    >
                      <div className="flex items-center justify-between">
                        <ToolBadge tool={tool} />
                        <span className="text-[11px] text-[var(--text-muted)]">
                          {catalog.byId.get(provider)?.name ?? provider}
                        </span>
                      </div>

                      <div>
                        <label
                          htmlFor={`plan-${tool}`}
                          className="mb-1 block text-[11px] text-[var(--text-secondary)]"
                        >
                          Plan Tier
                        </label>
                        <select
                          id={`plan-${tool}`}
                          value={sub.plan}
                          onChange={(e) =>
                            updateDraft((c) => ({
                              ...c,
                              subscriptions: upsertProviderSubscription(c.subscriptions, provider, {
                                plan: e.target.value,
                              }),
                            }))
                          }
                          className="h-8 w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-panel)] px-2 text-xs text-[var(--text-primary)]"
                        >
                          {plans.map((p) => (
                            <option key={p.id} value={p.id}>
                              {p.name}
                              {p.monthlyUsd ? ` ($${p.monthlyUsd}/mo)` : ""}
                            </option>
                          ))}
                        </select>
                      </div>

                      <div>
                        <label
                          htmlFor={`custom-usd-${tool}`}
                          className="mb-1 block text-[11px] text-[var(--text-secondary)]"
                        >
                          Custom USD / month override (optional)
                        </label>
                        <Input
                          id={`custom-usd-${tool}`}
                          type="number"
                          min={0}
                          step="any"
                          value={sub.custom_monthly_usd ?? ""}
                          onChange={(e) => {
                            const val = e.target.value.trim();
                            updateDraft((c) => ({
                              ...c,
                              subscriptions: upsertProviderSubscription(c.subscriptions, provider, {
                                custom_monthly_usd: val === "" ? undefined : val,
                              }),
                            }));
                          }}
                          placeholder="Use plan default"
                          className="font-mono tabular-nums"
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
            </Panel>

            <ModelPricing config={draft} onChange={updateDraft} />

            <Panel className="space-y-4 p-4">
              <div>
                <h2 className="text-sm font-semibold">Logging, Traces & Redaction</h2>
                <p className="mt-0.5 text-xs text-[var(--text-secondary)]">
                  Control default trace archival, enabled coding tools, project exclusions, and
                  secret redaction rules.
                </p>
              </div>

              <div className="flex items-center justify-between rounded-md border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-3.5 py-2.5">
                <div>
                  <div className="text-xs font-medium">Archive Trace Transcripts</div>
                  <div className="text-[11px] text-[var(--text-muted)]">
                    Default on. Disabling keeps token usage and ROI tracking active without storing
                    prompts or tool outputs.
                  </div>
                </div>
                <Switch
                  aria-label="Archive trace transcripts"
                  checked={draft.hub.logging.traces}
                  onCheckedChange={(checked) =>
                    updateHub((c) => ({
                      ...c,
                      logging: { ...c.logging, traces: checked },
                    }))
                  }
                />
              </div>

              <ToolAllowlist
                value={draft.hub.logging.tools}
                inherited={defaultTools}
                onChange={(tools) =>
                  updateHub((c) => ({
                    ...c,
                    logging: { ...c.logging, tools },
                  }))
                }
              />

              <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
                <StringListEditor
                  label="exclude_projects (skip usage & traces)"
                  placeholder="/path/to/private-repo"
                  values={draft.hub.logging.exclude_projects}
                  onChange={(next) =>
                    updateHub((c) => ({
                      ...c,
                      logging: { ...c.logging, exclude_projects: next },
                    }))
                  }
                />
                <StringListEditor
                  label="exclude_trace_projects (usage only, no traces)"
                  placeholder="/path/to/sensitive-repo"
                  values={draft.hub.logging.exclude_trace_projects}
                  onChange={(next) =>
                    updateHub((c) => ({
                      ...c,
                      logging: { ...c.logging, exclude_trace_projects: next },
                    }))
                  }
                />
              </div>

              <div className="space-y-3 border-t border-[var(--border-hairline)] pt-4">
                <div className="flex items-center justify-between">
                  <div>
                    <div className="text-xs font-medium">Secret Redaction</div>
                    <div className="text-[11px] text-[var(--text-muted)]">
                      Always redacts built-in Tokonomi tokens plus any custom regex patterns below.
                    </div>
                  </div>
                  <Switch
                    aria-label="Enable redaction"
                    checked={draft.hub.logging.redaction.enabled}
                    onCheckedChange={(checked) =>
                      updateHub((c) => ({
                        ...c,
                        logging: {
                          ...c.logging,
                          redaction: { ...c.logging.redaction, enabled: checked },
                        },
                      }))
                    }
                  />
                </div>

                <StringListEditor
                  label="redaction.extra_patterns (Regex)"
                  placeholder="AKIA[0-9A-Z]{16}"
                  values={draft.hub.logging.redaction.extra_patterns}
                  onChange={(next) =>
                    updateHub((c) => ({
                      ...c,
                      logging: {
                        ...c.logging,
                        redaction: {
                          ...c.logging.redaction,
                          extra_patterns: next,
                        },
                      },
                    }))
                  }
                />
              </div>
            </Panel>

            <Panel className="space-y-3 p-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <h2 className="text-sm font-semibold">Per-Machine Overrides</h2>
                  <p className="text-xs text-[var(--text-secondary)]">
                    Override trace logging or project exclusions for specific machine IDs.
                  </p>
                </div>
                <div className="flex items-center gap-2">
                  <Input
                    value={newOverrideMachineId}
                    onChange={(e) => setNewOverrideMachineId(e.target.value)}
                    placeholder="m_machine_id"
                    className="w-40 font-mono"
                  />
                  <Button
                    variant="secondary"
                    size="sm"
                    onClick={() => {
                      const id = newOverrideMachineId.trim();
                      if (!id || draft.hub.machines[id]) return;
                      updateHub((c) => ({
                        ...c,
                        machines: {
                          ...c.machines,
                          [id]: {
                            hostname: id,
                            logging: { traces: false, exclude_trace_projects: [] },
                          },
                        },
                      }));
                      setNewOverrideMachineId("");
                    }}
                  >
                    <Plus className="h-3.5 w-3.5" />
                    Add Override
                  </Button>
                </div>
              </div>

              {Object.keys(draft.hub.machines).length === 0 ? (
                <div className="rounded-md border border-dashed border-[var(--border-hairline)] p-4 text-center text-xs text-[var(--text-muted)]">
                  No per-machine overrides configured. All machines inherit global logging settings.
                </div>
              ) : (
                <div className="space-y-2">
                  {Object.entries(draft.hub.machines).map(([machineId, entry]) => (
                    <div
                      key={machineId}
                      className="flex flex-wrap items-center justify-between gap-3 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-3.5 py-2.5 text-xs"
                    >
                      <div>
                        <div className="font-mono font-medium">{machineId}</div>
                        {entry.hostname && entry.hostname !== machineId && (
                          <div className="font-mono text-[10px] text-[var(--text-muted)]">
                            {entry.hostname}
                          </div>
                        )}
                      </div>
                      <div className="flex items-center gap-4">
                        <label className="flex items-center gap-2 text-[11px] text-[var(--text-secondary)]">
                          <span>Traces enabled</span>
                          <Switch
                            aria-label={`Traces for ${machineId}`}
                            checked={entry.logging?.traces ?? draft.hub.logging.traces}
                            onCheckedChange={(checked) =>
                              updateHub((c) => ({
                                ...c,
                                machines: {
                                  ...c.machines,
                                  [machineId]: {
                                    ...c.machines[machineId],
                                    logging: {
                                      ...c.machines[machineId]?.logging,
                                      traces: checked,
                                    },
                                  },
                                },
                              }))
                            }
                          />
                        </label>
                        <button
                          type="button"
                          aria-label={`Remove override ${machineId}`}
                          onClick={() =>
                            updateHub((c) => {
                              const next = { ...c.machines };
                              delete next[machineId];
                              return { ...c, machines: next };
                            })
                          }
                          className="text-[var(--text-muted)] hover:text-rose-400 cursor-pointer"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </div>
                      <ToolAllowlist
                        machine={machineId}
                        inherited={draft.hub.logging.tools ?? defaultTools}
                        value={entry.logging?.tools}
                        onChange={(tools) =>
                          updateHub((c) => ({
                            ...c,
                            machines: {
                              ...c.machines,
                              [machineId]: {
                                ...c.machines[machineId],
                                logging: { ...c.machines[machineId].logging, tools },
                              },
                            },
                          }))
                        }
                      />
                    </div>
                  ))}
                </div>
              )}
            </Panel>
          </TabsContent>

          <TabsContent value="raw">
            <Panel className="space-y-3 p-4">
              <div className="flex items-center justify-between">
                <div>
                  <h2 className="text-sm font-semibold">Raw config.json</h2>
                  <p className="text-xs text-[var(--text-secondary)]">
                    Direct JSON editing with live validation and ETag optimistic locking.
                  </p>
                </div>
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => {
                    try {
                      const formatted = formatConfigJson(parseConfigJson(rawText));
                      setRawText(formatted);
                      setRawError(null);
                    } catch (e) {
                      setRawError((e as Error).message);
                    }
                  }}
                >
                  Format JSON
                </Button>
              </div>

              {rawError && (
                <div className="rounded-md border border-rose-500/35 bg-rose-500/10 px-3 py-2 font-mono text-[11px] text-rose-300">
                  Syntax error: {rawError}
                </div>
              )}

              <textarea
                aria-label="Raw config.json editor"
                value={rawText}
                onChange={(e) => handleRawChange(e.target.value)}
                spellCheck={false}
                rows={24}
                className="w-full rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-3.5 font-mono text-xs leading-relaxed text-[var(--text-primary)] focus:border-[var(--border-strong)] focus:outline-none"
              />
            </Panel>
          </TabsContent>
        </Tabs>
      )}
    </div>
  );
}
