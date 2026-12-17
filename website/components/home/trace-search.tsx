"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { ChevronDown, ChevronUp, Search, X } from "lucide-react";
import { clamp, ramp, useScrollScene } from "./motion";
import { samples, tools } from "./samples";
import { ToolMark } from "./tool-mark";

const searches = ["two orders", "resolve_asset", "409 Conflict"];
const marks = samples.map((sample) => tools.find((tool) => tool.name === sample.tool)!);

function matches(query: string) {
  const hits: { sample: number; turn: number }[] = [];
  samples.forEach(({ lines, title, tool, machine }, sample) => {
    const before = hits.length;
    const includes = (s: string) => s.toLowerCase().includes(query);
    if (query)
      lines.forEach(([role, file, , body], turn) => {
        if ([role, file, body].some(includes)) hits.push({ sample, turn });
      });
    if (before === hits.length && [title, tool, machine].some(includes))
      hits.push({ sample, turn: -1 });
  });
  return hits;
}

function syntax(text: string) {
  return text
    .split(/(\b(?:CREATE|UNIQUE|INDEX|ON|if|return|throw|new|await|PASS|409)\b)/g)
    .map((word, i) =>
      i % 2 ? (
        <span key={i} className={word === "PASS" ? "ok" : word === "409" ? "literal" : "keyword"}>
          {word}
        </span>
      ) : (
        word
      ),
    );
}

function highlight(text: string, query: string, code = false) {
  const format = code ? syntax : (s: string) => s;
  if (!query) return format(text);
  const source = text.toLowerCase();
  const parts = [];
  let from = 0;
  for (let i = source.indexOf(query); i !== -1; i = source.indexOf(query, from)) {
    parts.push(format(text.slice(from, i)), <mark key={i}>{text.slice(i, i + query.length)}</mark>);
    from = i + query.length;
  }
  return [...parts, format(text.slice(from))];
}

