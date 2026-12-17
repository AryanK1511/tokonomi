import type { CSSProperties } from "react";
import { tools } from "./samples";
import { ToolMark } from "./tool-mark";

const hosts = [
  { name: "dev-01", y: 94, tools: [0, 7, 4], wire: "M296 94H340L422 176H478", delay: -0.4 },
  { name: "build-02", y: 238, tools: [1, 12, 13], wire: "M296 238H410", delay: -2.8 },
  { name: "lab-03", y: 382, tools: [2, 11, 9], wire: "M296 382H340L445 277H502", delay: -1.6 },
];

function Machine({ y }: { y: number }) {
  return (
    <g className="agent-stack" transform={`translate(254 ${y})`}>
      <path
        d="M-58 6L0 -23L58 6L0 35Z"
        fill="var(--ink-black)"
        stroke="#ffffff48"
        strokeDasharray="2 3"
      />
      {[-11, -29].map((offset) => (
        <g key={offset} transform={`translate(0 ${offset})`}>
          <path d="M-46 0V12L0 35L46 12V0Z" fill="var(--bg-panel)" stroke="#77787b" />
          <path d="M0 23V35L46 12V0Z" fill="#1e1f21" stroke="#77787b" />
          <path d="M-46 0L0 -23L46 0L0 23Z" fill="url(#caseFace)" stroke="#c4c4c4" />
          <path
            d="M-40 6v5M-37 7.5v5M-34 9v5M-31 10.5v5M-28 12v5M-25 13.5v5M-22 15v5"
            stroke="#86868a"
          />
          <path d="M30 13l9 -4.5" stroke="var(--accent)" strokeWidth="2.5" />
          {offset === -29 && (
            <path
              d="M-12 -3l11 5 -10 5M3 7l10 -5"
              fill="none"
              stroke="var(--text-primary)"
              strokeWidth="2.6"
              strokeLinejoin="round"
            />
          )}
        </g>
      ))}
    </g>
  );
}

// Batch the chip cells by phase so only a few paths need animation.
function Matrix() {
  const bands = Array<string>(14).fill("");
  for (let i = -8; i <= 8; i++)
    for (let j = -8; j <= 8; j++) {
      const x = 558 + (i - j) * 6,
        y = 209 + (i + j) * 3;
      const seed = Math.abs(((i + 19) * 73471) ^ ((j + 23) * 91249));
      const phase = seed % 5 === 0 ? 0 : 1 + Math.floor(((i - j + 16) * 12) / 32);
      bands[phase] += `M${x - 4.2} ${y}l4.2 -2.1 4.2 2.1 -4.2 2.1Z`;
    }
  return bands.map((d, i) => (
    <path
      key={i}
      d={d}
      fill="#383838"
      className={i ? "cell-band" : undefined}
      style={{ "--phase": -4.25 + i * 0.12 + "s" } as CSSProperties}
    />
  ));
}

