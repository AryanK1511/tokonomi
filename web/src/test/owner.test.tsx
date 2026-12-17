import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { App } from "@/App";
import { hubFetchMock } from "./hub-fetch";
import { hubFixture as hub } from "./hub-fixture";

const requests = vi.fn(hubFetchMock);
const statusPath = "/api/v1/auth/status";
const button = (name: RegExp) => screen.getByRole("button", { name });
const edit = (name: RegExp, value: string) =>
  fireEvent.change(screen.getByLabelText(name), { target: { value } });
const login = () => screen.findByRole("button", { name: /^(sign in|log in)$/i });
const navigation = () => screen.findByRole("navigation", { name: "Primary" });

function open(path: string) {
  window.history.replaceState(null, "", path);
  render(<App />);
}

function submitLogin(email = hub.auth.account.email) {
  edit(/^email/i, email);
  edit(/^password/i, "Original1");
  fireEvent.click(button(/^(sign in|log in)$/i));
}

async function openAccount() {
  open("/settings");
  fireEvent.click(await screen.findByRole("link", { name: "Account" }));
  await screen.findByDisplayValue(hub.auth.account.email);
}

beforeEach(() => {
  hub.reset();
  requests.mockReset().mockImplementation(hubFetchMock);
  vi.stubGlobal("fetch", requests);
});

afterEach(() => {
  vi.unstubAllGlobals();
  window.history.replaceState(null, "", "/");
});

// Covers: R-SIGNIN-1
it("waits for status before opening a stream or requesting any activity and retries on failure", async () => {
  const stream = vi.fn(function () {
    return Object.assign(new EventTarget(), { close: vi.fn() });
  });
  vi.stubGlobal("EventSource", stream);
  hub.auth.statusError = true;
  open("/machines");
  const retry = await screen.findByRole("button", { name: /retry|try again/i });
  expect(requests.mock.calls.map(([url]) => String(url))).toEqual([statusPath]);
  expect(stream).not.toHaveBeenCalled();
  expect(screen.queryByRole("navigation", { name: "Primary" })).toBeNull();
  hub.auth.statusError = false;
  fireEvent.click(retry);
  await navigation();
  await waitFor(() => expect(stream).toHaveBeenCalled());
});

// Covers: R-SIGNIN-1 R-SIGNIN-2 R-ACCESS-4
it.each([201, 409])("handles owner setup from a bookmarked route (HTTP %s)", async (status) => {
  hub.auth.status = "setup_required";
  hub.auth.setupStatus = status;
  open("/machines");
  await screen.findByText(/tokonomi hub setup-code/);
  expect(requests.mock.calls.map(([url]) => String(url))).toEqual([statusPath]);
  const code = "a".repeat(43);
  edit(/setup code/i, code);
  edit(/^(display )?name/i, "Owner");
  edit(/^email/i, "owner@example.test");
  edit(/^password/i, "Original1");
  fireEvent.click(button(/create|set up/i));
  if (status === 409) {
    await login();
    expect(screen.queryByLabelText(/setup code/i)).toBeNull();
  } else {
    await navigation();
    expect(location.pathname).toBe("/");
  }
  const init = requests.mock.calls.find(([url]) => String(url) === "/api/v1/auth/setup")?.[1];
  expect(new Headers(init?.headers).get("X-Tokonomi-Request")).toBe("1");
  expect(JSON.parse(String(init?.body))).toEqual({
    setup_code: code,
    name: "Owner",
    email: "owner@example.test",
    password: "Original1",
  });
  expect(location.href).not.toContain(code);
});

// Covers: R-SIGNIN-3
it("keeps credential failures generic, distinguishes throttling and explains host recovery", async () => {
  hub.auth.status = "signed_out";
  hub.auth.loginStatus = 401;
  open("/");
  await login();
  submitLogin("unknown@example.test");
  const error = (await screen.findByRole("alert")).textContent;
  expect(error).toBeTruthy();
  expect(error).not.toContain("unknown@example.test");
  submitLogin();
  await waitFor(() =>
    expect(requests.mock.calls.filter(([url]) => String(url).endsWith("/auth/login"))).toHaveLength(
      2,
    ),
  );
  expect(screen.getByRole("alert").textContent).toBe(error);
  hub.auth.loginStatus = 429;
  submitLogin();
  await screen.findByText(/too many|try again (later|in)|rate limit/i);
  fireEvent.click(screen.getByText(/forgot password/i));
  await screen.findByText(/tokonomi hub reset-password/);
});

