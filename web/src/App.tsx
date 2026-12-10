import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { useCallback, useState } from "react";
import { BrowserRouter, Navigate, Route, Routes } from "react-router-dom";
import { isDemoMode, setDemoMode } from "@/api/client";
import { useHubStream } from "@/api/stream";
import { AppShell } from "@/components/layout/AppShell";
import { ThemeProvider } from "@/lib/theme";
import { AttributionPage } from "@/pages/AttributionPage";
import { MachinesPage } from "@/pages/MachinesPage";
import { OverviewPage } from "@/pages/OverviewPage";
import { SessionDetailPage } from "@/pages/SessionDetailPage";
import { SessionsPage } from "@/pages/SessionsPage";
import { SettingsPage } from "@/pages/SettingsPage";
import { TracesPage } from "@/pages/TracesPage";

export function createAppQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: {
        retry: false,
        refetchOnWindowFocus: false,
        staleTime: 10_000,
      },
    },
  });
}

export function HubRoutes({
  demoMode,
  onToggleDemoMode,
  onEnableDemo,
}: {
  demoMode: boolean;
  onToggleDemoMode: () => void;
  onEnableDemo: () => void;
}) {
  const stream = useHubStream(demoMode);

  return (
    <AppShell
      stream={stream}
      demoMode={demoMode}
      onToggleDemoMode={onToggleDemoMode}
    >
      <Routes>
        <Route
          path="/"
          element={<OverviewPage demoMode={demoMode} onEnableDemo={onEnableDemo} />}
        />
        <Route
          path="/attribution"
          element={
            <AttributionPage demoMode={demoMode} onEnableDemo={onEnableDemo} />
          }
        />
        <Route
          path="/sessions"
          element={<SessionsPage demoMode={demoMode} onEnableDemo={onEnableDemo} />}
        />
        <Route
          path="/sessions/:machineId/:sessionId"
          element={
            <SessionDetailPage demoMode={demoMode} onEnableDemo={onEnableDemo} />
          }
        />
        <Route
          path="/traces"
          element={<TracesPage demoMode={demoMode} onEnableDemo={onEnableDemo} />}
        />
        <Route
          path="/machines"
          element={<MachinesPage demoMode={demoMode} onEnableDemo={onEnableDemo} />}
        />
        <Route
          path="/settings"
          element={<SettingsPage demoMode={demoMode} onEnableDemo={onEnableDemo} />}
        />
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </AppShell>
  );
}

export function App() {
  const [queryClient] = useState(createAppQueryClient);
  const [demoMode, setDemoState] = useState<boolean>(() => isDemoMode());

  const handleToggleDemo = useCallback(() => {
    setDemoState((prev) => {
      const next = !prev;
      setDemoMode(next);
      void queryClient.invalidateQueries();
      return next;
    });
  }, [queryClient]);

  const handleEnableDemo = useCallback(() => {
    setDemoMode(true);
    setDemoState(true);
    void queryClient.invalidateQueries();
  }, [queryClient]);

  return (
    <ThemeProvider>
      <QueryClientProvider client={queryClient}>
        <BrowserRouter>
          <HubRoutes
            demoMode={demoMode}
            onToggleDemoMode={handleToggleDemo}
            onEnableDemo={handleEnableDemo}
          />
        </BrowserRouter>
      </QueryClientProvider>
    </ThemeProvider>
  );
}

export default App;
