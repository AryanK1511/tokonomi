import { notFound } from "next/navigation";
import { DocsPage, DocsBody, DocsDescription, DocsTitle } from "fumadocs-ui/layouts/docs/page";
import components from "fumadocs-ui/mdx";
import { source } from "@/source";
import { pageMetadata } from "@/lib/metadata";
import { GuideLinks, IntegrationMark } from "@/components/guides";
import { Install } from "@/components/install";

type Props = { params: Promise<{ slug?: string[] }> };

export function generateStaticParams() {
  return source.getPages().map(({ slugs }) => ({ slug: slugs }));
}

async function getDoc({ params }: Props) {
  const page = source.getPage((await params).slug);
  if (!page) notFound();
  return page;
}

export async function generateMetadata(props: Props) {
  const { url, data } = await getDoc(props);
  return pageMetadata(url, `${data.title} · Tokonomi`, data.description);
}

export default async function Page(props: Props) {
  const { title, description, toc, body: Content } = (await getDoc(props)).data;
  return (
    <DocsPage toc={toc} tableOfContent={{ single: true }} footer={{ className: "guide-footer" }}>
      <header className="article-intro">
        <DocsTitle>{title}</DocsTitle>
        <DocsDescription>{description}</DocsDescription>
      </header>
      <DocsBody className="article-body">
        <Content components={{ ...components, Install, GuideLinks, IntegrationMark }} />
      </DocsBody>
    </DocsPage>
  );
}
