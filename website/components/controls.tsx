"use client";

import { useSearchContext } from "fumadocs-ui/contexts/search";
import { Search } from "lucide-react";

export function Controls() {
  const { setOpenSearch } = useSearchContext();
  return (
    <div className="controls">
      <button aria-label="Search docs" onClick={() => setOpenSearch(true)}>
        <Search size={17} />
      </button>
    </div>
  );
}
