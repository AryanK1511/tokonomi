import { useEffect, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { isDemoMode } from "./client";
import type { HubStreamEvent } from "./types";

export type StreamStatus = "connected" | "connecting" | "offline" | "demo";

export interface HubStreamState {
  status: StreamStatus;
  lastEventAt: string | null;
  lastEventType: HubStreamEvent["type"] | null;
}

export function useHubStream(demoEnabled: boolean): HubStreamState {
  const queryClient = useQueryClient();
  const [state, setState] = useState<HubStreamState>(() => ({
    status: demoEnabled ? "demo" : "connecting",
    lastEventAt: demoEnabled ? new Date().toISOString() : null,
    lastEventType: demoEnabled ? "ping" : null,
  }));

  useEffect(() => {
    if (demoEnabled || isDemoMode()) {
      setState({
        status: "demo",
        lastEventAt: new Date().toISOString(),
        lastEventType: "ping",
      });
      const interval = window.setInterval(() => {
        setState({
          status: "demo",
          lastEventAt: new Date().toISOString(),
          lastEventType: "machine_heartbeat",
        });
      }, 15_000);
      return () => window.clearInterval(interval);
    }

    if (typeof window === "undefined" || typeof window.EventSource === "undefined") {
      setState((prev) => ({ ...prev, status: "offline" }));
      return;
    }

    setState((prev) => ({ ...prev, status: "connecting" }));
    const source = new EventSource("/api/v1/stream");

    source.onopen = () => {
      setState((prev) => ({
        ...prev,
        status: "connected",
        lastEventAt: new Date().toISOString(),
      }));
    };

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

      if (eventType === "usage_updated") {
        void queryClient.invalidateQueries({ queryKey: ["overview"] });
        void queryClient.invalidateQueries({ queryKey: ["attribution"] });
        void queryClient.invalidateQueries({ queryKey: ["sessions"] });
      } else if (eventType === "machine_heartbeat") {
        void queryClient.invalidateQueries({ queryKey: ["machines"] });
        void queryClient.invalidateQueries({ queryKey: ["overview"] });
      } else if (eventType === "config_changed") {
        void queryClient.invalidateQueries({ queryKey: ["config"] });
      }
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
    source.addEventListener("ping", (e) =>
      handleEvent(e as MessageEvent<string>, "ping"),
    );

    source.onerror = () => {
      setState((prev) => ({
        ...prev,
        status: source.readyState === EventSource.CLOSED ? "offline" : "connecting",
      }));
    };

    return () => {
      source.close();
    };
  }, [demoEnabled, queryClient]);

  return state;
}
