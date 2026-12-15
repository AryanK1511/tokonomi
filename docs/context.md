# Tokonomi product context

Tokonomi helps developers understand their AI coding activity across the machines they use. The central question is **which sessions caused a spike, and what happened in them?**

## What a developer can do

- Identify a change in token usage or API-equivalent value, narrow the time range, then inspect the contributing sessions and their subagents.
- Look up a word from a prompt, reply or tool result and return to the matching turn in a captured trace. A session without a trace still contributes to analytics.
- Compare projects, machines, tools, providers and models. A tool such as OpenCode can use several providers in one session. A model name alone cannot establish a provider or a billing method.
- Review recorded charges, estimated API spend and monthly subscription ROI. The Hub applies one set of subscription mappings to combined usage. Excluding a plan from ROI keeps its activity visible.

## Scope of v1

A single Hub watches its host by default. Standalone Agents on enrolled remote machines push eligible local activity to it. Offline collection continues on each machine. The Hub serves a read-only view of coding activity plus controls for enrollment, collection, pricing and trace deletion. Prompts, agent execution and session control stay in the original coding tool.

The source of truth for usage is the supported log on each machine. API-billed work counts when a coding tool records it. Managed cloud imports, provider sign-in, standalone API monitoring, proxying and payment history are outside v1.

**Traces are sensitive.** Usage collection, Trace capture and both sync options are on by default. Only an enrolled standalone Agent uploads data, including eligible history. Usage records hold counters and metadata. Tokonomi preserves Trace content without redaction. Secrets in a transcript can reach the compressed Trace Archive and the Hub's SQLite full-text index. [Setup and privacy controls](../README.md#control-local-data-and-sync) explain how to narrow collection before scanning or enrolling.

## Where a change belongs

| Responsibility | Owner | Contract |
| --- | --- | --- |
| Shared types, policies, pricing and reporting time | [core](../crates/core/src) | [Config](../spec/config.md) and [collection](../spec/collection.md) |
| Tool manifests, readers and source defaults | [integrations](../crates/integrations/src/README.md) | [Collection](../spec/collection.md) |
| SQLite, migrations, archive metadata and search | [store](../crates/store/src) | [Store](../spec/store.md) |
| Scanning, watching, trace capture and sync | [agent](../crates/agent/src) | [Agent](../spec/agent.md) |
| Commands, service startup and local reports | [cli](../crates/cli/src) | [Collection](../spec/collection.md), [Agent](../spec/agent.md) and [Hub](../spec/hub.md) |
| HTTP, enrollment, reports and embedded assets | [hub](../crates/hub/src) | [Hub](../spec/hub.md) |
| Dashboard interactions and resource hooks | [web](../web/src) | [Web](../spec/web.md) |

Use the [glossary](../GLOSSARY.md) for domain terms. The [architecture decisions](adr/) record why Tokonomi uses one local store, outbound sync and a Hub with embedded collection.
