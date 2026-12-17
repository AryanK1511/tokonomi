import { notFound } from "next/navigation";
import { DocsPage, DocsBody, DocsDescription, DocsTitle } from "fumadocs-ui/layouts/docs/page";
import components from "fumadocs-ui/mdx";
import { source } from "@/source";
import { Install } from "@/components/install";

type Props = { params: Promise<{ slug?: string[] }> };

export function generateStaticParams() {
  return source.getPages().map(({ slugs }) => ({ slug: slugs }));
}

async function getDoc({ params }: Props) {
  const page = source.getPage((await params).slug);
  if (!page) notFound();
  return page.data;
}

export async function generateMetadata(props: Props) {
  const { title, description } = await getDoc(props);
  return { title, description };
}

export default async function Page(props: Props) {
  const { title, description, toc, body: Content } = await getDoc(props);
  return (
    <DocsPage toc={toc}>
      <DocsTitle>{title}</DocsTitle>
      <DocsDescription>{description}</DocsDescription>
      <DocsBody><Content components={{ ...components, Install }} /></DocsBody>
    </DocsPage>
  );
}
