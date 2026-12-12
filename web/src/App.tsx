import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { useState } from "react";
import { BrowserRouter, Navigate, Route, Routes } from "react-router-dom";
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

export function HubRoutes() {
  const stream = useHubStream();

  return (
    <AppShell stream={stream}>
      <Routes>
        <Route
          path="/"
          element={<OverviewPage />}
        />
        <Route
          path="/attribution"
          element={<AttributionPage />}
        />
        <Route
          path="/sessions"
          element={<SessionsPage />}
        />
        <Route
          path="/sessions/:machineId/:sessionId"
          element={<SessionDetailPage />}
        />
        <Route
          path="/traces"
          element={<TracesPage />}
        />
        <Route
          path="/machines"
          element={<MachinesPage />}
        />
        <Route
          path="/settings"
          element={<SettingsPage />}
        />
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </AppShell>
  );
}

export function App() {
  const [queryClient] = useState(createAppQueryClient);
  return (
    <ThemeProvider>
      <QueryClientProvider client={queryClient}>
        <BrowserRouter>
          <HubRoutes />
        </BrowserRouter>
      </QueryClientProvider>
    </ThemeProvider>
  );
}

export default App;
