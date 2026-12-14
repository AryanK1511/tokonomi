import { exactInteger } from "@/lib/amounts";
import type { ByToolNanodollars } from "@/api/hub/overview";
import { formatUsdFromNanodollars, NANODOLLARS_PER_USD } from "@/lib/format";
import type { useCatalog } from "@/components/integrations/Catalog";

type Row = { by_tool_nanodollars: ByToolNanodollars };

export function chartAmount(dollars: unknown) {
  const amount = Number(dollars);
  if (!Number.isFinite(amount)) return "Unavailable";
  return formatUsdFromNanodollars(Math.round(amount * NANODOLLARS_PER_USD));
}

export const attributionLimit = 14;

export function attributionBars(rows: (Row & { label: string })[], expanded: boolean) {
  if (expanded || rows.length <= attributionLimit) return rows;
  const head = rows.slice(0, attributionLimit - 1);
  const remainder = new Map<string, number | bigint>();
  for (const row of rows.slice(head.length)) {
    for (const [id, value] of Object.entries(row.by_tool_nanodollars)) {
      remainder.set(id, exactInteger(BigInt(remainder.get(id) ?? 0) + BigInt(value)));
    }
  }
  return [
    ...head,
    {
      label: "Other (" + (rows.length - head.length) + ")",
      by_tool_nanodollars: Object.fromEntries(remainder),
    },
  ];
}

function channels(hex: string) {
  return [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
}

function distance(left: string, right: string) {
  const [r, g, b] = channels(left);
  const [otherR, otherG, otherB] = channels(right);
  return Math.hypot(r - otherR, g - otherG, b - otherB);
}

// A pair of custom palettes may supply identical colors, or match the panel itself.
// Use a contrasting secondary color in the series while keeping the original badge.
export function chartColor(color: string, dark: boolean, used: string[]) {
  const background = dark ? "#111318" : "#FFFFFF";
  const score = (c: string) =>
    Math.min(distance(c, background) * 0.6, ...used.map((u) => distance(c, u)));
  if (score(color) > 65) return color;
  const palette = dark
    ? ["#FACC15", "#38BDF8", "#F472B6", "#34D399", "#C084FC", "#FB923C", "#C6E8FF", "#A3E635"]
    : ["#A55005", "#0284C7", "#BE185D", "#047857", "#7C3AED", "#EA580C", "#374151", "#659418"];
  const choose = (best: string, candidate: string) =>
    score(candidate) > score(best) ? candidate : best;
  const tint = palette.reduce(choose, color);
  if (score(tint) > 45) return tint;
  // Additional shades for large catalogs with repeated custom colors.
  const levels = dark ? [70, 129, 192, 247] : [20, 73, 128, 180];
  const shades = levels.flatMap((red) =>
    levels.flatMap((green) =>
      levels.map(
        (blue) =>
          "#" + [red, green, blue].map((channel) => channel.toString(16).padStart(2, "0")).join(""),
      ),
    ),
  );
  return shades.reduce(choose, tint);
}

export function toolSeries(rows: Row[], catalog: ReturnType<typeof useCatalog>, dark: boolean) {
  const present = new Set<string>();
  for (const row of rows) {
    for (const [id, cost] of Object.entries(row.by_tool_nanodollars)) {
      if (cost > 0) present.add(id);
    }
  }
  const ids = [...catalog.tools.map((t) => t.id).filter((id) => present.delete(id)), ...present];
  const labels = ids.map((id) => catalog.meta(id).label);
  const colors: string[] = [];
  return ids.map((id) => {
    const { color, label } = catalog.meta(id);
    const tint = chartColor(color, dark, colors);
    colors.push(tint);
    const values = rows.map((row) =>
      Object.hasOwn(row.by_tool_nanodollars, id) ? row.by_tool_nanodollars[id] : 0,
    );
    return {
      id,
      name: labels.indexOf(label) === labels.lastIndexOf(label) ? label : label + " · " + id,
      itemStyle: { color: tint },
      // Only the plotted coordinates need a double. Show the original amount on hover.
      data: values.map((value) => Number(value) / NANODOLLARS_PER_USD),
      tooltip: {
        valueFormatter: (_: unknown, index: number) => formatUsdFromNanodollars(values[index]),
      },
    };
  });
}
