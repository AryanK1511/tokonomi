import { useState, type FormEvent } from "react";
import type { ModelRates, RateCard, TokonomiConfig } from "@/api/hub/config";
import type { SettingsProps } from "@/components/settings/LocalSettings";
import { Button, Input, Modal, Panel } from "@/components/ui/primitives";
import { decimalAmount, exactInteger, parseAmount } from "@/lib/amounts";

const rates = {
  input_micro_per_mtok: "Input",
  output_micro_per_mtok: "Output",
  thinking_micro_per_mtok: "Thinking",
  cache_read_micro_per_mtok: "Cache read",
  cache_write_5m_micro_per_mtok: "Cache write · 5m",
  cache_write_1h_micro_per_mtok: "Cache write · 1h",
} satisfies Record<keyof ModelRates, string>;
const buckets = Object.keys(rates) as (keyof ModelRates)[];

function Rates({ name, value }: { name: string; value?: ModelRates | null }) {
  const prefix = name === "Standard" ? "standard-" : "above-200k-";
  const [invalid, setInvalid] = useState<Record<string, boolean>>({});
  return (
    <fieldset className="grid grid-cols-2 gap-3">
      <legend className="mb-2 font-medium">{name}</legend>
      {buckets.map((key) => (
        <div key={key} className="grid min-w-0 content-start gap-1">
          <label htmlFor={prefix + key}>
            {rates[key]}
            {name !== "Standard" && <span className="sr-only"> above 200k tokens</span>}
          </label>
          <Input
            id={prefix + key}
            name={name + key}
            required
            inputMode="decimal"
            className="font-mono"
            defaultValue={value ? decimalAmount(String(value[key]), 6) : ""}
            placeholder="USD per million"
            aria-invalid={invalid[key]}
            aria-describedby={invalid[key] ? prefix + key + "-error" : undefined}
            onChange={(e) => setInvalid({ ...invalid, [key]: parseAmount(e.target.value, 6) == null })}
          />
          {invalid[key] && (
            <p id={prefix + key + "-error"} className="text-[var(--status-err)]">
              Enter a non-negative rate with up to six decimal places.
            </p>
          )}
        </div>
      ))}
    </fieldset>
  );
}

function readRates(data: FormData, name: string) {
  const result = {} as ModelRates;
  for (const key of buckets) {
    const integer = parseAmount(String(data.get(name + key)), 6);
    if (integer === null) return null;
    result[key] = exactInteger(integer);
  }
  return result;
}

type Editor = { kind: "alias" | "price"; id?: string };

function RateEditor({
  config,
  editor,
  change,
  close,
}: {
  config: TokonomiConfig;
  editor: Editor;
  change: SettingsProps["update"];
  close: () => void;
}) {
  const { id, kind } = editor;
  const card = id ? config.pricing_overrides?.[id] : undefined;
  const [tiered, setTiered] = useState(!!card?.above_200k);
  const [error, setError] = useState("");
  const alias = kind === "alias";

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    const model = String(data.get("model")).trim();
    if (
      !model ||
      (!id &&
        Object.hasOwn(
          alias ? (config.model_aliases ?? {}) : (config.pricing_overrides ?? {}),
          model,
        ))
    ) {
      return setError("Use a unique, non-empty model ID.");
    }
    if (alias) {
      const target = String(data.get("target")).trim();
      const mappings = { ...config.model_aliases, [model]: target };
      if (!target || Object.values(mappings).some((name) => Object.hasOwn(mappings, name))) {
        return setError("Choose a model ID as the target. Aliases cannot point to other aliases.");
      }
      change((c) => ({ ...c, model_aliases: mappings }));
    } else {
      const base = readRates(data, "Standard");
      const above = tiered ? readRates(data, "Above 200k tokens") : null;
      if (!base || (tiered && !above)) {
        return setError(
          "Enter non-negative USD rates with up to six decimal places in every field.",
        );
      }
      const rate: RateCard = {
        base,
        above_200k: above,
        tier_mode: data.get("mode") === "marginal" ? "marginal" : "whole_request",
      };
      change((c) => ({ ...c, pricing_overrides: { ...c.pricing_overrides, [model]: rate } }));
    }
    close();
  }

  return (
    <Modal
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
      title={alias ? "Model alias" : "Price override"}
      description={
        alias
          ? "Use a different model's rates while keeping the original model name."
          : "Enter USD per million tokens in each bucket. Use 0 only for a known free rate."
      }
    >
      <form className="space-y-4 text-xs" onSubmit={submit}>
        <label htmlFor="recorded-model" className="grid gap-1">
          Recorded model ID
          <Input id="recorded-model" name="model" readOnly={!!id} defaultValue={id} required />
        </label>
        {alias ? (
          <label htmlFor="price-as-model" className="grid gap-1">
            Price as model ID
            <Input
              id="price-as-model"
              name="target"
              defaultValue={id ? config.model_aliases?.[id] : ""}
              required
            />
          </label>
        ) : (
          <>
            <Rates name="Standard" value={card?.base} />
            <label className="flex items-center gap-2">
              <input
                type="checkbox"
                checked={tiered}
                onChange={(e) => setTiered(e.target.checked)}
              />
              Use a second rate above 200k tokens
            </label>
            {tiered && (
              <>
                <Rates name="Above 200k tokens" value={card?.above_200k} />
                <label className="grid gap-1">
                  Apply higher rates to
                  <select
                    className="form-select"
                    name="mode"
                    defaultValue={card?.tier_mode ?? "whole_request"}
                  >
                    <option value="whole_request">Entire request</option>
                    <option value="marginal">Tokens above threshold</option>
                  </select>
                </label>
              </>
            )}
          </>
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
          <Button type="submit" variant="default">
            Apply to draft
          </Button>
        </div>
      </form>
    </Modal>
  );
}

export function ModelPricing(props: SettingsProps) {
  const [editor, setEditor] = useState<Editor & SettingsProps>();
  const { config, update } = editor ?? props;
  const entries: Editor[] = [
    ...Object.keys(config.model_aliases ?? {}).map((id) => ({ id, kind: "alias" as const })),
    ...Object.keys(config.pricing_overrides ?? {}).map((id) => ({ id, kind: "price" as const })),
  ];
  return (
    <Panel className="space-y-3 p-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-sm font-semibold">Model pricing</h2>
          <p className="mt-1 text-xs text-[var(--text-secondary)]">
            Aliases and overrides apply to API-equivalent estimates. Save settings to apply changes.
          </p>
        </div>
        <div className="flex gap-2">
          <Button onClick={() => setEditor({ ...props, kind: "alias" })}>Add alias</Button>
          <Button onClick={() => setEditor({ ...props, kind: "price" })}>Override rates</Button>
        </div>
      </div>
      {entries.map(({ id = "", kind }) => (
        <div key={kind + id} className="flex flex-wrap items-center gap-2 text-xs">
          <span className="min-w-0 flex-1 break-words font-mono">
            {id} · {kind === "alias" ? "Prices as " + config.model_aliases?.[id] : "Custom rates"}
          </span>
          <Button size="sm" onClick={() => setEditor({ ...props, id, kind })}>
            Edit
          </Button>
          <Button
            size="sm"
            variant="ghost"
            onClick={() =>
              update((c) => {
                if (kind === "alias") delete c.model_aliases?.[id];
                else delete c.pricing_overrides?.[id];
                return c;
              })
            }
          >
            Remove
          </Button>
        </div>
      ))}
      {editor && (
        <RateEditor
          config={config}
          editor={editor}
          change={update}
          close={() => setEditor(undefined)}
        />
      )}
    </Panel>
  );
}
