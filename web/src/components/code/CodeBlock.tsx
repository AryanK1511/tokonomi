import { useEffect, useState } from "react";
import { Check, Copy } from "lucide-react";
import { useTheme } from "@/lib/theme";
import { cn } from "@/lib/utils";

let highlighterPromise: Promise<{
  codeToHtml: (
    code: string,
    options: { lang: string; theme: string },
  ) => string;
}> | null = null;

async function getHighlighter() {
  if (!highlighterPromise) {
    highlighterPromise = Promise.all([
      import("shiki/core"),
      import("shiki/engine/javascript"),
      import("@shikijs/themes/github-dark-default"),
      import("@shikijs/themes/github-light-default"),
      import("@shikijs/langs/rust"),
      import("@shikijs/langs/typescript"),
      import("@shikijs/langs/javascript"),
      import("@shikijs/langs/bash"),
      import("@shikijs/langs/json"),
      import("@shikijs/langs/sql"),
      import("@shikijs/langs/python"),
      import("@shikijs/langs/diff"),
    ]).then(
      ([
        { createHighlighterCore },
        { createJavaScriptRegexEngine },
        darkTheme,
        lightTheme,
        rust,
        typescript,
        javascript,
        bash,
        json,
        sql,
        python,
        diff,
      ]) =>
        createHighlighterCore({
          themes: [darkTheme.default, lightTheme.default],
          langs: [
            rust.default,
            typescript.default,
            javascript.default,
            bash.default,
            json.default,
            sql.default,
            python.default,
            diff.default,
          ],
          engine: createJavaScriptRegexEngine(),
        }),
    );
  }
  return highlighterPromise;
}

const SUPPORTED_LANGS = new Set([
  "rust",
  "typescript",
  "javascript",
  "bash",
  "json",
  "sql",
  "python",
  "diff",
  "text",
]);

export function CodeBlock({
  code,
  language = "text",
  className,
}: {
  code: string;
  language?: string;
  className?: string;
}) {
  const { theme } = useTheme();
  const [html, setHtml] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  const normalizedLang = SUPPORTED_LANGS.has(language.toLowerCase())
    ? language.toLowerCase()
    : "text";

  useEffect(() => {
    if (typeof navigator !== "undefined" && navigator.userAgent.includes("jsdom")) {
      return;
    }
    let cancelled = false;
    getHighlighter()
      .then((hl) => {
        if (cancelled) return;
        const rendered = hl.codeToHtml(code, {
          lang: normalizedLang,
          theme: theme === "dark" ? "github-dark-default" : "github-light-default",
        });
        setHtml(rendered);
      })
      .catch(() => {
        if (!cancelled) setHtml(null);
      });
    return () => {
      cancelled = true;
    };
  }, [code, normalizedLang, theme]);

  const handleCopy = () => {
    if (typeof navigator !== "undefined" && navigator.clipboard) {
      void navigator.clipboard.writeText(code);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    }
  };

  return (
    <div className={cn("group relative", className)}>
      <button
        type="button"
        onClick={handleCopy}
        aria-label="Copy code"
        className="absolute top-2 right-2 z-10 inline-flex items-center gap-1 rounded border border-[var(--border-hairline)] bg-[var(--bg-panel)] px-2 py-1 text-[11px] text-[var(--text-secondary)] opacity-0 transition-opacity group-hover:opacity-100 hover:text-[var(--text-primary)] cursor-pointer"
      >
        {copied ? (
          <>
            <Check className="h-3 w-3 text-emerald-400" />
            Copied
          </>
        ) : (
          <>
            <Copy className="h-3 w-3" />
            Copy
          </>
        )}
      </button>
      {html ? (
        <div
          className="tokonomi-shiki"
          dangerouslySetInnerHTML={{ __html: html }}
        />
      ) : (
        <pre className="m-0 overflow-x-auto rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-3.5 font-mono text-xs leading-relaxed text-[var(--text-primary)]">
          <code>{code}</code>
        </pre>
      )}
    </div>
  );
}
