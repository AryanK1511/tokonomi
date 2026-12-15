import { useState } from "react";
import { useMachinesQuery } from "@/api/hub/machines";
import { type DeleteTracesRequest, useDeleteTracesMutation } from "@/api/hub/traces";
import { Button, Input, Modal } from "@/components/ui/primitives";

export function DeleteTranscripts() {
  const [kind, setKind] = useState("age");
  const [value, setValue] = useState("");
  const [pending, setPending] = useState<{ label: string; request: DeleteTracesRequest } | null>(
    null,
  );
  const machines = useMachinesQuery();
  const deletion = useDeleteTracesMutation({
    onSuccess: () => {
      setPending(null);
      setValue("");
    },
  });
  const machine = machines.data?.find((item) => item.machine_id === value);
  const days = Number(value);
  const target =
    kind === "machine" && machine
      ? {
          label: "from " + machine.hostname + " (" + machine.machine_id + ")",
          request: { machine_id: machine.machine_id },
        }
      : kind === "project" && value.trim()
        ? {
            label: "for project " + value.trim() + " across all machines, including subagents",
            request: { project: value.trim() },
          }
        : kind === "age" && Number.isSafeInteger(days) && days > 0
          ? {
              label: "older than " + days + (days === 1 ? " day" : " days"),
              request: { older_than_days: days },
            }
          : null;
  return (
    <section className="space-y-4">
      <div>
        <h2 className="text-base font-semibold">Delete stored transcripts</h2>
        <p className="mt-1 text-sm text-[var(--text-secondary)]">
          Deletion removes captured conversations from this Hub and its search index. Usage and
          sessions are kept.
        </p>
      </div>
      <div className="flex flex-wrap items-end gap-3 text-xs font-medium">
        <label className="grid min-w-40 flex-1 gap-1">
          Delete transcripts by
          <select
            className="form-select"
            value={kind}
            onChange={(e) => {
              setKind(e.target.value);
              setValue("");
              deletion.reset();
            }}
          >
            <option value="age">Age</option>
            <option value="machine">Machine</option>
            <option value="project">Project</option>
          </select>
        </label>
        <label className="grid min-w-40 flex-1 gap-1">
          {kind === "machine" ? (
            <>
              Machine
              <select
                className="form-select"
                value={value}
                onChange={(e) => setValue(e.target.value)}
              >
                <option value="">Choose a machine</option>
                {machines.data?.map((item) => (
                  <option key={item.machine_id} value={item.machine_id}>
                    {item.hostname}
                  </option>
                ))}
              </select>
            </>
          ) : kind === "age" ? (
            <>
              Older than (days)
              <Input
                type="number"
                min="1"
                step="1"
                value={value}
                onChange={(e) => setValue(e.target.value)}
              />
            </>
          ) : (
            <>
              Project
              <Input
                value={value}
                onChange={(e) => setValue(e.target.value)}
                placeholder="github.com/org/project"
              />
            </>
          )}
        </label>
        <Button
          variant="danger"
          disabled={!target}
          onClick={() => {
            deletion.reset();
            setPending(target);
          }}
        >
          Review deletion
        </Button>
      </div>
      {kind === "machine" && machines.isError && (
        <p role="alert">
          Could not load machines. <Button onClick={() => void machines.refetch()}>Retry</Button>
        </p>
      )}
      {deletion.isSuccess && (
        <p role="status" className="text-sm">
          Deleted transcripts for {deletion.data.deleted_sessions} sessions. Usage and sessions were
          kept.
        </p>
      )}
      {pending && (
        <Modal
          open
          title="Delete transcripts?"
          description="Usage and sessions will be kept. This cannot be undone."
          onOpenChange={(open) => {
            if (!open && !deletion.isPending) setPending(null);
          }}
        >
          <p className="break-words text-sm">Delete stored transcripts {pending.label}?</p>
          {deletion.isError && (
            <p role="alert" className="mt-3 text-sm text-[var(--status-err)]">
              {deletion.error.message}
            </p>
          )}
          <div className="mt-5 flex justify-end gap-2">
            <Button disabled={deletion.isPending} onClick={() => setPending(null)}>
              Cancel
            </Button>
            <Button
              variant="danger"
              disabled={deletion.isPending}
              onClick={() => deletion.mutate(pending.request)}
            >
              {deletion.isPending ? "Deleting…" : "Delete transcripts"}
            </Button>
          </div>
        </Modal>
      )}
    </section>
  );
}