export function Network() {
  return (
    <figure
      className="relay"
      aria-label="Agents on three machines send sessions to a self-hosted Hub"
    >
      <div className="topology">
        <svg className="wires" viewBox="0 0 760 462" aria-hidden>
          <defs>
            <linearGradient id="caseFace" x2="1" y2="1">
              <stop stopColor="#393a3e" />
              <stop offset=".85" stopColor="var(--bg-panel)" />
            </linearGradient>
            <linearGradient id="siliconFrame" x2="1" y2=".45">
              <stop stopColor="#555658" />
              <stop offset=".32" stopColor="#202123" />
              <stop offset=".76" stopColor="#37383a" />
              <stop offset="1" stopColor="#151618" />
            </linearGradient>
          </defs>
          <g stroke="#ffffff23" fill="none">
            <path d="M190 94H708" strokeDasharray="2 6" />
            <path d="M190 238H708" strokeDasharray="2 6" />
            <path d="M190 382H708" strokeDasharray="2 6" />
            <path d="M254 32V430M558 40V418" strokeDasharray="2 6" />
            <path
              d="M32 25h12m-6 -6v12M716 25h12m-6 -6v12M32 436h12m-6 -6v12M716 436h12m-6 -6v12"
              stroke="#ffffff68"
            />
          </g>
          <g fill="none" strokeLinejoin="round">
            <path
              d="M543 147.5L517 134.5v-16M537 150.5L499 131.5v0M525 156.5L491 139.5v-36M519 159.5L471 135.5v0M513 162.5L471 141.5v-37M501 168.5L475 155.5v0M495 171.5L457 152.5v-20M489 174.5L437 148.5v-39M477 180.5L429 156.5v-40M471 183.5L429 162.5v0M465 186.5L437 172.5v0M543 296.5L517 309.5v16M537 293.5L499 312.5v0M525 287.5L491 304.5v27.5M519 284.5L471 308.5v0M513 281.5L471 302.5v29.5M501 275.5L475 288.5v0M495 272.5L457 291.5v20M489 269.5L437 295.5v36.5M477 263.5L429 287.5v40M471 260.5L429 281.5v0M465 257.5L437 271.5v0M573 147.5L599 134.5v-16M579 150.5L617 131.5v0M591 156.5L625 139.5v-36M597 159.5L645 135.5v0M603 162.5L645 141.5v-37M615 168.5L641 155.5v0M621 171.5L659 152.5v-20M627 174.5L679 148.5v-39M639 180.5L687 156.5v-40M645 183.5L687 162.5v0M651 186.5L679 172.5v0M663 192.5L687 180.5v0M669 195.5L693 183.5v0M675 198.5L699 186.5v0M687 204.5L711 192.5v0M573 296.5L599 309.5v16M579 293.5L617 312.5v0M591 287.5L625 304.5v27.5M597 284.5L645 308.5v0M603 281.5L645 302.5v29.5M615 275.5L641 288.5v0M621 272.5L659 291.5v20M627 269.5L679 295.5v36.5M639 263.5L687 287.5v40M645 260.5L687 281.5v0M651 257.5L679 271.5v0M663 251.5L687 263.5v0M669 248.5L693 260.5v0M675 245.5L699 257.5v0M687 239.5L711 251.5v0"
              stroke="var(--text-secondary)"
              strokeOpacity=".26"
              strokeWidth="1"
            />
            <path
              d="M517 118.5h.01M499 131.5h.01M491 103.5h.01M471 135.5h.01M471 104.5h.01M475 155.5h.01M457 132.5h.01M437 109.5h.01M429 116.5h.01M429 162.5h.01M437 172.5h.01M517 325.5h.01M499 312.5h.01M491 332h.01M471 308.5h.01M471 332h.01M475 288.5h.01M457 311.5h.01M437 332h.01M429 327.5h.01M429 281.5h.01M437 271.5h.01M599 118.5h.01M617 131.5h.01M625 103.5h.01M645 135.5h.01M645 104.5h.01M641 155.5h.01M659 132.5h.01M679 109.5h.01M687 116.5h.01M687 162.5h.01M679 172.5h.01M687 180.5h.01M693 183.5h.01M699 186.5h.01M711 192.5h.01M599 325.5h.01M617 312.5h.01M625 332h.01M645 308.5h.01M645 332h.01M641 288.5h.01M659 311.5h.01M679 332h.01M687 327.5h.01M687 281.5h.01M679 271.5h.01M687 263.5h.01M693 260.5h.01M699 257.5h.01M711 251.5h.01"
              stroke="var(--text-secondary)"
              strokeWidth="3.4"
              strokeLinecap="round"
              strokeOpacity=".52"
            />
            <path
              d="M543 147.5l-14 -7M537 150.5l-14 -7M531 153.5l-14 -7M525 156.5l-14 -7M519 159.5l-14 -7M513 162.5l-14 -7M507 165.5l-14 -7M501 168.5l-14 -7M495 171.5l-14 -7M489 174.5l-14 -7M483 177.5l-14 -7M477 180.5l-14 -7M471 183.5l-14 -7M465 186.5l-14 -7M459 189.5l-14 -7M453 192.5l-14 -7M447 195.5l-14 -7M441 198.5l-14 -7M435 201.5l-14 -7M429 204.5l-14 -7M543 296.5l-14 7M537 293.5l-14 7M531 290.5l-14 7M525 287.5l-14 7M519 284.5l-14 7M513 281.5l-14 7M507 278.5l-14 7M501 275.5l-14 7M495 272.5l-14 7M489 269.5l-14 7M483 266.5l-14 7M477 263.5l-14 7M471 260.5l-14 7M465 257.5l-14 7M459 254.5l-14 7M453 251.5l-14 7M447 248.5l-14 7M441 245.5l-14 7M435 242.5l-14 7M429 239.5l-14 7M573 147.5l14 -7M579 150.5l14 -7M585 153.5l14 -7M591 156.5l14 -7M597 159.5l14 -7M603 162.5l14 -7M609 165.5l14 -7M615 168.5l14 -7M621 171.5l14 -7M627 174.5l14 -7M633 177.5l14 -7M639 180.5l14 -7M645 183.5l14 -7M651 186.5l14 -7M657 189.5l14 -7M663 192.5l14 -7M669 195.5l14 -7M675 198.5l14 -7M681 201.5l14 -7M687 204.5l14 -7M573 296.5l14 7M579 293.5l14 7M585 290.5l14 7M591 287.5l14 7M597 284.5l14 7M603 281.5l14 7M609 278.5l14 7M615 275.5l14 7M621 272.5l14 7M627 269.5l14 7M633 266.5l14 7M639 263.5l14 7M645 260.5l14 7M651 257.5l14 7M657 254.5l14 7M663 251.5l14 7M669 248.5l14 7M675 245.5l14 7M681 242.5l14 7M687 239.5l14 7"
              stroke="#8a8986"
              strokeWidth="2.3"
            />
            <path
              d="M543 147.5l-8 -4M537 150.5l-8 -4M531 153.5l-8 -4M525 156.5l-8 -4M519 159.5l-8 -4M513 162.5l-8 -4M507 165.5l-8 -4M501 168.5l-8 -4M495 171.5l-8 -4M489 174.5l-8 -4M483 177.5l-8 -4M477 180.5l-8 -4M471 183.5l-8 -4M465 186.5l-8 -4M459 189.5l-8 -4M453 192.5l-8 -4M447 195.5l-8 -4M441 198.5l-8 -4M435 201.5l-8 -4M429 204.5l-8 -4M543 296.5l-8 4M537 293.5l-8 4M531 290.5l-8 4M525 287.5l-8 4M519 284.5l-8 4M513 281.5l-8 4M507 278.5l-8 4M501 275.5l-8 4M495 272.5l-8 4M489 269.5l-8 4M483 266.5l-8 4M477 263.5l-8 4M471 260.5l-8 4M465 257.5l-8 4M459 254.5l-8 4M453 251.5l-8 4M447 248.5l-8 4M441 245.5l-8 4M435 242.5l-8 4M429 239.5l-8 4M573 147.5l8 -4M579 150.5l8 -4M585 153.5l8 -4M591 156.5l8 -4M597 159.5l8 -4M603 162.5l8 -4M609 165.5l8 -4M615 168.5l8 -4M621 171.5l8 -4M627 174.5l8 -4M633 177.5l8 -4M639 180.5l8 -4M645 183.5l8 -4M651 186.5l8 -4M657 189.5l8 -4M663 192.5l8 -4M669 195.5l8 -4M675 198.5l8 -4M681 201.5l8 -4M687 204.5l8 -4M573 296.5l8 4M579 293.5l8 4M585 290.5l8 4M591 287.5l8 4M597 284.5l8 4M603 281.5l8 4M609 278.5l8 4M615 275.5l8 4M621 272.5l8 4M627 269.5l8 4M633 266.5l8 4M639 263.5l8 4M645 260.5l8 4M651 257.5l8 4M657 254.5l8 4M663 251.5l8 4M669 248.5l8 4M675 245.5l8 4M681 242.5l8 4M687 239.5l8 4"
              stroke="#bdbcbb"
              strokeWidth="2.3"
            />
          </g>
          {hosts.map(({ name, wire, y, delay }) => (
            <g key={name}>
              <g fill="none" className="bus" style={{ "--delay": delay + "s" } as CSSProperties}>
                <path d={wire} stroke="#ffffff23" strokeWidth="8" />
                <path d={wire} stroke="var(--ink-black)" strokeWidth="6" />
                <path d={wire} stroke="currentColor" strokeOpacity=".5" />
                <path
                  d={wire}
                  className="packet"
                  pathLength="100"
                  stroke="currentColor"
                  strokeWidth="3.8"
                  strokeLinecap="round"
                />
                <path
                  d={wire}
                  className="packet tip"
                  pathLength="100"
                  stroke="white"
                  strokeWidth="2.5"
                  strokeLinecap="round"
                />
              </g>
              <Machine y={y} />
            </g>
          ))}
          <g fill="none" stroke="var(--accent)" strokeWidth="2">
            <path d="M381 127l1 9 -9 -1M357 232l6 6 -6 6M381 349l1 -9 -9 1" />
          </g>
          <g className="processor" strokeLinejoin="round">
            <path d="M414 212v20l138 69h12l138 -69v-20Z" fill="#232528" stroke="#8e8e8b" />
            <path d="M558 283v18h6l138 -69v-20Z" fill="#141517" stroke="#7e7f80" />
            <path d="M414 224l138 69h12l138 -69" fill="none" stroke="#08090a" strokeWidth="3" />
            <path
              d="M414 224l138 69h12l138 -69"
              fill="none"
              stroke="#e4e2dc"
              strokeOpacity=".42"
              strokeWidth="1"
            />
            <path
              d="M414 209l138 -69h12l138 69v6l-138 69h-12l-138 -69Z"
              fill="url(#siliconFrame)"
              stroke="#e4e2dc"
              strokeWidth="1.3"
            />
            <path d="M426 212l132 -66 132 66 -132 66Z" stroke="#717274" fill="#101113" />
            <path
              d="M435 212l123 -61.5 123 61.5 -123 61.5Z"
              stroke="#595a5e"
              strokeWidth="4"
              strokeDasharray="1.3 3.8"
              fill="none"
            />
            <path d="M442 209l116 -58 116 58v5l-116 58 -116 -58Z" fill="#3a3c40" stroke="#868688" />
            <path
              d="M442 209l116 -58 116 58 -116 58Z"
              fill="var(--ink-black)"
              stroke="#d5d5cf"
              strokeWidth="1.2"
            />
            <path d="M449 209l109 -54.5 109 54.5 -109 54.5Z" fill="none" stroke="#ffffff33" />
            <path
              d="M435 235l11 5.5m3 1.5 4 2m3 1.5 4 2"
              stroke="var(--accent)"
              strokeWidth="2.6"
            />
            <path d="M600 274l75 -37.5" stroke="#bbbbba" strokeWidth="3" strokeDasharray="1 2.5" />
            <path
              d="M410 238h16M478 176h8M502 277h2"
              fill="none"
              stroke="var(--accent)"
              strokeWidth="2.4"
            />
            <path
              d="M478 176h.1M410 238h.1M502 277h.1"
              stroke="var(--accent)"
              strokeLinecap="round"
              strokeWidth="6"
            />
            <Matrix />
          </g>
        </svg>
        {hosts.map((host) => (
          <div key={host.name} className="host" style={{ top: ((host.y - 15) * 100) / 462 + "%" }}>
            <div className="agent-label">
              <strong>{host.name}</strong>
              <span>
                {host.tools.map((i) => (
                  <ToolMark tool={tools[i]} key={i} />
                ))}
              </span>
            </div>
          </div>
        ))}
        <div className="node-caption">
          <strong>Self-hosted Hub</strong>
          <span>149 sessions</span>
        </div>
      </div>
    </figure>
  );
}
