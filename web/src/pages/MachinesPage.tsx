import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Check,
  Clock,
  Copy,
  KeyRound,
  Plus,
  RefreshCw,
  ShieldAlert,
  Terminal,
} from "lucide-react";
import { useState } from "react";
import { hubApi } from "@/api/client";
import type { CreateJoinTokenResponse, MachineSummary } from "@/api/types";
import {
  Button,
  HubUnavailableBanner,
  Modal,
  PageHeader,
  Panel,
  StatusPill,
  ToolBadge,
} from "@/components/ui/primitives";
import {
  formatInteger,
  formatRelativeTime,
  formatUsdFromNanodollars,
} from "@/lib/format";

export function MachinesPage({
  demoMode,
  onEnableDemo,
}: {
  demoMode: boolean;
  onEnableDemo: () => void;
}) {
  const queryClient = useQueryClient();
  const [joinModalOpen, setJoinModalOpen] = useState(false);
  const [joinResult, setJoinResult] = useState<CreateJoinTokenResponse | null>(null);
  const [rotateTarget, setRotateTarget] = useState<MachineSummary | null>(null);
  const [revokeTarget, setRevokeTarget] = useState<MachineSummary | null>(null);
  const [copiedField, setCopiedField] = useState<"command" | "token" | null>(null);

  const machinesQuery = useQuery({
    queryKey: ["machines", demoMode],
    queryFn: () => hubApi.getMachines(),
  });

  const createTokenMutation = useMutation({
    mutationFn: (machineId?: string) =>
      hubApi.createJoinToken(machineId ? { machine_id: machineId } : {}),
    onSuccess: (res) => {
      setJoinResult(res);
      setJoinModalOpen(true);
    },
  });

  const revokeMutation = useMutation({
    mutationFn: (machineId: string) => hubApi.revokeMachine(machineId),
    onSuccess: () => {
      setRevokeTarget(null);
      void queryClient.invalidateQueries({ queryKey: ["machines"] });
      void queryClient.invalidateQueries({ queryKey: ["overview"] });
    },
  });

  const handleCopy = (value: string, field: "command" | "token") => {
    if (typeof navigator !== "undefined" && navigator.clipboard) {
      void navigator.clipboard.writeText(value);
    }
    setCopiedField(field);
    window.setTimeout(() => setCopiedField(null), 1800);
  };

  if (machinesQuery.error) {
    return (
      <div>
        <PageHeader
          title="Machines"
          subtitle="Manage enrolled agents, mint 15-minute join tokens, rotate secrets, and revoke devices"
        />
        <HubUnavailableBanner
          error={machinesQuery.error as Error}
          onEnableDemo={onEnableDemo}
          onRetry={() => void machinesQuery.refetch()}
        />
      </div>
    );
  }

  const machines = machinesQuery.data ?? [];

  return (
    <div className="space-y-5">
      <PageHeader
        title="Machines"
        subtitle="Enrolled fleet status, one-time join commands, secret rotation, and revocation"
        actions={
          <Button
            variant="default"
            disabled={createTokenMutation.isPending}
            onClick={() => {
              setRotateTarget(null);
              createTokenMutation.mutate(undefined);
            }}
          >
            <Plus className="h-3.5 w-3.5" />
            Add Machine
          </Button>
        }
      />

      {machinesQuery.isLoading ? (
        <div className="grid grid-cols-1 gap-3 md:grid-cols-2 lg:grid-cols-3">
          {[0, 1, 2].map((i) => (
            <Panel key={i} className="h-48 animate-pulse p-4" />
          ))}
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-3.5 md:grid-cols-2 lg:grid-cols-3">
          {machines.map((machine) => (
            <Panel key={machine.machine_id} className="flex flex-col justify-between p-4">
              <div>
                <div className="flex items-start justify-between gap-2">
                  <div>
                    <h2 className="font-mono text-sm font-semibold text-[var(--text-primary)]">
                      {machine.hostname}
                    </h2>
                    <div className="mt-0.5 font-mono text-[11px] text-[var(--text-muted)]">
                      {machine.machine_id}
                    </div>
                  </div>
                  <StatusPill status={machine.status} />
                </div>

                <dl className="mt-3.5 grid grid-cols-2 gap-y-2 border-y border-[var(--border-hairline)] py-3 font-mono text-[11px] tabular-nums">
                  <div>
                    <dt className="text-[10px] text-[var(--text-muted)]">Platform</dt>
                    <dd className="text-[var(--text-primary)]">
                      {machine.os ?? "unknown"} · {machine.arch ?? "unknown"}
                    </dd>
                  </div>
                  <div>
                    <dt className="text-[10px] text-[var(--text-muted)]">Agent Version</dt>
                    <dd className="text-[var(--text-primary)]">
                      {machine.agent_version ? `v${machine.agent_version}` : "—"}
                    </dd>
                  </div>
                  <div>
                    <dt className="text-[10px] text-[var(--text-muted)]">Last Seen</dt>
                    <dd className="text-[var(--text-primary)]">
                      {formatRelativeTime(machine.last_seen_at)}
                    </dd>
                  </div>
                  <div>
                    <dt className="text-[10px] text-[var(--text-muted)]">30d Burn</dt>
                    <dd className="font-semibold text-[var(--text-primary)]">
                      {formatUsdFromNanodollars(machine.cost_nanodollars_30d)}
                    </dd>
                  </div>
                </dl>

                <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap gap-1">
                    {machine.active_tools.map((tool) => (
                      <ToolBadge key={tool} tool={tool} compact />
                    ))}
                  </div>
                  <span className="font-mono text-[10px] text-[var(--text-muted)] tabular-nums">
                    {formatInteger(machine.event_count_24h)} ev / 24h
                  </span>
                </div>
              </div>

              <div className="mt-4 flex items-center gap-2 border-t border-[var(--border-hairline)] pt-3">
                <Button
                  variant="secondary"
                  size="sm"
                  className="flex-1"
                  onClick={() => {
                    setRotateTarget(machine);
                    createTokenMutation.mutate(machine.machine_id);
                  }}
                >
                  <RefreshCw className="h-3 w-3" />
                  Rotate Secret
                </Button>
                <Button
                  variant="danger"
                  size="sm"
                  disabled={machine.status === "revoked"}
                  onClick={() => setRevokeTarget(machine)}
                >
                  <ShieldAlert className="h-3 w-3" />
                  {machine.status === "revoked" ? "Revoked" : "Revoke"}
                </Button>
              </div>
            </Panel>
          ))}
        </div>
      )}

      <Modal
        open={joinModalOpen}
        onOpenChange={setJoinModalOpen}
        title={
          rotateTarget
            ? `Rotate Secret · ${rotateTarget.hostname}`
            : "Add Machine to Tokonomi Hub"
        }
        description={
          rotateTarget
            ? "Run this one-time command on the target machine to issue a fresh machine secret and re-enable sync."
            : "Run this one-time command on your machine to enroll it with the Hub. The join token expires in 15 minutes."
        }
      >
        {joinResult && (
          <div className="space-y-4 text-xs">
            <div className="flex items-center justify-between rounded-md border border-amber-500/25 bg-amber-500/8 px-3 py-2 text-[11px] text-amber-300">
              <span className="inline-flex items-center gap-1.5">
                <Clock className="h-3.5 w-3.5" />
                One-time token · expires in 15 minutes
              </span>
              <span className="font-mono text-[10px] opacity-80">
                {new Date(Math.floor(joinResult.expires_at_us / 1000)).toLocaleTimeString()}
              </span>
            </div>

            <div>
              <label className="mb-1.5 flex items-center gap-1.5 text-[11px] font-medium text-[var(--text-secondary)]">
                <Terminal className="h-3.5 w-3.5" />
                Copy-paste join command
              </label>
              <div className="flex items-center gap-2 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-canvas)] p-2.5">
                <code
                  className="flex-1 overflow-x-auto font-mono text-xs text-[var(--text-primary)]"
                  data-testid="join-command-text"
                >
                  {joinResult.join_command}
                </code>
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => handleCopy(joinResult.join_command, "command")}
                >
                  {copiedField === "command" ? (
                    <>
                      <Check className="h-3 w-3 text-emerald-400" />
                      Copied
                    </>
                  ) : (
                    <>
                      <Copy className="h-3 w-3" />
                      Copy
                    </>
                  )}
                </Button>
              </div>
            </div>

            <div>
              <label className="mb-1.5 flex items-center gap-1.5 text-[11px] font-medium text-[var(--text-secondary)]">
                <KeyRound className="h-3.5 w-3.5" />
                Raw Join Token
              </label>
              <div className="flex items-center justify-between gap-2 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-elevated)] px-3 py-2 font-mono text-[11px]">
                <span className="truncate">{joinResult.join_token}</span>
                <button
                  type="button"
                  onClick={() => handleCopy(joinResult.join_token, "token")}
                  className="shrink-0 text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer"
                >
                  {copiedField === "token" ? "Copied" : "Copy token"}
                </button>
              </div>
            </div>

            <div className="flex justify-end">
              <Button variant="default" onClick={() => setJoinModalOpen(false)}>
                Done
              </Button>
            </div>
          </div>
        )}
      </Modal>

      <Modal
        open={Boolean(revokeTarget)}
        onOpenChange={(open) => {
          if (!open) setRevokeTarget(null);
        }}
        title={`Revoke ${revokeTarget?.hostname ?? "Machine"}?`}
        description="The machine's bearer secret will immediately return 401 Unauthorized on all agent endpoints."
      >
        {revokeTarget && (
          <div className="space-y-4 text-xs">
            <div className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-elevated)] p-3 text-[var(--text-secondary)]">
              Historical usage events and sessions from{" "}
              <code className="font-mono text-[var(--text-primary)]">
                {revokeTarget.hostname}
              </code>{" "}
              remain intact. You can re-authorize it anytime with{" "}
              <strong>Rotate Secret</strong>.
            </div>
            <div className="flex justify-end gap-2">
              <Button variant="secondary" onClick={() => setRevokeTarget(null)}>
                Cancel
              </Button>
              <Button
                variant="danger"
                disabled={revokeMutation.isPending}
                onClick={() => revokeMutation.mutate(revokeTarget.machine_id)}
              >
                {revokeMutation.isPending ? "Revoking…" : "Confirm Revoke"}
              </Button>
            </div>
          </div>
        )}
      </Modal>
    </div>
  );
}
