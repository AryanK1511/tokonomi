"use client";

import { useEffect, useState } from "react";
import { Check, Copy } from "lucide-react";
import { trackInstallCopy } from "@/lib/analytics";
import { repo } from "./brand";

// Update the release link and pinned installers after the matching formula ships.
const version = "0.1.0-rc.5";
const candidate = version.includes("-rc.");
const base = `${repo.replace("github.com", "raw.githubusercontent.com")}/v${version}`;
const shell = `curl -fsSL ${base}/install.sh | sh -s -- --version ${version}`;
const commands = {
  macOS: `brew install aryank1511/tap/${candidate ? "tokonomi-rc" : "tokonomi"}`,
  Linux: shell,
  Windows: `& ([scriptblock]::Create((irm ${base}/install.ps1))) -Version ${version}`,
};
const requirements = {
  macOS: "Apple Silicon or Intel · Requires Homebrew",
  Linux: "x64 or ARM64 · Requires curl, Python 3 and OpenSSL",
  Windows: "Windows x64 · Run in PowerShell",
};
type Platform = keyof typeof commands;

export function Install() {
  const [platform, setPlatform] = useState<Platform>("macOS");
  const [message, setMessage] = useState("");
  const command = commands[platform];

  useEffect(() => {
    const ua = navigator.userAgent;
    if (/Windows NT/.test(ua)) setPlatform("Windows");
    else if (/Linux/.test(ua) && !/Android/.test(ua)) setPlatform("Linux");
  }, []);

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
      <div className="platforms" role="group" aria-label="Operating system">
        {(Object.keys(commands) as Platform[]).map((name) => (
          <button key={name} aria-pressed={platform === name}
            onClick={() => { setPlatform(name); setMessage(""); }}>
            {name}
          </button>
        ))}
        <a href={`${repo}/releases/tag/v${version}`}>
          {candidate && <span>Release candidate · </span>}v{version}
        </a>
      </div>
      <div className="command">
        <span aria-hidden>{platform === "Windows" ? "PS>" : "$"}</span>
        <code>{command}</code>
        <button onClick={copy} aria-label="Copy install command">
          {message === "Copied" ? <Check size={17} /> : <Copy size={17} />}
        </button>
      </div>
      <div className="requirements">{requirements[platform]}</div>
      <span role="status" className={message === "Copied" ? "sr-only" : ""}>{message}</span>
    </div>
  );
}
