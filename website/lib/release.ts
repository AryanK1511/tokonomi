import { repo } from "@/components/brand";

// Update the release link and pinned installers after the matching formula ships.
export const version = "0.1.0-rc.5";
export const release = `${repo}/releases/tag/v${version}`;
const candidate = version.includes("-rc.");
const base = `${repo.replace("github.com", "raw.githubusercontent.com")}/v${version}`;
const shell = `curl -fsSL ${base}/install.sh | sh -s -- --version ${version}`;
export const commands = {
  macOS: `brew install aryank1511/tap/${candidate ? "tokonomi-rc" : "tokonomi"}`,
  Linux: shell,
  Windows: `& ([scriptblock]::Create((irm ${base}/install.ps1))) -Version ${version}`,
};
