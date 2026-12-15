# Agents Push to the Hub

An enrolled standalone **Agent** opens outbound connections to the **Hub** and pushes eligible **Unsynced Events** and **Unsynced Chunks**. Only the Hub needs a reachable address. A laptop can collect offline and send pending history when it reconnects.

The Agent exchanges a one-time **Join Token** for a revocable **Machine Secret**. The Hub stores usage counters and recorded charges, then prices the usage on read. See [enrollment and sync settings](../../README.md#add-a-remote-machine).

## Considered Options

- **Hub pulls from agents (HTTP):** Every agent would need an open inbound port, and laptops behind NAT could not be reached.
- **Hub pulls over SSH:** The hub would hold shell credentials for every machine, and the setup needs SSH access. It may come back later as a convenience that runs the same join command remotely.
- **Agents price events before sending:** A pricing update could not reprice history already stored on the hub, and different agent versions could disagree on prices.
