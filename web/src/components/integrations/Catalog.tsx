import { createContext, useContext, useMemo, useState, type ReactNode } from "react";
import {
  useIntegrationsQuery,
  type Integration,
  type IntegrationsResponse,
} from "@/api/hub/integrations";
import { cn } from "@/lib/utils";

const fallbackColor = "#64748B";
const validColor = /^#[a-f0-9]{6}$/i;

export function safeIcon(src?: string | null) {
  return src &&
    src.length <= 87_406 &&
    /^data:image\/png;base64,iVBORw0KGgo[A-Za-z0-9+/]+=*$/.test(src)
    ? src
    : null;
}

export function catalogFrom(data?: IntegrationsResponse) {
  const integrations = data?.integrations ?? [];
  const byId = new Map(integrations.map((item) => [item.id, item]));
  return {
    integrations,
    tools: integrations.filter((item) => item.capabilities.includes("usage")),
    providers: integrations.filter((item) => item.access && item.capabilities.includes("account")),
    plans: data?.plans ?? [],
    local: data?.local_machine_id,
    byId,
    meta(id: string, machine?: string) {
      const item = byId.get(id);
      const local = machine
        ? item?.machines.find((m) => m.machine_id === machine && m.name)
        : undefined;
      const label =
        local?.name ??
        item?.name ??
        id.replaceAll("_", " ").replace(/\b\w/g, (c) => c.toUpperCase());
      const last = label.split(" ").at(-1) ?? label;
      const color = local?.color ?? item?.color;
      return {
        label,
        shortLabel: last.toLowerCase() === id ? last : label,
        icon: safeIcon(local ? local.icon : item?.icon),
        color: color && validColor.test(color) ? color : fallbackColor,
      };
    },
  };
}

const CatalogContext = createContext(catalogFrom());

export function CatalogProvider({ children }: { children: ReactNode }) {
  const { data } = useIntegrationsQuery();
  const catalog = useMemo(() => catalogFrom(data), [data]);
  return <CatalogContext.Provider value={catalog}>{children}</CatalogContext.Provider>;
}

export function useCatalog() {
  return useContext(CatalogContext);
}

export function matchesSearch(item: Integration, search: string) {
  return [
    item.id,
    item.name,
    item.subscription_provider ?? "",
    ...item.capabilities,
    ...item.machines.map((m) => m.name ?? ""),
  ]
    .join(" ")
    .toLowerCase()
    .includes(search.trim().toLowerCase());
}

export function IntegrationIcon({
  id,
  machine,
  className,
  name,
  src,
  color,
}: {
  id: string;
  machine?: string;
  className?: string;
  name?: string;
  src?: string | null;
  color?: string;
}) {
  const meta = useCatalog().meta(id, machine);
  const [broken, setBroken] = useState<string | null>(null);
  const icon = src !== undefined ? safeIcon(src) : meta.icon;
  const label = name ?? meta.label;
  const tint = color && validColor.test(color) ? color : meta.color;
  const classes = cn("inline-grid size-7 shrink-0 place-items-center rounded-md", className);
  if (icon && broken !== icon) {
    return (
      <img
        alt={label + " logo"}
        src={icon}
        onError={() => setBroken(icon)}
        className={cn(classes, "bg-white object-contain")}
        style={{ padding: "0.12em" }}
      />
    );
  }
  const letters = label
    .trim()
    .split(/\s+/)
    .slice(0, 2)
    .map((s) => [...s][0])
    .join("")
    .toUpperCase();
  return (
    <span
      role="img"
      aria-label={label + " monogram"}
      className={cn(
        classes,
        "relative text-[0px] font-semibold text-[var(--text-primary)] before:text-[10px] before:content-[attr(data-mark)]",
      )}
      data-mark={letters}
      style={{ backgroundColor: tint + "29", boxShadow: "inset 0 0 0 1px " + tint + "66" }}
    />
  );
}
