import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Standings } from "@/components/podium/Standings";
import { hubFixture } from "./hub-fixture";

describe("Agent standings", () => {
  it("ranks the current range independently of tool order without WebGL", () => {
    const tools = hubFixture.getOverview().by_tool;
    const { rerender } = render(<Standings tools={tools} />);
    const ranks = () => within(screen.getByRole("list")).getAllByRole("listitem");
    expect(ranks()[0]).toHaveTextContent("#1 Claude Code");
    const next = tools.map((item) => ({
      ...item,
      api_cost_nanodollars: item.tool === "codex" ? 0 : item.tool === "antigravity" ? 2 : 1,
    }));
    rerender(<Standings tools={next} />);
    expect(ranks()).toHaveLength(2);
    expect(ranks()[0]).toHaveTextContent("#1 Antigravity");
    expect(ranks()[1]).toHaveTextContent("#2 Claude Code");
    expect(next[0].tool).toBe("claude_code");
  });

  it("breaks equal costs consistently and leaves an unpriced period empty", () => {
    const tools = hubFixture.getOverview().by_tool.map((item) => ({
      ...item,
      api_cost_nanodollars: 10_000_000_000,
    }));
    const { rerender } = render(<Standings tools={tools} />);
    const order = screen.getByRole("list").textContent;
    rerender(<Standings tools={[...tools].reverse()} />);
    expect(screen.getByRole("list").textContent).toBe(order);
    rerender(<Standings tools={tools.map((item) => ({ ...item, api_cost_nanodollars: 0 }))} />);
    expect(screen.queryByRole("list")).toBeNull();
    expect(screen.getByText("No priced usage in this period.")).toBeInTheDocument();
  });
});
