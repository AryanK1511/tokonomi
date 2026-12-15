import type { Measure } from "@/api/hub/types";
import type { ByToolNanodollars } from "@/api/hub/overview";
import type { useCatalog } from "@/components/integrations/Catalog";

type Row = {
  by_tool_nanodollars: ByToolNanodollars;
  by_tool_tokens?: Record<string, number | bigint>;
};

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
  const background = dark ? "#141414" : "#FFFCF6";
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

export function toolSeries(
  rows: Row[],
  catalog: ReturnType<typeof useCatalog>,
  dark: boolean,
  measure: Measure = "cost",
) {
  const amounts = rows.map((row) =>
    measure === "tokens" ? (row.by_tool_tokens ?? {}) : row.by_tool_nanodollars,
  );
  const present = new Set<string>();
  for (const row of amounts) {
    for (const [id, value] of Object.entries(row)) {
      if (value > 0) present.add(id);
    }
  }
  const ids = [...catalog.tools.map((t) => t.id).filter((id) => present.delete(id)), ...present];
  const labels = ids.map((id) => catalog.meta(id).label);
  const colors: string[] = [];
  return ids.map((id) => {
    const { color, label } = catalog.meta(id);
    const tint = chartColor(color, dark, colors);
    colors.push(tint);
    const values = amounts.map((row) => (Object.hasOwn(row, id) ? row[id] : 0));
    return {
      id,
      values,
      name: labels.indexOf(label) === labels.lastIndexOf(label) ? label : label + " · " + id,
      color: tint,
    };
  });
}

export const seriesLimit = 5;
export type Series = { name: string; color: string; values: (number | bigint)[] };

export function groupSeries(
  items: ReturnType<typeof toolSeries>,
  dark: boolean,
  expanded: boolean,
): Series[] {
  const sorted = items
    .map(({ name, color, values }) => ({
      name,
      color,
      values,
      total: values.reduce<bigint>((sum, n) => sum + BigInt(n), 0n),
    }))
    .sort((a, b) => Number(b.total - a.total));
  if (expanded || sorted.length <= seriesLimit) return sorted;
  const leading = sorted.slice(0, seriesLimit);
  const rest = sorted.slice(seriesLimit);
  return [
    ...leading,
    {
      name: "Other (" + rest.length + ")",
      color: chartColor(
        dark ? "#A8A69C" : "#68645D",
        dark,
        leading.map(({ color }) => color),
      ),
      values: rest[0].values.map((_, i) =>
        rest.reduce((sum, item) => sum + BigInt(item.values[i]), 0n),
      ),
    },
  ];
}
