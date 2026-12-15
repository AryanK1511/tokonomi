import type { TraceTurn } from "@/api/hub/traces";

const labels: Record<TraceTurn["role"], string> = {
  user: "Prompt",
  assistant: "Reply",
  thinking: "Thinking",
  tool_call: "Tool call",
  tool_result: "Tool output",
};

export function roleLabel(role: string) {
  return Object.hasOwn(labels, role) ? labels[role as TraceTurn["role"]] : role;
}

export function Highlight({ text, query }: { text: string; query: string }) {
  if (!query.trim()) return text;
  const terms = query
    .trim()
    .split(/\s+/)
    .map((s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  const parts = text.split(new RegExp(`(${terms.join("|")})`, "gi"));
  return parts.map((part, i) =>
    i % 2 ? (
      <mark className="trace-hit" key={i}>
        {part}
      </mark>
    ) : (
      part
    ),
  );
}
