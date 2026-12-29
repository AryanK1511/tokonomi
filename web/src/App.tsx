import { InlineLoading, LoadingRows } from "@/components/ui/Loading";
import { useAuthStatusQuery } from "@/api/hub/auth";
import { SignIn } from "@/pages/SignIn";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { lazy, Suspense, useRef, useState } from "react";
import { BrowserRouter, Navigate, Route, Routes } from "react-router-dom";
import { useHubStream } from "@/api/hub/stream";
import { CatalogProvider } from "@/components/integrations/Catalog";
import { AppShell } from "@/components/layout/AppShell";
import { AnalyticsPage } from "@/pages/AnalyticsPage";
import { ProjectsPage, type ProjectState } from "@/pages/ProjectsPage";
import { MachinesPage } from "@/pages/MachinesPage";
import { SubscriptionsPage } from "@/pages/SubscriptionsPage";
import { OverviewPage } from "@/pages/OverviewPage";
import { SessionDetailPage } from "@/pages/SessionDetailPage";
import { SessionsPage } from "@/pages/SessionsPage";
const SettingsPage = lazy(async () => ({
  default: (await import("@/pages/SettingsPage")).SettingsPage,
}));

export function createAppQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: {
        retry: false,
        refetchOnWindowFocus: false,
        refetchOnReconnect: false,
        staleTime: 10_000,
      },
    },
  });
}

export function HubRoutes() {
  const auth = useAuthStatusQuery();
  if (auth.isError) return <SignIn retry={() => void auth.refetch()} />;
  if (!auth.data || auth.isFetching) {
    return (
      <main className="grid min-h-dvh place-content-center justify-items-center gap-4">
        <img width={40} height={40} src="/favicon.svg" alt="Tokonomi" />
        <InlineLoading label="Connecting to Hub" />
      </main>
    );
  }
  if (auth.data.status !== "signed_in") {
    return <SignIn key={auth.data.status} setup={auth.data.status === "setup_required"} />;
  }
  return <Dashboard />;
}

function Dashboard() {
  const stream = useHubStream();
  const projects = useRef<ProjectState | null>(null);

  return (
    <CatalogProvider>
      <AppShell stream={stream}>
        <Suspense
          fallback={
            <LoadingRows label="Loading dashboard" kind="settings" />
          }
        >
          <Routes>
            <Route path="/" element={<OverviewPage />} />
            <Route path="/subscriptions" element={<SubscriptionsPage />} />
            <Route path="/analytics" element={<AnalyticsPage />} />
            <Route path="/projects" element={<ProjectsPage memory={projects} />} />
            <Route path="/sessions" element={<SessionsPage />} />
            <Route path="/sessions/:machineId/:sessionId" element={<SessionDetailPage />} />
            <Route path="/machines" element={<MachinesPage />} />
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
    <QueryClientProvider client={queryClient}>
      <BrowserRouter>
        <HubRoutes />
      </BrowserRouter>
    </QueryClientProvider>
  );
}

export default App;
