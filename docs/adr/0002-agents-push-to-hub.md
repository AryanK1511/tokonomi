# Agents Push to the Hub

Machines that run coding tools often sit behind NAT, home routers, or firewalls, and laptops go offline. So each agent opens an outbound HTTPS connection to the hub and pushes its **Unsynced Events**, and the hub never connects to agents. Only the hub needs a reachable address. To add a machine, you run a command from the hub UI that contains a one-time **Join Token**, and the agent trades that token for a per-machine **Machine Secret**. The hub stores raw token counts and prices them on read.

## Considered Options

- **Hub pulls from agents (HTTP):** Every agent would need an open inbound port, and laptops behind NAT could not be reached.
- **Hub pulls over SSH:** The hub would hold shell credentials for every machine, and the setup needs SSH access. It may come back later as a convenience that runs the same join command remotely.
- **Agents price events before sending:** A pricing update could not reprice history already stored on the hub, and different agent versions could disagree on prices.
