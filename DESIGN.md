# Tokonomi dashboard

Tokonomi is an investigation tool. Start with the question “Which sessions caused that spike?” Keep the chart in view when showing an interval's contributors. Preserve the selected scope when moving from a summary into a session and back.

## Visual language

The [Doop style guide](https://doop-server.aryankhurana.com/c/mDEWoEMNiM) supplies the type, palette and navigation proportions. `web/src/index.css` owns the tokens.

- Use the charcoal canvas and warm off-white text by default. The light theme uses cream paper and dark ink. Focus outlines and selection marks share one accent.
- Use the flat Gate mark in `#FF4925` on a transparent background. Keep the dashboard asset (`web/public/favicon.svg`) and the website asset (`website/app/icon.svg`) identical.
- Space Grotesk sets the page and section hierarchy. Use Geist for controls, descriptions and conversation text. Use IBM Plex Mono for navigation, identifiers and tabular figures. Serve all three locally.
- Use a 224px navigation rail, aligned page titles, fine rules and open sections. Collapse navigation on narrow screens. Keep the chart legible and put overflow on individual tables or code blocks.
- Preserve integration colors and local artwork. Label series in text and differentiate conflicting chart colors. A name or status must be readable without relying on color or hover.

## Working with data

Each report shows its scope. Apply the same range and filters to usage, estimates and reported charges. Mark gaps in pricing and capture, keep unknown amounts distinct from free usage and retain the underlying numbers when rounding for display. A selected interval, loading state or error must never leave the previous interval's totals on screen.
