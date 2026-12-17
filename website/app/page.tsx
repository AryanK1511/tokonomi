import Link from "next/link";
import { Brand, repo } from "@/components/brand";
import { pageMetadata, preview, site } from "@/lib/metadata";
import { Install } from "@/components/install";
import { Controls } from "@/components/controls";
import { DownloadActions, ReleaseLink } from "@/components/home/download";
import { Story } from "@/components/home/story";
import { Network } from "@/components/home/network";
import { TraceSearch } from "@/components/home/trace-search";
import "./home/site.css";
import "./home/tour.css";
import "./home/graph.css";
import "./home/sections.css";
import "./home/spike.css";
import "./home/network.css";
import "./home/trace-search.css";
import "./home/closing.css";
import "./home/static.css";

const description =
  "Track token usage, compare costs and investigate sessions across Claude Code, Codex, Gemini CLI and more with Tokonomi’s open-source, self-hosted dashboard.";

export const metadata = pageMetadata(
  "/",
  "Tokonomi — Self-hosted AI coding token and cost tracker",
  description,
);

const website = {
  "@context": "https://schema.org",
  "@type": "WebSite",
  name: "Tokonomi",
  url: `${site}/`,
  about: {
    "@type": "SoftwareSourceCode",
    name: "Tokonomi",
    description,
    image: preview.url,
    codeRepository: repo,
    license: `${repo}/blob/main/LICENSE`,
  },
};

function GitHub({ dark = false }: { dark?: boolean }) {
  return (
    <a
      className={`key github-link ${dark ? "outline-key" : ""}`}
      href={repo}
      aria-label="Tokonomi on GitHub"
    >
      <img width={17} height={17} alt="" src="/marks/github.svg" />
      <span>GitHub</span>
    </a>
  );
}

function Navigation() {
  return (
    <header id="mast">
      <nav className="site-nav" aria-label="Primary">
        <a href="#film" aria-label="Tokonomi home">
          <Brand />
        </a>
        <div className="links">
          <Link prefetch={false} href="/docs">
            Docs
          </Link>
          <Link prefetch={false} href="/docs/integrations">
            Integrations
          </Link>
          <a href="#demo">Demo</a>
        </div>
        <div className="nav-keys">
          <GitHub dark />
          <a href="#setup" className="key">
            <span aria-hidden>&gt;</span>Get started
          </a>
        </div>
      </nav>
    </header>
  );
}

function FAQ() {
  return (
    <section className="split" id="faq">
      <div>
        <h2>
          Running
          <br />
          Tokonomi<em>.</em>
        </h2>
        <p>What gets counted, stored and synced.</p>
        <Link prefetch={false} href="/docs" className="jump">
          Read the docs
        </Link>
      </div>
      <div>
        <details className="disclosure">
          <summary>Is API-equivalent value my bill?</summary>
          <div>
            It estimates usage at model rates. Missing prices can make the estimate partial.
            Reported charges only include amounts recorded by your tools.
            <br />
            <Link prefetch={false} className="jump" href="/docs/usage#understand-the-numbers">
              How pricing works
            </Link>
          </div>
        </details>
        <details className="disclosure">
          <summary>Can I keep conversations off the Hub?</summary>
          <div>
            Yes. Start the Hub with <code>tokonomi hub serve --no-scan</code> to review settings
            before importing. Traces may contain credentials. Disable trace capture in Privacy &amp;
            Storage and set <code>sync.traces</code> to <code>false</code> on remote Agents before
            syncing.
            <br />
            <Link prefetch={false} className="jump" href="/docs/privacy">
              Privacy and storage
            </Link>
          </div>
        </details>
        <details className="disclosure">
          <summary>Which tools can I connect?</summary>
          <div>
            Tokonomi reads local records from Claude Code, Codex, Antigravity, OpenCode, Gemini CLI
            and more. Trace support varies by tool. You can also map custom JSONL logs.
            <br />
            <Link prefetch={false} className="jump" href="/docs/integrations">
              See supported tools
            </Link>
          </div>
        </details>
        <details className="disclosure">
          <summary>Do I need a server?</summary>
          <div>
            You can run the Hub on your own computer and open the dashboard in your browser. To
            connect a remote Agent, give it a reachable HTTPS address for your Hub.
            <br />
            <Link prefetch={false} className="jump" href="/docs/machines">
              Connect a machine
            </Link>
          </div>
        </details>
      </div>
    </section>
  );
}

function Footer() {
  return (
    <footer>
      <div className="signature">
        <Brand />
        <small>© 2026 Fuse Labs Technologies Inc.</small>
      </div>
      <nav className="footer-links" aria-label="Footer">
        <a href={repo + "/blob/main/LICENSE"}>MIT License</a>
        <a href={repo + "/releases"}>Releases</a>
        <Link prefetch={false} href="/docs/privacy#website-analytics">
          Privacy
        </Link>
        <a href="/third-party-notices.txt">Credits</a>
      </nav>
      <div className="footer-actions">
        <GitHub />
      </div>
    </footer>
  );
}

export default function Home() {
  return (
    <div id="film">
      <script
        type="application/ld+json"
        dangerouslySetInnerHTML={{ __html: JSON.stringify(website).replace(/</g, "\\u003c") }}
      />
      <a className="skip" href="#investigate">
        Skip walkthrough
      </a>
      <Controls />
      <Navigation />
      <main id="main">
        <Story>
          <section id="pitch">
            <h1>
              Understand your <em>AI spend</em>
            </h1>
            <p>
              Tokonomi is a self-hosted dashboard for tracking token usage, comparing costs and
              investigating spikes across AI coding tools and machines.
            </p>
            <DownloadActions />
          </section>
        </Story>
        <div className="rest">
          <section className="split flip">
            <div id="network" className="visual">
              <Network />
            </div>
            <div>
              <h2>
                One view across <em>machines.</em>
              </h2>
              <p>
                Run an Agent on each machine. Search sessions from all your coding tools in one Hub
                you host.
              </p>
              <p>
                Agents send usage and eligible traces by default. You can turn off trace uploads
                before the first sync.
              </p>
              <Link prefetch={false} href="/docs/machines" className="jump">
                Connect a machine
              </Link>
            </div>
          </section>
          <TraceSearch />
          <FAQ />
          <section id="setup">
            <h2>
              Run Tokonomi <em>locally.</em>
            </h2>
            <p>Run the command in your terminal to install Tokonomi.</p>
            <Install />
            <ReleaseLink />
          </section>
        </div>
      </main>
      <Footer />
    </div>
  );
}
