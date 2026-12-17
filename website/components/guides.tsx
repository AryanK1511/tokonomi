import Link from "next/link";
import { ChevronRight } from "lucide-react";
import { source } from "@/source";

export function GuideLinks() {
  return (
    <nav className="guide-links not-prose" aria-label="More guides">
      {source
        .getPages()
        .filter((page) => page.slugs.length > 0)
        .map((page) => (
          <Link key={page.url} href={page.url}>
            <span>{page.data.title}</span>
            <span>{page.data.description}</span>
            <ChevronRight size={16} aria-hidden />
          </Link>
        ))}
    </nav>
  );
}

export function IntegrationMark({ id }: { id: string }) {
  return (
    <img
      className={"not-prose integration-mark tool-" + id}
      src={`/tools/${id}.png`}
      alt=""
      width={20}
      height={20}
    />
  );
}
