import type { UsageReport } from "@/api/hub/billing";
import { Input } from "@/components/ui/primitives";
import { exactInteger } from "@/lib/amounts";

export type ReportDraft = Omit<UsageReport, "account" | "tokens"> & {
  tokens: string;
  localResponseId: string | null;
};

async function digest(id: string) {
  const bytes = new TextEncoder().encode(id);
  const hash = await crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(hash), (b) => b.toString(16).padStart(2, "0")).join("");
}

// Construct the wire fields explicitly so a local response ID never enters the query cache.
export async function reportEntry(r: ReportDraft, account: string): Promise<UsageReport> {
  return {
    account,
    provider: r.provider.trim(),
    month: r.month,
    definition: r.definition,
    tokens: exactInteger(r.tokens),
    response_hash: r.localResponseId == null ? r.response_hash : await digest(r.localResponseId),
  };
}

export function ReportMatch({
  report,
  patch,
}: {
  report: ReportDraft;
  patch: (change: Partial<ReportDraft>) => void;
}) {
  const method =
    report.localResponseId != null ? "local" : report.response_hash != null ? "hash" : "aggregate";
  return (
    <div className="col-span-full grid grid-cols-1 gap-2 text-[11px] text-[var(--text-secondary)]">
      <label className="grid grid-cols-1 gap-1">
        Report scope
        <select
          className="form-select"
          value={method}
          onChange={(event) => {
            const next = event.target.value;
            patch({
              localResponseId: next === "local" ? "" : null,
              response_hash: next === "hash" ? "" : null,
            });
          }}
        >
          <option value="aggregate">Monthly total</option>
          {globalThis.crypto?.subtle && (
            <option value="local">One response · hash ID locally</option>
          )}
          <option value="hash">One response · SHA-256 digest</option>
        </select>
      </label>
      {method === "local" && (
        <>
          <label className="grid grid-cols-1 gap-1">
            Provider response ID
            <Input
              autoComplete="off"
              spellCheck={false}
              required
              pattern=".*\S.*"
              value={report.localResponseId ?? ""}
              onChange={(e) => patch({ localResponseId: e.target.value })}
            />
          </label>
          <p>Only the SHA-256 digest leaves this browser. Use the exact ID from the provider.</p>
        </>
      )}
      {method === "hash" && (
        <label className="grid grid-cols-1 gap-1">
          SHA-256 of response ID
          <Input
            required
            pattern="[a-f0-9]{64}"
            title="64 lowercase hexadecimal characters"
            autoComplete="off"
            value={report.response_hash ?? ""}
            onChange={(e) => patch({ response_hash: e.target.value })}
          />
        </label>
      )}
    </div>
  );
}
