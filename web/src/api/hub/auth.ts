import { useEffect } from "react";
import { useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { HttpError } from "../http";
import { checkAccess, hubFetch, sendJson, signedOut } from "./client";
import { hubKeys } from "./keys";
import type { AuthStatus } from "./generated/AuthStatus";
import type { BrowserList } from "./generated/BrowserList";
import type { OwnerAccount } from "./generated/OwnerAccount";

export type { AuthStatus, BrowserList, OwnerAccount };
export type { BrowserInfo } from "./generated/BrowserInfo";

type Credentials = { email: string; password: string };
type Setup = Credentials & { setup_code: string; name: string };
export type AccountEdit = {
  name?: string;
  email?: string;
  current_password?: string;
  password?: string;
};

function lock(client: QueryClient) {
  void client.cancelQueries({ queryKey: hubKeys.authStatus });
  client.setQueryData<AuthStatus>(hubKeys.authStatus, { status: "signed_out" });
  client.removeQueries({ queryKey: hubKeys.all });
  client.getMutationCache().clear();
}

export function useAuthStatusQuery() {
  const client = useQueryClient();
  const status = useQuery({
    queryKey: hubKeys.authStatus,
    queryFn: ({ signal }) => hubFetch<AuthStatus>("/auth/status", { signal }),
    staleTime: Infinity,
    networkMode: "always",
  });
  useEffect(() => {
    const invalidate = () => void client.invalidateQueries({ queryKey: hubKeys.authStatus });
    const logout = () => lock(client);
    const restored = (event: PageTransitionEvent) => {
      if (event.persisted) invalidate();
    };
    window.addEventListener(signedOut, logout);
    window.addEventListener(checkAccess, invalidate);
    window.addEventListener("online", invalidate);
    window.addEventListener("pageshow", restored);
    return () => {
      window.removeEventListener(signedOut, logout);
      window.removeEventListener(checkAccess, invalidate);
      window.removeEventListener("online", invalidate);
      window.removeEventListener("pageshow", restored);
    };
  }, [client]);
  useEffect(() => {
    if (status.data?.status !== "signed_in") {
      client.removeQueries({ queryKey: hubKeys.all });
      client.getMutationCache().clear();
    }
  }, [client, status.data?.status]);
  return status;
}

export function useSignInMutation() {
  const client = useQueryClient();
  return useMutation({
    gcTime: 0,
    mutationFn: (input: Credentials | Setup) =>
      hubFetch<OwnerAccount>(
        "setup_code" in input ? "/auth/setup" : "/auth/login",
        sendJson("POST", input),
      ),
    onSuccess: () => {
      client.setQueryData<AuthStatus>(hubKeys.authStatus, { status: "signed_in" });
    },
    onError: (error) => {
      if (error instanceof HttpError && error.status === 409) lock(client);
    },
  });
}

export function useAccountQuery() {
  return useQuery({
    queryKey: hubKeys.account(),
    queryFn: ({ signal }) => hubFetch<OwnerAccount>("/auth/account", { signal }),
  });
}

export function useAccountMutation() {
  const client = useQueryClient();
  return useMutation({
    gcTime: 0,
    mutationFn: (edit: AccountEdit) =>
      hubFetch<OwnerAccount>("/auth/account", sendJson("PATCH", edit)),
    onSuccess: (account, edit) => {
      if (edit.password) lock(client);
      else client.setQueryData(hubKeys.account(), account);
    },
  });
}

export function useBrowsersQuery() {
  return useQuery({
    queryKey: hubKeys.browsers(),
    queryFn: ({ signal }) => hubFetch<BrowserList>("/auth/sessions", { signal }),
    staleTime: 0,
  });
}

export function useSignOutMutation() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (id: string | null) =>
      id === null
        ? hubFetch<void>("/auth/logout", { method: "POST" })
        : hubFetch<void>(`/auth/sessions/${encodeURIComponent(id)}`, { method: "DELETE" }),
    onSuccess: (_, id) => {
      if (id === null) lock(client);
      else return client.invalidateQueries({ queryKey: hubKeys.browsers() });
    },
  });
}
