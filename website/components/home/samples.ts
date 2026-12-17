export const tools = [
  { id: "claude_code", name: "Claude Code", wide: [11, 48], compact: [18, 30], size: 1.18 },
  { id: "codex", name: "Codex", wide: [89, 50], compact: [80, 69], size: 0.94 },
  { id: "antigravity", name: "Antigravity", wide: [42, 87], compact: [36, 84], size: 1.12 },
  { id: "opencode", name: "OpenCode", wide: [28, 72], compact: [18, 66], size: 0.93 },
  { id: "gemini_cli", name: "Gemini CLI", wide: [51, 14], compact: [54, 20], size: 1.02 },
  { id: "muse_code", name: "Muse Code", wide: [18, 87], compact: [11, 89], size: 0.77 },
  { id: "grok_build", name: "Grok Build", wide: [7, 74], compact: [32, 74], size: 0.67 },
  { id: "copilot_cli", name: "Copilot CLI", wide: [38, 26], compact: [34, 19], size: 0.87 },
  { id: "pi", name: "Pi", wide: [81, 29], compact: [65, 32], size: 0.52 },
  { id: "openclaw", name: "OpenClaw", wide: [92, 16], compact: [88, 10], size: 0.82 },
  { id: "qwen_code", name: "Qwen Code", wide: [20, 27], compact: [12, 11], size: 0.82 },
  { id: "kimi_code", name: "Kimi Code", wide: [28, 10], compact: [35, 6], size: 0.61 },
  { id: "amp", name: "Amp", wide: [72, 12], compact: [80, 26], size: 0.8 },
  { id: "cline", name: "Cline", wide: [63, 25], compact: [47, 33], size: 0.66 },
  { id: "roo_code", name: "Roo Code", wide: [55, 74], compact: [55, 69], size: 0.94 },
  { id: "kilo_code", name: "Kilo Code", wide: [76, 72], compact: [84, 88], size: 0.64 },
  { id: "goose", name: "Goose", wide: [7, 14], compact: [66, 7], size: 0.65 },
  { id: "hermes", name: "Hermes Agent", wide: [91, 84], compact: [53, 94], size: 0.73 },
  { id: "warp", name: "Warp", wide: [66, 87], compact: [64, 81], size: 0.68 },
] as const;
export const examples = [
  [
    [
      "Map search routes",
      "Where does search start?",
      "The search handler calls the product index, then filters unavailable items.",
    ],
    [
      "Parse webhook IDs",
      "Which ID survives a retry?",
      "The event ID stays the same. The delivery ID changes on every attempt.",
    ],
    [
      "Audit form labels",
      "Which inputs lack labels?",
      "The postal code and unit fields only have placeholders. I added visible labels.",
    ],
  ],
  [
    [
      "Profile slow queries",
      "Why do empty searches take so long?",
      "They scan every product. I added a fast path for empty queries.",
    ],
    [
      "Replay failed events",
      "Can we replay yesterday’s failures?",
      "I replayed 48 events against the test database. Three failed signature checks.",
    ],
    [
      "Check dark mode",
      "Where is contrast low?",
      "The inactive filter text blends into the background. I switched it to the secondary text color.",
    ],
  ],
  [
    [
      "Tune autocomplete",
      "Can we skip single letters?",
      "The client now waits for two characters before sending a request.",
    ],
    [
      "Verify signatures",
      "What broke the signature checks?",
      "The handler parsed the JSON before verification. It now checks the original request bytes.",
    ],
    [
      "Fix stale totals",
      "Why does the cart show an old total?",
      "The badge kept a separate count. It now reads the same cart state as checkout.",
    ],
  ],
  [
    [
      "Rebuild test fixtures",
      "Can we reproduce the slow queries locally?",
      "I generated 10,000 products and replayed the slowest searches against them.",
    ],
    [
      "Add retry coverage",
      "Test a timeout after payment.",
      "The new test drops the response after the charge and retries with the same key.",
    ],
    [
      "Trace layout shifts",
      "What moves when images load?",
      "Product tiles lacked image dimensions. I reserved space for each thumbnail.",
    ],
  ],
  [
    [
      "Compare index plans",
      "Which index helps prefix queries?",
      "The prefix index cuts the sample scan from 8,200 rows to 64.",
    ],
    [
      "Check queue ordering",
      "Can two workers take the same job?",
      "Both workers saw the job before the update. I made the claim atomic.",
    ],
    [
      "Repair focus rings",
      "Where did the focus ring go?",
      "A reset removed outlines. I restored keyboard focus styles on checkout controls.",
    ],
  ],
  [
    [
      "Normalize accents",
      "Can café match cafe?",
      "I normalized both the indexed text and query. The accent tests now pass.",
    ],
    [
      "Handle late retries",
      "What happens after a timeout?",
      "The worker now checks the event record before scheduling another attempt.",
    ],
    [
      "Trim unused icons",
      "Why is the icon bundle so large?",
      "A barrel import pulled in the whole set. I switched the toolbar to direct imports.",
    ],
  ],
  [
    [
      "Fix empty results",
      "Why is the empty state flashing?",
      "The component briefly treated loading as zero matches. It now waits for the result.",
    ],
    [
      "Test queue backoff",
      "Verify the retry delays.",
      "The test clock recorded retries at one, two and four seconds.",
    ],
    [
      "Review button states",
      "Can users submit twice?",
      "I disabled the submit action while the request is pending.",
    ],
  ],
  [
    [
      "Benchmark ranking",
      "Compare all ranking configurations.",
      "I replayed the query set against six configurations. The top three results agreed on 94% of searches.",
    ],
    [
      "Replay checkout logs",
      "Where do orders get stuck?",
      "I traced 240 events. Seven waited for a payment callback that never arrived.",
    ],
    [
      "Audit checkout flow",
      "Can a screen reader finish checkout?",
      "I added a live error summary and moved focus to the first invalid field.",
    ],
  ],
  [
    [
      "Reindex the catalog",
      "Test the rebuild on a full snapshot.",
      "I built a parallel index and checked every category against the current catalog.",
    ],
    [
      "Deduplicate callbacks",
      "Why do we receive two callbacks?",
      "The provider retries on slow responses. The handler now skips completed events.",
    ],
    [
      "Test narrow layouts",
      "Does checkout fit at 320 pixels?",
      "The payment row overflowed. Its fields now stack at narrow widths.",
    ],
  ],
  [
    [
      "Trace ranking drift",
      "Why did the top result change?",
      "The new index weights exact matches twice. I removed the duplicate boost.",
    ],
    [
      "Load test the queue",
      "Find the first bottleneck.",
      "The connection pool filled at 24 workers. I capped concurrency and reran the load test.",
    ],
    [
      "Fix scroll restoration",
      "Why does Back jump to the top?",
      "The list mounted after navigation. I restored its position once the results loaded.",
    ],
  ],
  [
    [
      "Validate search aliases",
      "Are both indexes ready for the switch?",
      "The aliases resolve correctly. I compared the document counts and sampled recent updates.",
    ],
    [
      "Harden event writes",
      "Can a failed write leave a partial order?",
      "I moved the event insert and order update into one transaction.",
    ],
    [
      "Check address errors",
      "Are invalid postal codes announced?",
      "The error now points to the field and is read when validation fails.",
    ],
  ],
  [
    [
      "Migrate the search index",
      "Can we switch search indexes without downtime?",
      "I built a second index and replayed the fixtures against both. All 320 searches returned the same results.",
    ],
    [
      "Fix duplicate webhooks",
      "Why does a retry create two orders?",
      "Both requests read the order before either transaction commits. I added a unique key on the event ID and a concurrent retry test.",
    ],
    [
      "Review keyboard navigation",
      "Check the focus order in the checkout form.",
      "The address picker skipped the postal code. I removed its custom tab order and verified the flow using the keyboard.",
    ],
  ],
  [
    [
      "Verify the cutover",
      "Did the new index miss any writes?",
      "I compared both change logs after the switch and found no missing documents.",
    ],
    [
      "Stress test retries",
      "Can simultaneous retries still create duplicates?",
      "I ran 500 concurrent requests with the same event ID. Only one order was saved.",
    ],
    [
      "Retest keyboard flow",
      "Can I complete checkout without a mouse?",
      "The full flow passed. Focus returns to the address field after the dialog closes.",
    ],
  ],
  [
    [
      "Clean up old indexes",
      "Which indexes can we retire?",
      "No traffic reached the old alias during the observation window. I documented the rollback window.",
    ],
    [
      "Check refund events",
      "Can a refund be recorded twice?",
      "I applied the same event key check to refunds and replayed duplicate fixtures.",
    ],
    [
      "Profile page rendering",
      "What delays the order summary?",
      "The summary waited on product images. It now renders as soon as order data arrives.",
    ],
  ],
];
export const samples = [
  {
    tool: "Codex",
    title: "Fix duplicate webhooks",
    date: "Dec 13",
    machine: "MacBook Pro",
    lines: [
      ["You", "", "14:06", "Why does a retry create two orders?"],
      [
        "edit_file",
        "db/orders.sql",
        "14:07",
        "+ CREATE UNIQUE INDEX orders_event_id_key\n+ ON orders (event_id);",
      ],
      ["run_command", "orders.test.ts", "14:08", "PASS  concurrent retries create one order"],
      [
        "Codex",
        "",
        "14:09",
        "Both requests read the order before either transaction commits. I added a unique key on the event ID and a concurrent retry test.",
      ],
    ],
  },
  {
    tool: "Claude Code",
    title: "Serve the web app",
    date: "Dec 11",
    machine: "MacBook Pro",
    lines: [
      ["You", "", "09:22", "Keep API routes out of the web app fallback."],
      [
        "write_file",
        "resolve_asset",
        "09:23",
        "if is_api_path(normalized) {\n    return AssetLookup::NotFound;\n}\nresolve_or_fallback(source, normalized, if_none_match)",
      ],
      ["run_command", "cargo nextest", "09:24", "PASS  excludes_api_paths_from_spa"],
      [
        "Claude Code",
        "",
        "09:25",
        "API routes now return 404. App URLs still resolve to the web interface.",
      ],
    ],
  },
  {
    tool: "Antigravity",
    title: "Handle stale settings",
    date: "Dec 10",
    machine: "Mac Studio",
    lines: [
      ["You", "", "11:36", "What if someone else saved these settings first?"],
      [
        "write_file",
        "settings.ts",
        "11:37",
        "if (res.status === 409) {\n  throw new ConfigConflictError(await res.json());\n}",
      ],
      ["run_command", "settings.test.ts", "11:38", "PASS  preserves unsaved changes"],
      [
        "Antigravity",
        "",
        "11:39",
        "The server returns 409 Conflict for a stale revision. The editor keeps your changes while you review the newer version.",
      ],
    ],
  },
];
