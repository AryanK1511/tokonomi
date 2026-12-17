import { LoadingRows } from "@/components/ui/Loading";
import { AccountSettings } from "@/components/settings/AccountSettings";
import { useAccountQuery } from "@/api/hub/auth";
import { Code2, Save, CircleUserRound } from "lucide-react";
import { useState } from "react";
import { Link, useSearchParams } from "react-router-dom";
import {
  ConfigConflictError,
  formatConfigJson,
  parseConfigJson,
  type TokonomiConfig,
  useConfigQuery,
  useSaveConfigMutation,
} from "@/api/hub/config";
import { ModelPricing } from "@/components/integrations/ModelPricing";
import { GeneralSettings, type InvalidNumbers } from "@/components/settings/LocalSettings";
import { PrivacySettings } from "@/components/settings/PrivacySettings";
import { Button, HubUnavailableBanner } from "@/components/ui/primitives";
import { cn } from "@/lib/utils";
import { IntegrationsPage } from "./IntegrationsPage";

const sections = [
  ["general", "General"],
  ["integrations", "Integrations"],
  ["pricing", "Pricing"],
  ["privacy", "Privacy & Storage"],
  ["account", "Account"],
] as const;

interface Draft {
  config: TokonomiConfig;
  etag: string;
  invalid?: InvalidNumbers;
}

