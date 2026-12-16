"use client";

import { useTheme } from "fumadocs-ui/provider/base";
import { useSearchContext } from "fumadocs-ui/contexts/search";
import { Moon, Search, Sun } from "lucide-react";

export function Controls() {
  const { resolvedTheme, setTheme } = useTheme();
  const { setOpenSearch } = useSearchContext();
  return (
    <div className="controls">
      <button aria-label="Search docs" onClick={() => setOpenSearch(true)}>
        <Search size={17} />
      </button>
      <button aria-label="Toggle theme" onClick={() => setTheme(resolvedTheme === "dark" ? "light" : "dark")}>
        <Sun size={18} className="hidden dark:block" />
        <Moon size={18} className="dark:hidden" />
      </button>
    </div>
  );
}