export function TraceSearch() {
  const section = useRef<HTMLElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const [progress, setProgress] = useState(1);
  const [manual, setManual] = useState<string | null>(null);
  const [active, setActive] = useState(0);
  const setup = useCallback(
    () => () => {
      const el = section.current!;
      const distance = el.offsetHeight - el.firstElementChild!.clientHeight;
      const position = distance <= 1 ? 1 : clamp(-el.getBoundingClientRect().top / distance);
      setProgress(position);
    },
    [],
  );
  useScrollScene(setup);
  useEffect(() => {
    function focus(event: KeyboardEvent) {
      const el = input.current!;
      if (
        event.key !== "/" ||
        event.ctrlKey ||
        event.metaKey ||
        event.altKey ||
        el.closest("[inert]")
      )
        return;
      if (
        document.querySelector("dialog[open], [role=dialog]") ||
        (event.target instanceof Element &&
          event.target.closest("input, textarea, [contenteditable=true]"))
      )
        return;
      const rect = el.getBoundingClientRect();
      if (rect.bottom < 70 || rect.top > innerHeight) return;
      event.preventDefault();
      el.focus({ preventScroll: true });
      el.select();
    }
    document.addEventListener("keydown", focus);
    return () => document.removeEventListener("keydown", focus);
  }, []);
  const value =
    manual ?? searches[0].slice(0, Math.round(searches[0].length * ramp(progress, 0.31, 0.53)));
  const query = value.toLowerCase().trim();
  const results = matches(query);
  const match = results[active];
  const sample = match ? samples[match.sample] : null;
  const show = ramp(progress, 0.235, 0.39);
  const reveal = manual === null ? progress : 1;
  const find = (text: string) => {
    setManual(text);
    setActive(0);
  };
  const step = (delta: number) => {
    if (results.length) {
      setManual(value);
      setActive((active + delta + results.length) % results.length);
    }
  };
  const clear = () => {
    find("");
    input.current?.focus({ preventScroll: true });
  };
  return (
    <section id="lookup" ref={section}>
      <div className="pinned">
        <div
          id="ask"
          style={{
            opacity: 1 - ramp(progress, 0.08, 0.265),
            transform: `translateY(${-36 * ramp(progress, 0.1, 0.29)}px)`,
          }}
        >
          <h2>
            Which session fixed
            <br />
            the <em>duplicate orders?</em>
          </h2>
        </div>
        <div
          id="search"
          inert={show < 0.86}
          style={{
            opacity: show,
            transform: `translateY(${36 * (1 - ramp(progress, 0.24, 0.41))}px)`,
          }}
        >
          <div className="trace-copy">
            <h2>
              Find the
              <br /> <em>exact turn.</em>
            </h2>
            <p>
              Search your sessions for a phrase, function or error. Read the code and tool output
              around each match.
            </p>
            <div className="samples" role="group" aria-label="Search sample traces">
              <h3>Try a search</h3>
              {searches.map((term, i) => (
                <button
                  key={term}
                  className="trace-example"
                  aria-pressed={match?.sample === i}
                  onClick={() => find(term)}
                >
                  <ToolMark tool={marks[i]} size={19} />
                  <span>{term}</span>
                  <small>{["Prompt", "Tool call", "Reply"][i]}</small>
                </button>
              ))}
            </div>
          </div>
          <div className="trace-editor">
            <div className="find-line" role="search">
              <Search size={20} />
              <input
                id="query"
                ref={input}
                autoComplete="off"
                spellCheck={false}
                aria-label="Search three sample traces"
                placeholder="Search sample traces"
                maxLength={120}
                value={value}
                onFocus={() => setManual(value)}
                onChange={(e) => find(e.target.value)}
                onKeyDown={(e) => {
                  if (e.nativeEvent.isComposing) return;
                  if (e.key === "Escape") {
                    e.preventDefault();
                    if (value) clear();
                    else e.currentTarget.blur();
                  }
                  if (["Enter", "ArrowDown", "ArrowUp"].includes(e.key)) {
                    e.preventDefault();
                    step(e.shiftKey || e.key === "ArrowUp" ? -1 : 1);
                  }
                }}
              />
              <output htmlFor="query" id="hits" aria-live={manual === null ? "off" : "polite"}>
                {match ? `${active + 1} of ${results.length}` : "0 matches"}
              </output>
              <button
                aria-label="Previous match"
                disabled={results.length < 2}
                onClick={() => step(-1)}
              >
                <ChevronUp size={18} />
              </button>
              <button aria-label="Next match" disabled={results.length < 2} onClick={() => step(1)}>
                <ChevronDown size={18} />
              </button>
              <button aria-label="Clear search" disabled={!value} onClick={clear}>
                <X size={18} />
              </button>
            </div>
            <div id="result" style={{ opacity: ramp(reveal, 0.48, 0.6) }}>
              {sample ? (
                <>
                  <div className="trace-meta">
                    <span className="toolname">
                      <ToolMark tool={marks[match.sample]} decorative />
                      <span>{highlight(sample.tool, query)}</span>
                    </span>
                    <span className="trace-title">
                      {match.turn === -1 && query && sample.machine.toLowerCase().includes(query)
                        ? highlight(sample.machine, query)
                        : highlight(sample.title, query)}
                    </span>
                    <span className="trace-when">{sample.date}</span>
                  </div>
                  <ol className="turns" aria-label="Sample conversation">
                    {sample.lines.map(([role, file, time, body], i) => {
                      const opacity = ramp(reveal, 0.51 + i * 0.057, 0.61 + i * 0.057);
                      return (
                        <li
                          key={i}
                          aria-current={match.turn === i}
                          style={{ opacity, translate: `0 ${(1 - opacity) * 13}px` }}
                        >
                          <span className="ordinal">{String(i + 1).padStart(2, "0")}</span>
                          <div className="turnrole">
                            <span>{highlight(role, query)}</span>
                            <div className="turn-file">{highlight(file, query)}</div>
                            <time>{time}</time>
                          </div>
                          {i === 1 || i === 2 ? (
                            <pre className="turn-body">
                              <span className={body.startsWith("+ ") ? "insert" : undefined}>
                                {highlight(body, query, true)}
                              </span>
                            </pre>
                          ) : (
                            <div className="turn-body">{highlight(body, query)}</div>
                          )}
                        </li>
                      );
                    })}
                  </ol>
                </>
              ) : (
                <div className="trace-empty">
                  <strong>No matching turns.</strong>Try a shorter phrase or choose one of the
                  sample searches.
                </div>
              )}
            </div>
          </div>
        </div>
      </div>
    </section>
  );
}
