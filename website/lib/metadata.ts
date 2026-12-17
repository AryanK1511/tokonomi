import type { Metadata } from "next";

export const site = "https://tokonomi.sh";
export const preview = {
  url: `${site}/tokonomi-moonlake.jpg`,
  width: 1200,
  height: 630,
  type: "image/jpeg",
  alt: "Tokonomi’s orange gate and wordmark over a moonlit lake, framed by painted AI coding tool icons.",
};

export function pageMetadata(path: string, title: string, description?: string): Metadata {
  const url = new URL(path, site).href;
  return {
    title,
    description,
    alternates: { canonical: url },
    openGraph: {
      type: "website",
      siteName: "Tokonomi",
      title,
      description,
      url,
      images: [preview],
    },
    twitter: { card: "summary_large_image", title, description, images: [preview] },
  };
}