// Covers: R-SIGNIN-4
it.each([
  ["/sessions?range=7d&tool=codex#match", "/sessions?range=7d&tool=codex#match"],
  ["/missing?next=//outside.example", "/"],
])("returns to a recognized local route after login from %s", async (path, destination) => {
  hub.auth.status = "signed_out";
  open(path);
  await login();
  submitLogin();
  await navigation();
  expect(location.origin).toBe(window.origin);
  expect(location.pathname + location.search + location.hash).toBe(destination);
});

// Covers: R-SIGNIN-5
it.each(["stream", "online"])("locks the tab after remote sign-out on %s", async (event) => {
  const stream = Object.assign(new EventTarget(), {
    close: vi.fn(),
    onerror: null as null | (() => void),
  });
  vi.stubGlobal(
    "EventSource",
    vi.fn(function () {
      return stream;
    }),
  );
  open("/machines");
  await navigation();
  const hostname = hub.machines[0].hostname;
  await screen.findAllByText(hostname);
  requests.mockClear();
  hub.auth.status = "signed_out";
  act(() => {
    if (event === "online") window.dispatchEvent(new Event("online"));
    else {
      stream.onerror?.();
      stream.dispatchEvent(new Event("error"));
    }
  });
  await login();
  expect(stream.close).toHaveBeenCalled();
  expect(String(requests.mock.calls[0][0])).toBe(statusPath);
  expect(screen.queryByText(hostname)).toBeNull();
  expect(screen.queryByRole("navigation", { name: "Primary" })).toBeNull();
});

// Covers: R-SIGNIN-6
it("saves a display name without a password and verifies email and password edits", async () => {
  await openAccount();
  edit(/^(display )?name/i, "Updated");
  fireEvent.click(button(/save (profile|name|account)/i));
  await waitFor(() => expect(hub.auth.account.name).toBe("Updated"));
  expect(await screen.findByRole("link", { name: "Account for Updated" })).toHaveTextContent("Updated");
  edit(/^email/i, "new@example.test");
  edit(/^current password/i, "Incorrect1");
  fireEvent.click(button(/save (profile|email|account)|change email/i));
  await screen.findByRole("alert");
  expect(hub.auth.account.email).toBe("owner@example.test");
  edit(/^current password/i, "Original1");
  fireEvent.click(button(/save (profile|email|account)|change email/i));
  await waitFor(() => expect(hub.auth.account.email).toBe("new@example.test"));
  edit(/^current password/i, "Original1");
  edit(/^new password/i, "Changed42");
  fireEvent.click(button(/change password|save password/i));
  await login();
  expect(screen.queryByRole("link", { name: "Account for Updated" })).toBeNull();
});

// Covers: R-SIGNIN-5 R-SIGNIN-7
it("identifies this browser, revokes a selected session, signs out the rest and then signs out here", async () => {
  await openAccount();
  await screen.findByText(/Safari/);
  expect(screen.getByText(/macOS/)).toBeVisible();
  expect(screen.getByText(/current session|this (browser|device)/i)).toBeVisible();
  expect(screen.getByText(/last active|last activity/i)).toBeVisible();
  expect(screen.getByText(/Android/)).toBeVisible();
  fireEvent.click(button(/(sign out|revoke).*Firefox/i));
  await waitFor(() => expect(screen.queryByText(/Firefox/)).toBeNull());
  expect(hub.auth.sessions.map((session) => session.id)).toEqual(["here", "phone"]);
  fireEvent.click(button(/sign out.*other/i));
  await waitFor(() => expect(screen.queryByText(/Android/)).toBeNull());
  expect(hub.auth.sessions.map((session) => session.id)).toEqual(["here"]);
  fireEvent.click(button(/^sign out$/i));
  await login();
  expect(hub.auth.status).toBe("signed_out");
});
