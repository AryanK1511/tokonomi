import type { AttributionResponse, AttributionRow } from "@/api/hub/attribution";
import type { MachineSummary } from "@/api/hub/machines";
import { groupLabel } from "@/lib/format";

export type ProjectView = {
  names: Map<string, string>;
  search: string;
  grouped: boolean;
  expanded: Set<string>;
  selected?: string;
  select: (key?: string) => void;
  toggle: (folder: string) => void;
};

type Totals = Pick<AttributionRow, "total_tokens" | "cost_nanodollars" | "event_count" | "unpriced_events">;

type Folder = Totals & {
  children: Map<string, Folder>;
  direct: AttributionRow[];
  projects: number;
};

function folder(): Folder {
  return {
    children: new Map(), direct: [], projects: 0, total_tokens: 0n, cost_nanodollars: 0n,
    event_count: 0, unpriced_events: 0,
  };
}

export type Entry = {
  key: string;
  label: string;
  context?: string;
  depth: number;
  path?: string;
} & (
  | { kind: "project"; row: AttributionRow }
  | { kind: "folder"; row: Totals & { share_bps: number } }
);

export type Section = { key: string; label?: string; entries: Entry[] };

export function machineNames(machines: MachineSummary[]) {
  const counts = new Map<string, number>();
  for (const { hostname } of machines) counts.set(hostname, (counts.get(hostname) ?? 0) + 1);
  const names = new Map<string, string>();
  for (const { hostname, machine_id } of machines) {
    const duplicate = hostname && counts.get(hostname) !== 1;
    names.set(machine_id, duplicate ? hostname + " · " + machine_id : hostname || machine_id);
  }
  return names;
}

function subtotal(node: Folder, data: AttributionResponse) {
  const cost = data.total_cost_nanodollars > 0;
  const total = BigInt(cost ? data.total_cost_nanodollars : data.total_tokens);
  const amount = BigInt(cost ? node.cost_nanodollars : node.total_tokens);
  return { ...node, share_bps: total ? Number(amount * 10_000n / total) : 0 };
}

export function projectRows(
  data: AttributionResponse,
  { names, grouped, expanded, search }: Pick<ProjectView, "names" | "grouped" | "expanded" | "search">,
): Section[] {
  const machines = new Map<string, Folder>();
  const list: Entry[] = [];
  const repos: Entry[] = [];
  const other: Entry[] = [];
  const needle = search.trim().toLowerCase();
  for (const row of data.rows) {
    const local = /^local:([^:]+):(.+)$/.exec(row.key);
    const label = groupLabel("project", row.key, row.label);
    const machine = local && (names.get(local[1]) ?? local[1]);
    let context = row.key !== row.label ? row.key : undefined;
    if (local && names.has(local[1])) context = machine + " · " + local[2];
    if (grouped && !needle && !local && row.key.endsWith("/" + label)) {
      context = row.key.slice(0, -label.length - 1);
    }
    if (needle && ![label, row.key, machine].some((v) => v?.toLowerCase().includes(needle))) continue;
    if (!grouped || needle || !local) {
      const target = !grouped || needle ? list : row.key.includes("/") ? repos : other;
      target.push({ kind: "project", row, key: row.key, label, context, depth: 0 });
      continue;
    }
    const [, id, path] = local;
    let node = machines.get(id) ?? folder();
    machines.set(id, node);
    const parts = path.split(/[\\/]+/).filter(Boolean);
    if (path.startsWith("/")) parts.unshift("/");
    else if (path.startsWith("\\\\")) parts.unshift("\\\\");
    if (!parts.length) parts.push(path);
    for (const part of parts) {
      const child = node.children.get(part) ?? folder();
      node.children.set(part, child);
      child.projects++;
      child.total_tokens = BigInt(child.total_tokens) + BigInt(row.total_tokens);
      child.cost_nanodollars = BigInt(child.cost_nanodollars) + BigInt(row.cost_nanodollars);
      child.event_count += row.event_count;
      child.unpriced_events += row.unpriced_events;
      node = child;
    }
    node.direct.push(row);
  }

  if (!grouped || needle) return [{ key: "list", entries: list }];
  const sections: Section[] = [];
  for (const [machine, root] of machines) {
    const entries: Entry[] = [];
    function visit(parent: Folder, prefix: string, depth: number) {
      for (const [part, start] of parent.children) {
        let node = start;
        let label = part;
        const separator = /^(?:[A-Za-z]:|\\\\)/.test(prefix || part) ? "\\" : "/";
        // Paths with no choice or direct activity need only one disclosure.
        while (!node.direct.length && node.children.size === 1) {
          const [next, child] = [...node.children][0];
          label += (label.endsWith(separator) ? "" : separator) + next;
          node = child;
        }
        const path = prefix ? prefix + (prefix.endsWith(separator) ? "" : separator) + label : label;
        const context = depth >= 4 ? prefix : undefined;
        if (!node.children.size && node.direct.length === 1) {
          const row = node.direct[0];
          entries.push({ kind: "project", row, key: row.key, depth, label, path, context });
          continue;
        }
        const key = "local:" + machine + ":" + path;
        const title = label === "~" ? "Home" : label === "/" ? "Root" : label;
        entries.push({
          kind: "folder", key, label: title, path, depth, row: subtotal(node, data),
          context: [context, node.projects + " projects"].filter(Boolean).join(" · "),
        });
        if (!expanded.has(key)) continue;
        for (const row of node.direct) {
          const direct = row.key.slice(("local:" + machine + ":").length);
          entries.push({
            kind: "project", key: row.key, row, path: direct, depth: depth + 1,
            label: node.direct.length === 1 ? "This folder" : direct,
            context: depth >= 3 ? path : undefined,
          });
        }
        visit(node, path, depth + 1);
      }
    }
    visit(root, "", 0);
    const labels = new Set<string>();
    const repeated = new Set<string>();
    for (const { label } of entries) {
      if (labels.has(label)) repeated.add(label);
      labels.add(label);
    }
    for (const entry of entries) {
      if (repeated.has(entry.label)) entry.context = entry.path;
    }
    sections.push({ key: "machine:" + machine, label: names.get(machine) ?? machine, entries });
  }
  if (repos.length) sections.push({ key: "git", label: "Git repositories", entries: repos });
  if (other.length) sections.push({ key: "other", label: "Other", entries: other });
  return sections;
}
