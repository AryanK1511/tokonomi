"use client";

import { useSearchContext } from "fumadocs-ui/contexts/search";
import { Search } from "lucide-react";

export function Controls() {
  const { setOpenSearch } = useSearchContext();
  return (
    <button className="skip" type="button" onClick={() => setOpenSearch(true)}>
      <Search size={17} aria-hidden /> Search docs
    </button>
  );
}
