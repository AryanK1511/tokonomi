"use client";

import { trackDemoSession } from "@/lib/analytics";
import { useState } from "react";
import { ChevronDown } from "lucide-react";

const sessions = [
  {
    id: "claude_code", tool: "Claude Code", color: "#D97757",
    title: "Migrate the search index",
    user: "Can we switch search indexes without downtime?",
    reply: "I built a second index and replayed the fixtures against both. All 320 searches returned the same results.",
  },
  {
    id: "codex", tool: "Codex", color: "#10B981",
    title: "Fix duplicate webhooks",
    user: "Why does a retry create two orders?",
    reply: "Both requests read the order before either transaction commits. I added a unique key on the event ID and a concurrent retry test.",
  },
  {
    id: "antigravity", tool: "Antigravity", color: "#818CF8",
    title: "Review keyboard navigation",
    user: "Check the focus order in the checkout form.",
    reply: "The address picker skipped the postal code. I removed its custom tab order and verified the flow using the keyboard.",
  },
];

const totals = [120, 260, 180, 450, 320, 110, 85, 290, 420, 650, 360, 240, 130, 195, 510, 370, 680, 445, 820, 310, 220, 490, 630, 1200, 580, 710, 430, 360, 515, 640];
const days = totals.map((total, day) => {
  const claude = Math.round(total * (0.42 + 0.22 * Math.sin(day * 2)));
  const codex = Math.round(total * (0.27 + 0.08 * Math.cos(day)));
  return { total, counts: [claude, codex, total - claude - codex] };
});

export function Demo() {
  const [day, setDay] = useState(23);
  const { total, counts } = days[day];
  const ranked = sessions.map((session, i) => ({ ...session, tokens: counts[i] }))
    .sort((a, b) => b.tokens - a.tokens);

  return (
    <section id="demo" aria-labelledby="demo-heading">
      <div className="demo-title">
        <h2 id="demo-heading">Explore a usage spike</h2>
        <span>Sample data · June 1–30</span>
      </div>
      <p>Select a day, then open a session to read the conversation.</p>
      <div className="example">
        <div>
          <div className="legend">
            {sessions.map(({ tool, color }) => (
              <span key={tool}><i style={{ background: color }} />{tool}</span>
            ))}
          </div>
          <div className="chart">
            <div className="axis"><span>1.2M</span><span>800K</span><span>400K</span><span>0</span></div>
            {days.map(({ total, counts }, index) => (
              <button key={index} onClick={() => setDay(index)} aria-pressed={day === index}
                aria-label={`June ${index + 1}, ${total},000 tokens`}>
                {counts.map((value, i) => (
                  <span key={i} style={{ height: `${value / 12}%`, background: sessions[i].color }} />
                ))}
                {index % 7 === 0 && <small>{index + 1}</small>}
              </button>
            ))}
          </div>
        </div>
        <div className="sessions">
          <h3 aria-live="polite">June {day + 1} <span>{(total * 1000).toLocaleString("en-US")} tokens</span></h3>
          <div key={day}>
            {ranked.map(({ id, tool, tokens, title, user, reply }) => (
              <details key={id} name="session" onToggle={(event) => {
                if (event.currentTarget.open) trackDemoSession(tool);
              }}>
                <summary>
                  <img src={`/tools/${id}.png`} width={21} height={21} alt={tool} />
                  {title}<span>{tokens}K</span><ChevronDown size={14} />
                </summary>
                <p><b>You</b> {user}</p>
                <p><b>{tool}</b> {reply}</p>
              </details>
            ))}
          </div>
        </div>
      </div>
    </section>
  );
}
