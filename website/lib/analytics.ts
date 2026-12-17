import posthog from "posthog-js";

let analytics: typeof posthog | undefined;

export function startAnalytics() {
  const token = process.env.NEXT_PUBLIC_POSTHOG_PROJECT_TOKEN;
  const host = process.env.NEXT_PUBLIC_POSTHOG_HOST;
  if (!token || !host || navigator.doNotTrack === "1") return;
  if ("globalPrivacyControl" in navigator && navigator.globalPrivacyControl) return;

  analytics = posthog.init(token, {
    api_host: host,
    defaults: "2026-08-30",
    persistence: "memory",
    disable_persistence: true,
    person_profiles: "never",
    autocapture: false,
    capture_pageview: "history_change",
    capture_pageleave: true,
    disable_session_recording: true,
    disable_surveys: true,
    disable_external_dependency_loading: true,
    advanced_disable_flags: true,
    capture_performance: false,
    capture_exceptions: false,
    capture_heatmaps: false,
    capture_dead_clicks: false,
    rageclick: false,
    save_campaign_params: false,
    before_send(event) {
      if (!event) return null;
      // PostHog also copies campaign parameters into session-entry properties.
      const props = event.properties;
      for (const key of Object.keys(props)) {
        if (key.startsWith("$session_entry_") || key.startsWith("$initial_")) {
          delete props[key];
        }
      }
      if (typeof props.$current_url === "string") {
        props.$current_url = props.$current_url.split(/[?#]/, 1)[0];
      }
      if (typeof props.$referrer === "string" && URL.canParse(props.$referrer)) {
        props.$referrer = new URL(props.$referrer).origin;
      }
      return event;
    },
  });
}

export function trackInstallCopy(platform: string, version: string) {
  analytics?.capture("install_command_copied", { platform, version });
}

export function trackDemoSession(tool: string) {
  analytics?.capture("demo_session_opened", { tool });
}
