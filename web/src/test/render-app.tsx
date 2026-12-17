import { render } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { createAppQueryClient, HubRoutes } from "@/App";

export function renderAppAt(initialRoute: string) {
  const queryClient = createAppQueryClient();
  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[initialRoute]}>
        <HubRoutes />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}
