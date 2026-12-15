# Preserve Trace content through capture and sync

Tokonomi preserves the bytes selected by the existing Trace chunking and database export rules so developers can inspect the original conversation on either Machine. This means credentials in a transcript can reach the Trace Archive and the Hub’s search index, even with credential filtering in diagnostics and usage metadata.

## Considered Options

- Redacting at capture and applying stricter patterns at upload could change the conversation twice and leave the Hub with different bytes from the Agent. [Issue #48](https://github.com/AryanK1511/tokonomi/issues/48) tracks future redaction work.
