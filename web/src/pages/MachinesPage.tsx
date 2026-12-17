import { InlineLoading, LoadingRows } from "@/components/ui/Loading";
import { Copy, Plus } from "lucide-react";
import { useState } from "react";
import {
  useCreateJoinTokenMutation,
  useMachinesQuery,
  useRevokeMachineMutation,
  type CreateJoinTokenResponse,
  type MachineSummary,
} from "@/api/hub/machines";
import { useProgressQuery, type MachineProgress } from "@/api/hub/progress";
import { IntegrationIcon, useCatalog } from "@/components/integrations/Catalog";
import { Button, Modal, StatusPill } from "@/components/ui/primitives";
import { useActivity } from "@/lib/activity";
import { formatApiValue, formatInteger, formatRelativeTime } from "@/lib/format";
import { formatTimestamp } from "@/lib/time";
import "@/components/activity/activity-tables.css";

export function MachinesPage() {
  const { filters, zone } = useActivity();
  const { data: progress } = useProgressQuery();
  const { data, isError, refetch } = useMachinesQuery(filters);
  const [target, setTarget] = useState<MachineSummary>();
  const join = useCreateJoinTokenMutation();
  const { meta } = useCatalog();
  const host = data?.find((m) => m.machine_id === join.variables)?.hostname;
  return (
    <>
      <div className="mb-5 flex flex-wrap items-center justify-between gap-3">
        <p className="text-sm text-[var(--text-secondary)]">
          Activity follows your filters. Status and last contact are current.
        </p>
        <Button variant="default" className="max-sm:min-h-11" onClick={() => join.mutate(undefined)}>
          <Plus className="size-4" /> Add machine
        </Button>
      </div>
      {isError ? (
        <p role="alert" className="activity-state">
          Couldn’t load machines. <Button onClick={() => refetch()}>Retry</Button>
        </p>
      ) : !data ? (
        <LoadingRows label="Loading machines" kind="sessions" />
      ) : !data.length ? (
        <p role="status" className="activity-state">No machines enrolled.</p>
      ) : (
        <div className="activity-table">
          <table aria-label="Machines" className="activity-machines w-full text-left text-[13px]">
            <thead className="text-[var(--text-secondary)]">
              <tr className="[&>th]:px-3 [&>th]:py-2.5 [&>th]:font-medium">
                <th>Machine</th>
                <th>Sync status</th>
                <th>Last contact</th>
                <th className="text-right">Tokens</th>
                <th className="text-right">API-equivalent value</th>
                <th className="text-right">Access</th>
              </tr>
            </thead>
            <tbody>
              {data.map((m) => (
                <tr key={m.machine_id} className="border-y tabular-nums [&>td]:px-3 [&>td]:py-4">
                  <th scope="row" className="max-w-72 break-all px-3 py-4 font-mono font-medium">
                    <span>{m.hostname}</span>
                    <div className="text-xs font-normal text-[var(--text-secondary)]">
                      {m.machine_id}
                    </div>
                    <div className="mt-1 text-xs font-normal text-[var(--text-secondary)]">
                      {[m.os, m.arch, m.agent_version && "v" + m.agent_version]
                        .filter(Boolean)
                        .join(" · ")}
                    </div>
                  </th>
                  <td data-label="Sync status">
                    <StatusPill status={m.status} />
                    <div className="mt-1 text-xs text-[var(--text-secondary)]">
                      <ScanStatus machine={m} zone={zone} />
                      {!m.revoked_at && (
                        <ImportCounts
                          report={progress?.machines.find((p) => p.machine_id === m.machine_id)}
                          remote={!m.is_local}
                          zone={zone}
                        />
                      )}
                    </div>
                  </td>
                  <td data-label="Last contact" className="font-mono">
                    {m.last_seen_at ? (
                      <time dateTime={m.last_seen_at} title={formatTimestamp(m.last_seen_at, zone)}>
                        {formatRelativeTime(m.last_seen_at)}
                      </time>
                    ) : (
                      "Never"
                    )}
                  </td>
                  <td data-label="Tokens" className="text-right font-mono">
                    {formatInteger(m.total_tokens)}
                    <div className="text-xs text-[var(--text-secondary)]">
                      {formatInteger(m.event_count)} {m.event_count === 1 ? "event" : "events"}
                    </div>
                  </td>
                  <td data-label="API-equivalent value" className="max-w-52 text-right">
                    <span className="font-mono">
                      {formatApiValue(m.cost_nanodollars, m.unpriced_events, m.event_count)}
                    </span>
                    <div className="text-xs text-[var(--text-secondary)]">
                      <ul className="mt-1.5 flex flex-wrap justify-end gap-x-3 gap-y-1">
                        {m.active_tools.map((tool) => (
                          <li key={tool} className="flex items-center gap-1.5">
                            <IntegrationIcon id={tool} machine={m.machine_id} className="size-4" />
                            {meta(tool, m.machine_id).label}
                          </li>
                        ))}
                      </ul>
                      {m.unresolved_repairs?.map((tool) => (
                        <p key={tool} className="text-[var(--status-warn)]">
                          {meta(tool, m.machine_id).label} history repair pending
                        </p>
                      ))}
                    </div>
                  </td>
                  <td data-label="Access" className="text-right">
                    {m.is_local ? (
                      "Local"
                    ) : (
                      <div className="flex flex-wrap justify-end gap-1">
                        <Button size="sm" onClick={() => join.mutate(m.machine_id)}>
                          Re-enroll
                        </Button>
                        {m.status !== "revoked" && (
                          <Button size="sm" variant="ghost" onClick={() => setTarget(m)}>
                            Revoke
                          </Button>
                        )}
                      </div>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      <Modal
        open={!join.isIdle}
        onOpenChange={() => join.reset()}
        title={join.variables ? "Re-enroll " + (host ?? join.variables) : "Add machine"}
        description="Run the one-time command in a terminal on the machine you want to connect."
      >
        {join.isError ? (
          <p role="alert">
            Couldn’t create a join command.{" "}
            <Button onClick={() => join.mutate(join.variables)}>Retry</Button>
          </p>
        ) : join.data ? (
          <JoinCommand token={join.data} zone={zone} done={join.reset} />
        ) : (
          <InlineLoading label="Creating command" />
        )}
      </Modal>
      {target && <RevokeDialog machine={target} close={() => setTarget(undefined)} />}
    </>
  );
}

function SyncState({ report, stage }: { report: MachineProgress; stage: "usage_sync" | "trace_sync" }) {
  const states = Object.values(report.tools).map((tool) => tool[stage]);
  const label = stage === "usage_sync" ? "Usage" : "Trace";
  const failed = states.includes("error");
  const running = states.includes("running");
  if (!states.some(Boolean)) return null;
  const upload = label === "Usage" ? "Uploading usage" : "Uploading transcripts";
  const offline = report.status === "offline";
  const status = failed ? "error" : states.includes("idle") ? "idle" : "disabled";
  return (
    <div className={failed ? "text-[var(--status-warn)]" : undefined}>
      {offline && "Last reported · "}
      {running && (offline ? label + " sync running" : upload)}
      {running && failed && " · "}
      {(!running || failed) && `${label} sync ${status}`}
    </div>
  );
}

function ImportCounts({ report, remote, zone }: { report?: MachineProgress; remote: boolean; zone: string }) {
  if (!report?.updated_at_us) return null;
  const { usage, capture, status, updated_at_us } = report;
  const time = new Date(updated_at_us / 1000).toISOString();
  return (
    <div className="mt-1 space-y-0.5 tabular-nums">
      {usage.total > 0 && <div>Usage {formatInteger(usage.processed)} of {formatInteger(usage.total)}</div>}
      {capture.total > 0 && <div>Traces {formatInteger(capture.processed)} of {formatInteger(capture.total)}</div>}
      {remote && (
        <>
          <SyncState report={report} stage="usage_sync" />
          <SyncState report={report} stage="trace_sync" />
        </>
      )}
      {status === "offline" && (
        <time dateTime={time} title={formatTimestamp(time, zone)}>
          Last report {formatRelativeTime(time)}
        </time>
      )}
    </div>
  );
}

function ScanStatus({ machine, zone }: { machine: MachineSummary; zone: string }) {
  const { tools } = useCatalog();
  if (machine.revoked_at)
    return <span title={formatTimestamp(machine.revoked_at, zone)}>Access blocked</span>;
  const sources = tools.flatMap((tool) =>
    tool.machines
      .filter((m) => m.machine_id === machine.machine_id)
      .map((source) => ({ ...source, label: source.name ?? tool.name })),
  );
  if (!sources.length) return "No scan reported";
  const allowed = sources.filter((m) => m.allowed);
  if (!allowed.length) return "No tools allowed";
  const errors = allowed.filter((m) => m.status === "error");
  if (errors.length)
    return (
      <span title={errors.map((m) => m.label).join(", ")}>
        {errors.length} scan {errors.length === 1 ? "error" : "errors"}
      </span>
    );
  const last = Math.max(...allowed.map((m) => m.last_success_us ?? 0));
  if (!last) return "No successful scan";
  const iso = new Date(last / 1000).toISOString();
  return (
    <time dateTime={iso} title={formatTimestamp(iso, zone)}>
      Last scan {formatRelativeTime(iso)}
    </time>
  );
}

function JoinCommand({
  token,
  zone,
  done,
}: {
  token: CreateJoinTokenResponse;
  zone: string;
  done: () => void;
}) {
  const [copy, setCopy] = useState<"idle" | "success" | "failed">("idle");
  const destination = token.join_command.split(" ")[3];
  const loopback = ["127.0.0.1", "localhost", "[::1]"].includes(new URL(destination).hostname);
  const expires = new Date(token.expires_at_us / 1000).toISOString();

  async function copyCommand() {
    try {
      await navigator.clipboard.writeText(token.join_command);
      setCopy("success");
    } catch {
      setCopy("failed");
    }
  }

  return (
    <div className="space-y-4 text-sm">
      <p>
        Destination <code className="break-all">{destination}</code>
      </p>
      {loopback && (
        <p>
          This Hub uses a loopback address. For another machine, configure a reachable HTTPS address
          in <code>hub.server.url</code> and generate a new command.
        </p>
      )}
      <p>By default, eligible prior usage and original transcripts sync to this Hub. Transcripts can include credentials.</p>
      {token.machine_id && (
        <p>
          Enrollment replaces this machine’s secret and restores access. If it already has
          credentials, append <code>--force</code> to replace them.
        </p>
      )}
      <code
        data-testid="join-command-text"
        className="block select-all break-all rounded-md border bg-[var(--bg-canvas)] p-3 text-[13px]"
      >
        {token.join_command}
      </code>
      <p className="text-xs text-[var(--text-secondary)]">
        Keep this command private. It expires in 15 minutes, at{" "}
        <time dateTime={expires}>{formatTimestamp(expires, zone)}</time>.
      </p>
      <p>
        After enrollment, start <code>tokonomi agent run</code> or restart the agent service.
      </p>
      {copy === "failed" && (
        <p role="alert">Clipboard unavailable. Select and copy the command manually.</p>
      )}
      <div className="flex justify-end gap-2">
        <Button onClick={copyCommand}>
          <Copy className="size-3.5" /> {copy === "success" ? "Copied" : "Copy command"}
        </Button>
        <Button variant="default" onClick={done}>
          Done
        </Button>
      </div>
    </div>
  );
}

function RevokeDialog({ machine, close }: { machine: MachineSummary; close: () => void }) {
  const revoke = useRevokeMachineMutation({ onSuccess: close });
  return (
    <Modal
      open
      title={"Revoke access for " + machine.hostname + "?"}
      description="This blocks future sync with the current machine secret. Existing history stays on the Hub."
      onOpenChange={() => {
        if (!revoke.isPending) close();
      }}
    >
      <div className="space-y-4 text-sm">
        <code className="break-all">{machine.machine_id}</code>
        <p>Unused join tokens for this machine can still restore access until they expire.</p>
        {revoke.isError && <p role="alert">Revoke failed. Check the connection and try again.</p>}
        <div className="flex justify-end gap-2">
          <Button onClick={close} disabled={revoke.isPending}>
            Cancel
          </Button>
          <Button
            variant="danger"
            busy={revoke.isPending}
            onClick={() => revoke.mutate(machine.machine_id)}
          >
            {revoke.isPending ? "Revoking" : "Confirm revoke"}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