export function SettingsPage() {
  const [params] = useSearchParams();
  const section = sections.find(([key]) => key === params.get("section"))?.[0] ?? "general";
  const query = useConfigQuery();
  const account = useAccountQuery();
  const [draft, setDraft] = useState<Draft | null>(null);
  const [raw, setRaw] = useState<string | null>(null);
  const [error, setError] = useState("");
  const mutation = useSaveConfigMutation({
    onSuccess: () => {
      setRaw(null);
      setDraft(null);
      setError("");
    },
  });
  if (!query.data || (query.isError && !draft)) {
    return query.isError ? (
      <HubUnavailableBanner error={query.error} onRetry={() => void query.refetch()} />
    ) : (
      <LoadingRows label="Loading settings" kind="settings" />
    );
  }
  const current = draft ?? query.data;
  const config = current.config;
  const conflict = mutation.error instanceof ConfigConflictError;
  const stale = draft && draft.etag !== query.data.etag;
  const invalid = draft?.invalid;
  const invalidWatcher = Object.keys(invalid ?? {}).some((key) => key !== "trace_retention_days");
  const invalidRetention = invalid?.trace_retention_days !== undefined;
  const invalidForm = invalidWatcher || invalidRetention;
  const blocked = !current.etag || !!query.data.error || mutation.isPending;
  const dirty =
    draft != null &&
    (draft.config !== query.data.config || (raw != null && raw !== query.data.raw_json));
  // Editors keep this callback with their opening config, so a refresh cannot advance their revision.
  function change(update: (c: TokonomiConfig) => TokonomiConfig, invalid = draft?.invalid) {
    setDraft({ config: update(structuredClone(config)), etag: current.etag, invalid });
    setError("");
    mutation.reset();
  }
  function discard() {
    setDraft(null);
    setRaw(null);
    setError("");
    mutation.reset();
  }
  function apply(action: "save" | "format" | "form") {
    try {
      const next = raw == null ? config : parseConfigJson(raw);
      setError("");
      if (action === "save") mutation.mutate({ nextConfig: next, etag: current.etag, raw });
      if (action === "format") setRaw(formatConfigJson(next));
      if (action === "form") {
        if (dirty) change(() => next);
        else setDraft(null);
        setRaw(null);
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : "Invalid configuration");
    }
  }

  return (
    <div className="settings mx-auto max-w-5xl space-y-6">
      <div className="settings-actions sticky top-0 z-10 -mt-3 flex flex-wrap items-center justify-between gap-3 bg-[var(--bg-canvas)] py-3">
        <h1 className="text-2xl font-semibold tracking-tight">Settings</h1>
        {section !== "account" && <div className="flex flex-wrap items-center gap-2">
          {mutation.isSuccess && !dirty && (
            <span role="status" className="text-xs text-[var(--status-ok)]">
              Saved
            </span>
          )}
          {dirty && (
            <Button variant="ghost" disabled={mutation.isPending} onClick={discard}>
              Discard changes
            </Button>
          )}
          {raw == null ? (
            <Button
              variant="ghost"
              disabled={invalidForm}
              onClick={() => {
                // Bind the editor to its original revision even if a refresh precedes the first keystroke.
                setDraft({ config, etag: current.etag });
                setRaw(formatConfigJson(config));
              }}
            >
              <Code2 size={15} />
              Raw JSON
            </Button>
          ) : (
            <Button onClick={() => apply("form")}>Back to settings</Button>
          )}
          <Button
            variant="default"
            onClick={() => apply("save")}
            busy={mutation.isPending}
            disabled={!dirty || blocked || invalidForm}
          >
            {!mutation.isPending && <Save size={14} />}
            {mutation.isPending ? "Saving" : "Save config.json"}
          </Button>
        </div>}
      </div>
      {raw == null && (
        <nav
          aria-label="Settings sections"
          className="settings-nav flex flex-wrap gap-x-5 border-b border-[var(--border-hairline)]"
        >
          {sections.map(([key, label]) => {
            const next = new URLSearchParams(params);
            next.set("section", key);
            return (
              <Link
                to={"?" + next.toString()}
                key={key}
                aria-label={label}
                title={label}
                aria-current={section === key ? "page" : undefined}
                className={cn(
                  "flex items-center gap-2 border-b-2 py-3 font-mono text-xs font-medium transition-colors hover:text-[var(--text-primary)]",
                  key === section
                    ? "border-[var(--accent)] text-[var(--text-primary)]"
                    : "border-transparent text-[var(--text-secondary)]",
                )}
              >
                {key === "account" ? <>
                  <CircleUserRound size={16} />
                  <span className="max-w-44 truncate">{account.data?.name ?? "Profile"}</span>
                </> : label}
              </Link>
            );
          })}
        </nav>
      )}
      {section === "account" ? <AccountSettings /> : <>
      {query.data.error && (
        <p role="alert" className="text-sm text-[var(--status-err)]">
          Using the last valid settings. Fix config.json on disk before saving. {query.data.error}
        </p>
      )}
      {!current.etag && (
        <p role="alert" className="text-sm">
          A local config.json is required to save settings.
        </p>
      )}
      {conflict || stale ? (
        <div role="alert" className="flex flex-wrap items-center gap-3 text-sm">
          <span>
            Settings changed on disk (409 Conflict). Your edits are still here. Reloading discards
            them.
          </span>
          <Button
            onClick={async () => {
              const latest = await query.refetch();
              if (latest.isSuccess) discard();
              else setError("Could not reload settings. Try again.");
            }}
          >
            Reload Remote
          </Button>
        </div>
      ) : (
        mutation.error && (
          <p role="alert" className="text-sm text-[var(--status-err)]">
            {mutation.error.message}
          </p>
        )
      )}
      {error && (
        <p role="alert" className="text-sm text-[var(--status-err)]">
          {error}
        </p>
      )}
      {invalidWatcher && section !== "general" && (
        <p role="alert" className="text-sm text-[var(--status-err)]">
          Check file watcher settings in General.
        </p>
      )}
      {invalidRetention && section !== "privacy" && (
        <p role="alert" className="text-sm text-[var(--status-err)]">
          Check trace retention in Privacy &amp; Storage.
        </p>
      )}
      <fieldset disabled={mutation.isPending} className="min-w-0 space-y-6">
        {raw != null ? (
          <div className="space-y-3">
            <div className="flex items-center justify-between gap-3">
              <label htmlFor="raw-config" className="font-mono text-sm">
                config.json
              </label>
              <Button onClick={() => apply("format")}>Format JSON</Button>
            </div>
            <textarea
              id="raw-config"
              aria-label="Raw config.json editor"
              value={raw}
              onChange={(event) => {
                setRaw(event.target.value);
                setError("");
                mutation.reset();
              }}
              spellCheck={false}
              className="min-h-[58vh] w-full rounded-lg border bg-[var(--bg-panel)] p-4 font-mono text-xs leading-6"
            />
          </div>
        ) : (
          <>
            {section === "general" && <GeneralSettings config={config} update={change} invalid={invalid} />}
            {section === "integrations" && <IntegrationsPage locked={dirty || blocked} />}
            {section === "pricing" && <ModelPricing config={config} update={change} />}
            {section === "privacy" && <PrivacySettings config={config} update={change} invalid={invalid} />}
          </>
        )}
      </fieldset>
      </>}
    </div>
  );
}
