"use client";

import { createContext, useContext, useEffect, useRef, useState } from "react";
import { Check, Copy } from "lucide-react";
import { trackInstallCopy } from "@/lib/analytics";
import { commands, release, version } from "@/lib/release";

const requirements = {
  macOS: "Apple Silicon or Intel · Requires Homebrew",
  Linux: "x64 or ARM64 · Requires curl, Python 3 and OpenSSL",
  Windows: "Windows x64 · Run in PowerShell",
};
type Platform = keyof typeof commands;

const PlatformContext = createContext<{
  platform: Platform;
  choose: (platform: Platform) => void;
} | null>(null);

export function InstallerProvider({ children }: { children: React.ReactNode }) {
  const [platform, choose] = useState<Platform>("macOS");
  useEffect(() => {
    const ua = navigator.userAgent;
    if (/Windows NT/.test(ua)) choose("Windows");
    else if (/Linux/.test(ua) && !/Android/.test(ua)) choose("Linux");
  }, []);
  return (
    <PlatformContext.Provider value={{ platform, choose }}>{children}</PlatformContext.Provider>
  );
}

export function Install({ docs = false }: { docs?: boolean }) {
  const { platform, choose } = useContext(PlatformContext)!;
  return (
    <div className="install not-prose">
      <div className="platforms" role="group" aria-label="Operating system">
        {(Object.keys(commands) as Platform[]).map((name) => (
          <button
            key={name}
            type="button"
            title={requirements[name]}
            aria-pressed={platform === name}
            onClick={() => choose(name)}
          >
            <img src={`/marks/${name}.svg`} width={17} height={17} alt="" />
            {name}
          </button>
        ))}
      </div>
      <Command key={platform} platform={platform} />
      {docs && (
        <div className="requirements">
          {requirements[platform]} <a href={release}>v{version}</a>
        </div>
      )}
      <noscript>
        {(["Linux", "Windows"] as const).map((os) => (
          <details key={os}>
            <summary>{os}</summary>
            <code>{commands[os]}</code>
            {docs && <div className="requirements">{requirements[os]}</div>}
          </details>
        ))}
      </noscript>
    </div>
  );
}

function Command({ platform }: { platform: Platform }) {
  const command = commands[platform];
  const box = useRef<HTMLDivElement>(null);
  const [message, setMessage] = useState("");
  useEffect(() => {
    if (message !== "Copied") return;
    const timer = setTimeout(() => setMessage(""), 2000);
    return () => clearTimeout(timer);
  }, [message]);

  async function copy() {
    try {
      await navigator.clipboard.writeText(command);
    } catch {
      const code = box.current?.querySelector("code");
      if (!code) return;
      const range = document.createRange();
      range.selectNodeContents(code);
      const selection = window.getSelection();
      selection?.removeAllRanges();
      selection?.addRange(range);
      setMessage("Copy failed. Select the command and copy it manually.");
      return;
    }
    setMessage("Copied");
    trackInstallCopy(platform, version);
  }

  const copied = message === "Copied";
  return (
    <>
      <div className="command" ref={box} data-platform={platform}>
        <span className="prompt" aria-hidden>
          {platform === "Windows" ? "PS>" : "$"}
        </span>
        <code>
          {platform === "Windows"
            ? command
                .split(/(irm\b|^&)/)
                .map((part, i) => (i % 2 ? <span key={i}>{part}</span> : part))
            : command}
        </code>
        <button aria-label="Copy install command" type="button" onClick={copy}>
          {copied ? <Check size={16} /> : <Copy size={16} />} {copied ? "Copied" : "Copy"}
        </button>
      </div>
      <span role="status" className={copied ? "sr-only" : "copy-error"}>
        {message}
      </span>
    </>
  );
}
