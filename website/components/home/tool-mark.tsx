import { tools } from "./samples";
type Tool = (typeof tools)[number];

export function ToolMark({
  tool,
  size = 20,
  decorative = false,
}: {
  tool: Tool;
  size?: number;
  decorative?: boolean;
}) {
  return (
    <img
      className={"tool-" + tool.id}
      src={tool.id === "warp" ? "/marks/warp.svg" : `/tools/${tool.id}.png`}
      alt={decorative ? "" : tool.name}
      width={size}
      height={size}
      draggable={false}
    />
  );
}
