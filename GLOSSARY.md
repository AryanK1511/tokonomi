# Tokonomi

Tokonomi tracks token usage from local AI coding tool logs and prices it at API rates to measure subscription ROI across machines.

## Language

**Usage Event**:
One deduplicated record of tokens consumed by a single model response, identified by a deterministic event ID.
_Avoid_: Log line, request

**Source Cursor**:
The saved read position (byte offset, row index, and parser checkpoint) for one tool log file or database.
_Avoid_: Offset, bookmark

**Local Store**:
The SQLite database on one machine that holds deduplicated **Usage Events** and **Source Cursors**.
_Avoid_: Local queue, local SQLite queue

**Unsynced Event**:
A **Usage Event** in the **Local Store** that the hub has not yet received at its current token counts.
_Avoid_: Unsent event, pending event
