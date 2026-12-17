# Identify local sessions by title

From the repository root run

    (umask 077 && python3 scripts/session-names.py > session-names.json)

In Sessions choose **Load session names** and select the export. Treat the file as sensitive and delete it after use. Navigate away or clear names to discard the in-memory copy. Repeat to refresh titles.

The exporter reads the Codex thread index and Claude Code project logs. It uses only explicit title records, preferring custom titles. Generated titles can themselves contain private details. No trace capture is needed. Remote sessions and untitled sessions retain IDs. Hover a title for its ID. Searching still uses the Hub index.
