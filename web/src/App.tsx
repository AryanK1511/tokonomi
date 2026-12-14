import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { lazy, Suspense, useState } from "react";
import { BrowserRouter, Navigate, Route, Routes } from "react-router-dom";
import { useHubStream } from "@/api/hub/stream";
import { CatalogProvider } from "@/components/integrations/Catalog";
import { AppShell } from "@/components/layout/AppShell";
import { ThemeProvider } from "@/lib/theme";
import { AttributionPage } from "@/pages/AttributionPage";
import { MachinesPage } from "@/pages/MachinesPage";
import { OverviewPage } from "@/pages/OverviewPage";
import { SessionDetailPage } from "@/pages/SessionDetailPage";
import { SessionsPage } from "@/pages/SessionsPage";
import { TracesPage } from "@/pages/TracesPage";

const IntegrationsPage = lazy(async () => ({
  default: (await import("@/pages/IntegrationsPage")).IntegrationsPage,
}));
const SettingsPage = lazy(async () => ({
  default: (await import("@/pages/SettingsPage")).SettingsPage,
}));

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
    <CatalogProvider>
      <AppShell stream={stream}>
        <Suspense
          fallback={
            <p role="status" className="text-xs text-[var(--text-secondary)]">
              Loading dashboard…
            </p>
          }
        >
          <Routes>
            <Route path="/" element={<OverviewPage />} />
            <Route path="/attribution" element={<AttributionPage />} />
            <Route path="/sessions" element={<SessionsPage />} />
            <Route path="/sessions/:machineId/:sessionId" element={<SessionDetailPage />} />
            <Route path="/traces" element={<TracesPage />} />
            <Route path="/machines" element={<MachinesPage />} />
            <Route path="/integrations" element={<IntegrationsPage />} />
            <Route path="/settings" element={<SettingsPage />} />
            <Route path="*" element={<Navigate to="/" replace />} />
          </Routes>
        </Suspense>
      </AppShell>
    </CatalogProvider>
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
