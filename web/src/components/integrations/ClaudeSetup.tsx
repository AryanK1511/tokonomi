import { useState } from "react";
import { useEnableClaudeMutation, usePlanUsageQuery } from "@/api/hub/plan-usage";
import "@/components/activity/plan-usage.css";

export function ClaudeSetup() {
  const { data } = usePlanUsageQuery();
  const enable = useEnableClaudeMutation();
  const [message, setMessage] = useState("");
  const command = "tokonomi integrations claude enable-usage";
  return (
    <details className="caption plan-setup">
      <summary>Set up Claude Code plan tracking</summary>
      <p>For a one-time reading, run <code>tokonomi integrations claude refresh</code>.
        Use the same Claude subscription in the CLI and Desktop. Each refresh sends a short
        Haiku request and uses a small amount of your plan. Passive tracking is optional.</p>
      <h4 className="mt-3">Passive tracking</h4>
      {data?.claude_setup === "available" && (
        <div className="my-2">
          <p>Add the Tokonomi status line to this Hub user's Claude Code settings.
            This requires tokonomi on your PATH.</p>
          <button type="button" className="underline" disabled={enable.isPending}
            onClick={() => enable.mutate()}>Enable on this Hub</button>
          {enable.isError && <p role="alert">Could not enable tracking. Check local settings.</p>}
        </div>
      )}
      {data?.claude_setup === "configured" && <p>Configured on this Hub. Readings update after eligible responses.</p>}
      {data?.claude_setup === "existing" && <p>Existing status line detected. It will be left untouched.</p>}
      {data?.claude_setup === "disabled" && <p>Local collection or Claude hooks are disabled.</p>}
      {data?.claude_setup === "unavailable" && <p>Check your Claude settings file before enabling tracking.</p>}
      <p>For terminal setup, run this on the computer where you use Claude Code in a terminal.
        This command keeps existing status lines in place.</p>
      <p><code>{command}</code>{" "}
        <button type="button" className="underline" onClick={async () => {
          try {
            await navigator.clipboard.writeText(command);
            setMessage("Copied");
          } catch {
            setMessage("Select and copy the command above.");
          }
        }}>Copy command</button>{" "}<span role="status">{message}</span>
      </p>
      <p>Already have a status line? Keep it and pass a copy of its JSON input to
        <code> tokonomi claude-statusline</code>. See <code>tokonomi integrations claude --help</code> for options.</p>
      <p>After an eligible response, check Subscriptions for a reading. Desktop Chat and Cowork do not run this command.
        To remove it, run <code>tokonomi integrations claude disable-usage</code>.</p>
    </details>
  );
}
