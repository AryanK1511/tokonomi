import { useState, type FormEvent } from "react";
import { Monitor, Smartphone } from "lucide-react";
import {
  useAccountQuery,
  useAccountMutation,
  useBrowsersQuery,
  useSignOutMutation,
  type OwnerAccount,
} from "@/api/hub/auth";
import { HttpError } from "@/api/http";
import { Button, Input, Panel } from "@/components/ui/primitives";
import { passwordHint } from "@/lib/password";

function Profile({ account }: { account: OwnerAccount }) {
  const [name, setName] = useState(account.name);
  const [email, setEmail] = useState(account.email);
  const [saved, setSaved] = useState(false);
  const [current, setCurrent] = useState("");
  const [password, setPassword] = useState("");
  const save = useAccountMutation();
  const emailChanged = email.trim() !== account.email;
  const dirty = name.trim() !== account.name || emailChanged;

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const changePassword =
      (event.nativeEvent as SubmitEvent).submitter?.getAttribute("value") === "password";
    save.mutate(
      changePassword
        ? { current_password: current, password }
        : {
            name,
            ...(emailChanged ? { email, current_password: current } : {}),
          },
      {
        onSuccess: () => {
          setCurrent("");
          setPassword("");
          setSaved(!changePassword);
          save.reset();
        },
      },
    );
  }

  return (
    <Panel>
      <form
        onSubmit={submit}
        method="post"
        className="space-y-5 p-5"
        onChange={() => {
          setSaved(false);
          save.reset();
        }}
      >
        <h2>Hub Owner</h2>
        <div className="grid gap-4 sm:grid-cols-2">
          <label>
            Display name
            <Input
              className="mt-1.5 h-9 text-sm"
              value={name}
              onChange={(e) => setName(e.target.value)}
              autoComplete="name"
              required
            />
          </label>
          <label>
            Email
            <Input
              className="mt-1.5 h-9 text-sm"
              value={email}
              type="email"
              onChange={(e) => setEmail(e.target.value)}
              autoComplete="username"
              required
            />
          </label>
        </div>
        <div className="grid gap-4 border-t pt-5 sm:grid-cols-2">
          <label>
            Current password
            <Input
              className="mt-1.5 h-9 text-sm"
              type="password"
              autoComplete="current-password"
              value={current}
              onChange={(e) => setCurrent(e.target.value)}
              required={emailChanged || !!password}
            />
          </label>
          <label>
            New password
            <Input
              className="mt-1.5 h-9 text-sm"
              type="password"
              autoComplete="new-password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              maxLength={64}
            />
          </label>
        </div>
        <p className="text-sm text-[var(--text-secondary)]">
          {password
            ? passwordHint + " Changing your password signs out every browser."
            : "Enter your current password to change your email or password."}
        </p>
        {save.error && (
          <p role="alert" className="text-[var(--status-err)]">
            {save.error instanceof HttpError && save.error.status === 403
              ? "Incorrect current password."
              : "Couldn’t save changes. Check the fields and try again."}
          </p>
        )}
        <div className="flex flex-wrap gap-3">
          <Button variant="default" value="profile" busy={save.isPending && !("password" in save.variables)} disabled={!dirty || save.isPending}>
            Save profile
          </Button>
          <Button value="password" busy={save.isPending && "password" in save.variables} disabled={!password || !current || save.isPending}>
            Change password
          </Button>
          {saved && (
            <span className="self-center text-sm text-[var(--status-ok)]" role="status">
              Profile saved
            </span>
          )}
        </div>
      </form>
    </Panel>
  );
}

function Browsers() {
  const browsers = useBrowsersQuery();
  const signOut = useSignOutMutation();
  const rows = browsers.data?.sessions ?? [];
  return (
    <Panel>
      <div className="flex flex-wrap items-center justify-between gap-3 p-5">
        <h2>Browser sessions</h2>
        <Button
          onClick={() => signOut.mutate("others")}
          busy={signOut.isPending && signOut.variables === "others"}
          disabled={signOut.isPending || rows.length < 2}
        >
          Sign out all other browsers
        </Button>
      </div>
      {browsers.isError && (
        <p role="alert" className="px-5 pb-4">
          Couldn’t load browsers. <Button onClick={() => void browsers.refetch()}>Retry</Button>
        </p>
      )}
      {signOut.isError && (
        <p role="alert" className="px-5 pb-4 text-[var(--status-err)]">
          Couldn’t sign out. Try again.
        </p>
      )}
      <div className="grid grid-cols-[1fr_auto] gap-4 px-5 pb-2 font-mono text-xs text-[var(--text-muted)] sm:grid-cols-[1fr_14rem_5rem]">
        <span>Browser</span>
        <span>Last active</span>
      </div>
      <ul>
        {rows.map(({ id, browser, os, current, last_active_at_us }) => {
          const Icon = /Android|iOS|iPad/.test(os) ? Smartphone : Monitor;
          const when = new Date(last_active_at_us / 1000);
          return (
            <li
              key={id}
              className="grid grid-cols-[1fr_auto] items-center gap-x-4 gap-y-2 border-t px-5 py-4 sm:grid-cols-[1fr_14rem_5rem]"
            >
              <div className="flex items-center gap-3">
                <Icon size={20} className="shrink-0 text-[var(--text-muted)]" />
                <div className="flex flex-wrap items-baseline gap-2">
                  <span className="font-medium">
                    {browser} on {os}
                  </span>
                  {current && <span className="text-xs text-[var(--accent)]">This browser</span>}
                </div>
              </div>
              <time
                className="text-right text-xs text-[var(--text-secondary)] sm:text-left"
                dateTime={when.toISOString()}
              >
                {when.toLocaleString()}
              </time>
              <Button
                busy={signOut.isPending && signOut.variables === (current ? null : id)}
                disabled={signOut.isPending}
                variant="ghost"
                aria-label={current ? "Sign out" : `Sign out ${browser} on ${os}`}
                onClick={() => signOut.mutate(current ? null : id)}
              >
                Sign out
              </Button>
            </li>
          );
        })}
      </ul>
    </Panel>
  );
}

export function AccountSettings() {
  const account = useAccountQuery();
  return (
    <div className="space-y-6">
      {account.data && <Profile account={account.data} />}
      {account.isError && (
        <p role="alert">
          Couldn’t load your account. <Button onClick={() => void account.refetch()}>Retry</Button>
        </p>
      )}
      <Browsers />
    </div>
  );
}
