import { DocsLayout } from "fumadocs-ui/layouts/docs";
import { Brand, repo } from "@/components/brand";
import { source } from "@/source";

export default function Layout({ children }: { children: React.ReactNode }) {
  return (
    <DocsLayout tree={source.getPageTree()} nav={{ title: <Brand /> }} githubUrl={repo} themeSwitch={{ enabled: false }}>
      {children}
    </DocsLayout>
  );
}
