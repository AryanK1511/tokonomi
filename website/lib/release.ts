import { repo } from "@/components/brand";

export const release = `${repo}/releases/latest`;
const base = `${repo.replace("github.com", "raw.githubusercontent.com")}/main`;

export const commands = {
  macOS: "brew install aryank1511/tap/tokonomi",
  Linux: `curl -fsSL ${base}/install.sh | sh`,
  Windows: `irm ${base}/install.ps1 | iex`,
};
