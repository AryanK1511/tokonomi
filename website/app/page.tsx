import Link from "next/link";
import { ArrowDown, ArrowRight, ArrowUpRight } from "lucide-react";
import { ActivityArt } from "@/components/activity-art";
import { Brand, repo } from "@/components/brand";
import { Controls } from "@/components/controls";
import { Demo } from "@/components/demo";
import { Install } from "@/components/install";

export default function Home() {
  return (
    <div className="site">
      <a className="skip" href="#main">Skip to content</a>
      <header>
        <div className="wrap top">
          <Link href="/" aria-label="Tokonomi home"><Brand /></Link>
          <nav aria-label="Primary">
            <Link href="/docs">Docs</Link>
            <Link href="/docs/integrations">Integrations</Link>
            <a href="#demo">Demo</a>
            <a href={repo}>GitHub <ArrowUpRight size={14} /></a>
          </nav>
          <Controls />
        </div>
      </header>
      <main id="main" className="wrap">
        <section className="intro">
          <ActivityArt />
          <div className="pitch">
            <h1>Where did your<br />tokens go<span>?</span></h1>
            <p>See which AI coding sessions drove a spike in usage. Track tokens and costs across tools and machines in one self-hosted dashboard.</p>
            <Install />
            <div className="actions">
              <Link href="/docs">Get started <ArrowRight size={16} /></Link>
              <a href="#demo">Try the demo <ArrowDown size={16} /></a>
            </div>
          </div>
        </section>
        <div className="tools">
          {Object.entries({ claude_code: "Claude Code", codex: "Codex", antigravity: "Antigravity", opencode: "OpenCode", gemini_cli: "Gemini CLI" }).map(([id, name]) => (
            <span key={id}><img width={22} height={22} src={`/tools/${id}.png`} alt="" />{name}</span>
          ))}
          <Link href="/docs/integrations">All integrations <ArrowRight size={15} /></Link>
        </div>
        <Demo />
        <section className="guides">
          <h2>Running Tokonomi</h2>
          <div>
            <Link href="/docs/usage">Understand tokens and charges <ArrowRight /></Link>
            <Link href="/docs/privacy">Control what gets captured <ArrowRight /></Link>
            <Link href="/docs/machines">Connect a remote machine <ArrowRight /></Link>
          </div>
        </section>
      </main>
      <footer className="wrap">
        <Brand />
        <a href={`${repo}/blob/main/LICENSE`}>MIT License</a>
        <a href={`${repo}/releases`}>Releases</a>
        <Link href="/docs/privacy#website-analytics">Privacy</Link>
        <a href="/third-party-notices.txt">Credits</a>
      </footer>
    </div>
  );
}
