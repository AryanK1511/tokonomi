import { Breakdown, groupNames } from "@/components/activity/Breakdown";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/primitives";
import { useActivity } from "@/lib/activity";

export function AnalyticsPage() {
  const { params, setParams } = useActivity();
  const groups = Object.keys(groupNames) as (keyof typeof groupNames)[];
  const by = groups.find((group) => params.get("by") === group) ?? "project";

  function changeGroup(group: string) {
    const next = new URLSearchParams(params);
    next.set("by", group);
    setParams(next);
  }

  return (
    <Tabs value={by} onValueChange={changeGroup}>
      <TabsList aria-label="Group activity by" className="grouping-tabs max-w-full flex-wrap">
        {groups.map((group) => (
          <TabsTrigger key={group} value={group} className="min-h-8 px-3 max-sm:min-h-11">
            {groupNames[group]}
          </TabsTrigger>
        ))}
      </TabsList>
      {groups.map((group) => (
        <TabsContent key={group} value={group} className="mt-5">
          <Breakdown group={group} />
        </TabsContent>
      ))}
    </Tabs>
  );
}
