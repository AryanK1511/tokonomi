import type { AttributionRow } from "@/api/hub/attribution";

type Folder = {
  children: Map<string, Folder>;
  direct: AttributionRow[];
  tokens: bigint;
};

function folder(): Folder {
  return { children: new Map(), direct: [], tokens: 0n };
}

type Entry =
  | { kind: "section"; label: string; key: string }
  | { kind: "folder"; label: string; key: string; depth: number; tokens: bigint }
  | { kind: "project"; label?: string; key: string; depth: number; row: AttributionRow };

export function projectRows(rows: AttributionRow[], collapsed: Set<string>): Entry[] {
  const machines = new Map<string, Folder>();
  const repos: AttributionRow[] = [];
  const other: AttributionRow[] = [];
  for (const row of rows) {
    const local = /^local:([^:]+):(.+)$/.exec(row.key);
    if (!local) {
      (row.key.includes("/") ? repos : other).push(row);
      continue;
    }
    const [, machine, path] = local;
    let node: Folder = machines.get(machine) ?? folder();
    machines.set(machine, node);
    const parts = path.split(/[\\/]+/).filter(Boolean);
    if (path.startsWith("/")) parts.unshift("/");
    else if (path.startsWith("\\\\")) parts.unshift("\\\\");
    for (const part of parts) {
      const child: Folder = node.children.get(part) ?? folder();
      node.children.set(part, child);
      child.tokens += BigInt(row.total_tokens);
      node = child;
    }
    node.direct.push(row);
  }

  const entries: Entry[] = [];
  function visit(root: Folder, parent: string, depth: number) {
    for (const [part, node] of root.children) {
      const key = parent + "/" + encodeURIComponent(part);
      if (!node.children.size && node.direct.length === 1) {
        const row = node.direct[0];
        entries.push({ kind: "project", key: row.key, label: part, row, depth });
        continue;
      }
      entries.push({ kind: "folder", key, label: part, depth, tokens: node.tokens });
      if (collapsed.has(key)) continue;
      for (const row of node.direct) {
        const label = node.direct.length === 1 ? "This folder" : row.key;
        entries.push({ kind: "project", key: row.key, label, row, depth: depth + 1 });
      }
      visit(node, key, depth + 1);
    }
  }
  for (const [machine, root] of machines) {
    entries.push({ kind: "section", label: "Local folders · " + machine, key: "machine:" + machine });
    visit(root, "folder:" + machine, 0);
  }
  for (const [label, projects] of [["Git repositories", repos], ["Other", other]] as const) {
    if (!projects.length) continue;
    entries.push({ kind: "section", key: label, label });
    for (const row of projects) entries.push({ kind: "project", key: row.key, row, depth: 0 });
  }
  return entries;
}
