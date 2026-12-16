"use client";

import { useState } from "react";
import { Check, Copy } from "lucide-react";
import { trackInstallCopy } from "./analytics";
import { repo } from "./brand";

const version = "0.1.0-rc.1";
const base = `${repo.replace("github.com", "raw.githubusercontent.com")}/v${version}`;
const commands = {
  "macOS / Linux": `curl -fsSL ${base}/install.sh | sh -s -- --version ${version}`,
  Windows: `& ([scriptblock]::Create((irm ${base}/install.ps1))) -Version ${version}`,
};

export function Install() {
  const [platform, setPlatform] = useState<keyof typeof commands>("macOS / Linux");
  const [message, setMessage] = useState("");
  const command = commands[platform];

  async function copy() {
    try {
      await navigator.clipboard.writeText(command);
    } catch {
      setMessage("Select the command and copy it manually.");
      return;
    }
    setMessage("Copied");
    setTimeout(() => setMessage(""), 2000);
    trackInstallCopy(platform, version);
  }

  return (
    <div className="install not-prose">
      <div className="platforms">
        {(Object.keys(commands) as (keyof typeof commands)[]).map((name) => (
          <button key={name} aria-pressed={platform === name}
            onClick={() => { setPlatform(name); setMessage(""); }}>
            {name}
          </button>
        ))}
        <a href={`${repo}/releases/tag/v${version}`}>v{version}</a>
      </div>
      <div className="command">
        <span aria-hidden>{platform === "Windows" ? "PS>" : "$"}</span>
        <code>{command}</code>
        <button onClick={copy} aria-label="Copy install command">
          {message === "Copied" ? <Check size={17} /> : <Copy size={17} />}
        </button>
      </div>
      <span role="status" className={message === "Copied" ? "sr-only" : ""}>{message}</span>
    </div>
  );
}
