import { FolderTree, List } from "lucide-react";
import { Breakdown } from "@/components/activity/Breakdown";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/primitives";
import { useActivity } from "@/lib/activity";

export function ProjectsPage() {
  const { params, setParams } = useActivity();
  const view = params.get("view") === "tree" ? "tree" : "list";

  function changeView(value: string) {
    const next = new URLSearchParams(params);
    if (value === "tree") next.set("view", value);
    else next.delete("view");
    setParams(next);
  }

  return (
    <Tabs value={view} onValueChange={changeView}>
      <TabsList aria-label="Project view">
        <TabsTrigger value="list" className="gap-2 px-3 max-sm:min-h-11">
          <List aria-hidden className="size-4" /> List
        </TabsTrigger>
        <TabsTrigger value="tree" className="gap-2 px-3 max-sm:min-h-11">
          <FolderTree aria-hidden className="size-4" /> Folder tree
        </TabsTrigger>
      </TabsList>
      <TabsContent value="list" className="mt-5">
        <Breakdown group="project" />
      </TabsContent>
      <TabsContent value="tree" className="mt-5">
        <p className="mb-3 text-sm text-[var(--text-secondary)]">
          Folder totals include subfolders. Git repositories combine activity across checkouts.
        </p>
        <Breakdown group="project" tree />
      </TabsContent>
    </Tabs>
  );
}
