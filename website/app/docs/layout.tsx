import { DocsLayout } from "fumadocs-ui/layouts/docs";
import { Brand, repo } from "@/components/brand";
import { source } from "@/source";
import "./docs.css";

export default function Layout({ children }: { children: React.ReactNode }) {
  return (
    <DocsLayout
      tree={source.getPageTree()}
      nav={{ title: <Brand />, url: "/" }}
      themeSwitch={{ enabled: false }}
      sidebar={{
        banner: <div className="guide-label">Documentation</div>,
        footer: (
          <a className="docs-repository" href={repo}>
            <img src="/marks/github.svg" alt="" width={17} height={17} />
            Tokonomi on GitHub
          </a>
        ),
      }}
    >
      {children}
    </DocsLayout>
  );
}
