import { useEffect, useState, type RefObject } from "react";
import { ChevronsDownUp, FolderTree, Search } from "lucide-react";
import { useMachinesQuery } from "@/api/hub/machines";
import { Breakdown } from "@/components/activity/Breakdown";
import { machineNames } from "@/components/activity/projectRows";
import { Button, Input } from "@/components/ui/primitives";
import { useActivity } from "@/lib/activity";

export type ProjectState = {
  expanded: Set<string>;
  search: string;
  list?: string;
  tree?: string;
};

export function ProjectsPage({ memory }: { memory?: RefObject<ProjectState | null> }) {
  const [view, setView] = useState<ProjectState>(() =>
    memory?.current ?? { expanded: new Set(), search: "" },
  );
  // Retain the open branch when returning from a session, only for this dashboard lifetime.
  useEffect(() => {
    if (memory) memory.current = view;
  }, [memory, view]);

  const { params, setParams } = useActivity();
  const machines = useMachinesQuery();
  const grouped = params.get("view") === "tree";
  const mode = grouped ? "tree" : "list";
  const searching = Boolean(view.search.trim());

  function toggle(folder: string) {
    const expanded = new Set(view.expanded);
    if (expanded.has(folder)) expanded.delete(folder);
    else expanded.add(folder);
    setView({ ...view, expanded });
  }

  function changeView() {
    const next = new URLSearchParams(params);
    if (grouped) next.delete("view");
    else next.set("view", "tree");
    setParams(next);
  }

  return (
    <>
      <div className="mb-4 flex flex-wrap items-center gap-2">
        <label className="relative min-w-36 flex-1 sm:max-w-72">
          <Search aria-hidden className="absolute left-3 top-1/2 size-4 -translate-y-1/2 text-[var(--text-secondary)]" />
          <Input type="search" aria-label="Find a project" placeholder="Find a project"
            className="h-11 pl-9 text-base sm:h-9 sm:text-[13px]" value={view.search}
            onChange={(e) => setView({ ...view, search: e.target.value })} />
        </label>
        <Button variant={grouped ? "secondary" : "ghost"} aria-pressed={grouped}
          onClick={changeView} className="h-11 shrink-0 sm:h-9">
          <FolderTree aria-hidden className={grouped ? "size-4 text-[var(--accent)]" : "size-4"} />
          <span>Group by folder</span>
        </Button>
        {grouped && !searching && view.expanded.size > 0 && (
          <Button variant="ghost" title="Collapse all" className="h-11 shrink-0 max-sm:w-11 max-sm:px-0 sm:h-9"
            onClick={() => setView({ ...view, expanded: new Set(), tree: undefined })}>
            <ChevronsDownUp aria-hidden className="size-4" /> <span className="max-sm:sr-only">Collapse all</span>
          </Button>
        )}
      </div>
      {searching && grouped && <p role="status" className="mb-2 text-xs text-[var(--text-secondary)]">
        Showing matching projects across folders
      </p>}
      <Breakdown group="project" projects={{
        names: machineNames(machines.data ?? []),
        search: view.search, grouped, expanded: view.expanded, toggle,
        selected: view[mode],
        select: (key) => setView({ ...view, [mode]: key }),
      }} />
    </>
  );
}
