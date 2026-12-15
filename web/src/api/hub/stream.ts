import { checkAccess } from "./client";
import { useEffect, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { hubKeys } from "./keys";
import type { HubStreamEvent } from "./generated/HubStreamEvent";

export type StreamStatus = "connected" | "connecting" | "offline";

export interface HubStreamState {
  status: StreamStatus;
  lastEventAt: string | null;
  lastEventType: HubStreamEvent["type"] | null;
}

export function useHubStream(): HubStreamState {
  const queryClient = useQueryClient();
  const [state, setState] = useState<HubStreamState>({
    status: "connecting",
    lastEventAt: null,
    lastEventType: null,
  });

  useEffect(() => {
    if (typeof window === "undefined" || typeof window.EventSource === "undefined") {
      setState((prev) => ({ ...prev, status: "offline" }));
      return;
    }

    const handleEvent = (raw: MessageEvent<string>, fallbackType: HubStreamEvent["type"]) => {
      let parsed: HubStreamEvent | null = null;
      try {
        parsed = JSON.parse(raw.data) as HubStreamEvent;
      } catch {
        parsed = { type: fallbackType, timestamp: new Date().toISOString() };
      }

      const eventType = parsed.type ?? fallbackType;
      setState({
        status: "connected",
        lastEventAt: parsed.timestamp ?? new Date().toISOString(),
        lastEventType: eventType,
      });

      if (eventType === "usage_updated" || eventType === "machine_heartbeat") {
        void queryClient.invalidateQueries({ queryKey: hubKeys.progress() });
      }
      if (eventType === "usage_updated") {
        void queryClient.invalidateQueries({ queryKey: hubKeys.overview() });
        void queryClient.invalidateQueries({ queryKey: hubKeys.attribution() });
        void queryClient.invalidateQueries({ queryKey: hubKeys.sessions() });
        void queryClient.invalidateQueries({ queryKey: hubKeys.sessionDetail() });
        void queryClient.invalidateQueries({ queryKey: hubKeys.traceSession() });
        void queryClient.invalidateQueries({ queryKey: hubKeys.machines() });
        void queryClient.invalidateQueries({ queryKey: hubKeys.integrations() });
      } else if (eventType === "machine_heartbeat") {
        void queryClient.invalidateQueries({ queryKey: hubKeys.integrations() });
        void queryClient.invalidateQueries({ queryKey: hubKeys.machines() });
        void queryClient.invalidateQueries({ queryKey: hubKeys.overview() });
      } else if (eventType === "config_changed") {
        for (const key of [
          hubKeys.config,
          hubKeys.integrations,
          hubKeys.integration,
          hubKeys.overview,
          hubKeys.attribution,
          hubKeys.sessions,
          hubKeys.sessionDetail,
          hubKeys.machines,
        ]) {
          void queryClient.invalidateQueries({ queryKey: key() });
        }
      }
    };

    const connect = (resume: boolean) => {
      const source = new EventSource("/api/v1/stream");

      source.onopen = () => {
        if (resume) void queryClient.invalidateQueries({ queryKey: hubKeys.all });
        setState((prev) => ({
          ...prev,
          status: "connected",
          lastEventAt: new Date().toISOString(),
        }));
      };

      source.onmessage = (e) => handleEvent(e, "usage_updated");
      source.addEventListener("usage_updated", (e) =>
        handleEvent(e as MessageEvent<string>, "usage_updated"),
      );
      source.addEventListener("machine_heartbeat", (e) =>
        handleEvent(e as MessageEvent<string>, "machine_heartbeat"),
      );
      source.addEventListener("config_changed", (e) =>
        handleEvent(e as MessageEvent<string>, "config_changed"),
      );
      source.addEventListener("ping", (e) => handleEvent(e as MessageEvent<string>, "ping"));

      source.onerror = () => {
        window.dispatchEvent(new Event(checkAccess));
        setState((prev) => ({
          ...prev,
          status: source.readyState === EventSource.CLOSED ? "offline" : "connecting",
        }));
      };

      return source;
    };

    // Hidden tabs would otherwise occupy the browser's per-origin HTTP/1.1 connections.
    let source = document.hidden ? null : connect(false);
    const onVisibilityChange = () => {
      if (document.hidden) {
        source?.close();
        source = null;
        setState((prev) => ({ ...prev, status: "connecting" }));
      } else if (!source) {
        source = connect(true);
      }
    };

    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      document.removeEventListener("visibilitychange", onVisibilityChange);
      source?.close();
    };
  }, [queryClient]);

  return state;
}
