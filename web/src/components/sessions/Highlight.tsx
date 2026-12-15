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

// FTS marks the matching spans. Everything else, including markup from the log,
// stays literal text, even when a tool returned an HTML document.
export function Highlight({ text, query, snippet = false }: {
  text: string;
  query: string;
  snippet?: boolean;
}) {
  if (!query.trim()) return text;
  const terms = query.trim().split(/\s+/).map((s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  const parts = snippet && /<mark>[\s\S]*?<\/mark>/i.test(text)
    ? text.split(/<mark>([\s\S]*?)<\/mark>/gi)
    : text.split(new RegExp(`(${terms.join("|")})`, "gi"));
  return parts.map((part, i) => i % 2 ? <mark className="trace-hit" key={i}>{part}</mark> : part);
}
