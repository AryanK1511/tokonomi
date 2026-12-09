# Tokonomi — Product Context

## What Tokonomi Is
**Tokonomi** (`tokonomi.sh`) is a self-hosted, open-source subscription ROI tracker for AI coding tools.

It answers one core question across all of your machines:
> **Am I getting my money's worth out of my AI coding subscriptions?**

Specifically, Tokonomi tracks your actual token consumption across AI coding tools, computes what that usage would have cost at standard API rates, and compares that **API-equivalent value** against your **monthly subscription price** (`API-equivalent $ ÷ plan price`).

## The Problem It Solves
Developers increasingly pay for multiple flat-rate AI coding subscriptions (Claude, OpenAI Codex, Antigravity, etc.) and work across multiple machines (work laptop, personal laptop, desktops, remote boxes).

* Flat-rate subscriptions hide what your usage is actually worth in real API dollars.
* Usage lives scattered across different machines and completely different local tool logs.
* Existing CLI counters only show a single machine at a time, miss subagents or hosted sessions, and disappear once a tool rotates or deletes old local logs.

## Who It's For
* Solo developers and power users paying for one or more AI coding subscriptions who want real visibility into utilization, model mix, caching efficiency, and ROI across machines.
* Privacy-conscious developers who want their usage analytics **self-hosted and local-first**—never uploading prompts, code, or OAuth tokens to a third-party SaaS.

## Core Experience
1. **Local-only log reading (no OAuth, no API keys required):** Tokonomi reads only the usage metadata already written locally by your coding tools—never your prompts or code content.
2. **Supported tools (v1):**
   * **Claude Code** (including subagents and prompt caching)
   * **OpenAI Codex** (including spawned and background review subagents)
   * **Antigravity** (both standalone CLI and Orca-hosted sessions, including thinking tokens)
3. **Multi-machine rollup:** Each machine quietly reports deduplicated usage events to your own self-hosted hub, giving you one unified view across all devices.
4. **Accurate API-equivalent pricing:** Accounts for input, output, thinking/reasoning tokens, cache reads, and 5-minute vs. 1-hour cache writes, with customizable plan prices, model aliases, and rate overrides.
5. **ROI dashboard & local CLI:**
   * Inspect usage locally on a single machine at any time.
   * View multi-machine trends, per-tool/per-model breakdowns, subagent rollups, and subscription ROI on a self-hosted web dashboard.
6. **Optional encrypted archive:** Opt-in long-term encrypted backup of usage records to your own object storage, without ever exposing plaintext data outside your devices and hub.

## Explicit Non-Goals
* **Not a proxy or interceptor:** Tokonomi never sits in the request path between your coding tool and the AI provider.
* **No OAuth or provider account linking:** It does not log into your Anthropic, OpenAI, or Google accounts.
* **No prompt or source-code collection:** Only token counts, model names, timestamps, and session/subagent metadata are tracked.
* **No historical archive backfill:** Usage tracking starts from active local logs once installed rather than decompressing legacy archives.
* **Not a hosted SaaS:** Self-hosted and open-source first.
