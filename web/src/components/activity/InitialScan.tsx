import { useEffect, useState } from "react";
import { scanning, type ScanProgress } from "@/api/hub/initial-scan";
import { formatInteger } from "@/lib/format";

export function InitialScan({ scan }: { scan: ScanProgress }) {
  const active = scanning(scan);
  const [visible, setVisible] = useState(active);
  useEffect(() => {
    if (active) {
      setVisible(true);
    } else if (visible) {
      const timeout = window.setTimeout(() => setVisible(false), 5000);
      return () => window.clearTimeout(timeout);
    }
  }, [active, visible]);

  const { status, total_files: total, checked_files: checked, imported_events: events } = scan;
  if (status === "complete" && !visible && !scan.skipped_files) return null;
  const title = {
    discovering: "Finding local usage files…",
    scanning: checked === total ? "Finishing local scan…" : "Importing local usage",
    complete: "Local scan complete",
    failed: "Local scan stopped early",
  }[status];
  const percent = total > 0 ? Math.floor((checked * 100) / total) : undefined;

  return (
    <section className="initial-scan" aria-label="Initial local scan">
      <div>
        <strong role="status">{title}</strong>
        {status !== "discovering" && (
          <span>
            {formatInteger(checked)} of {formatInteger(total)} files checked ·{" "}
            {formatInteger(events)} new usage {events === 1 ? "event" : "events"} imported
          </span>
        )}
        {scan.skipped_files > 0 && (
          <span className="scan-warning">{formatInteger(scan.skipped_files)} skipped</span>
        )}
        {active && percent !== undefined && <b>{percent}%</b>}
      </div>
      {active && (
        <progress
          aria-label="Local files checked"
          max={total || 1}
          value={total ? checked : undefined}
        />
      )}
    </section>
  );
}
