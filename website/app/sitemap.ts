import type { MetadataRoute } from "next";
import { site } from "@/lib/metadata";
import { source } from "@/source";

export default function sitemap(): MetadataRoute.Sitemap {
  return [
    { url: `${site}/` },
    ...source.getPages().map((page) => ({ url: new URL(page.url, site).href })),
  ];
}
