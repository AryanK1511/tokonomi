import { useEffect, useState, type FormEvent } from "react";
import { useNavigate } from "react-router-dom";
import { ArrowRight } from "lucide-react";
import { useSignInMutation } from "@/api/hub/auth";
import { HttpError } from "@/api/http";
import { Button, Input } from "@/components/ui/primitives";

import { passwordHint } from "@/lib/password";

function message(error: Error, setup: boolean) {
  if (error instanceof HttpError) {
    if (error.status === 429) return "Too many attempts. Try again later.";
    if (error.status === 401)
      return setup
        ? "Invalid or expired Setup Code. Generate a new code on the Hub host."
        : "Incorrect email or password.";
    if (error.status === 400) return "Check your name, email and password.";
  }
  return "Couldn’t reach the Hub. Try again.";
}

export function SignIn({ setup = false, retry }: { setup?: boolean; retry?: () => void }) {
  const navigate = useNavigate();
  const [help, setHelp] = useState(false);
  const signIn = useSignInMutation();
  useEffect(() => {
    document.title = (setup ? "Set up your Hub" : "Sign in") + " · Tokonomi";
  }, [setup]);

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const credentials = {
      email: String(fields.get("email")),
      password: String(fields.get("password")),
    };
    // The router stays at the requested URL while locked. Only setup changes it.
    signIn.mutate(
      setup
        ? {
            ...credentials,
            name: String(fields.get("name")),
            setup_code: String(fields.get("setup_code")).trim(),
          }
        : credentials,
      {
        onSuccess: () => {
          if (setup) navigate("/", { replace: true });
        },
      },
    );
  }

  return (
    <main className="grid min-h-dvh place-items-center px-6 py-12">
      <div className="w-full max-w-[360px]">
        <div className="mb-10 flex items-center gap-2.5 font-heading text-xl font-semibold tracking-tight">
          <img width={40} height={40} src="/favicon.svg" alt="" /> Tokonomi
        </div>
        <h1 className="mb-6 text-[28px]">
          {retry ? "Hub unavailable" : setup ? "Set up your Hub" : "Sign in to your Hub"}
        </h1>
        {retry ? (
          <div className="space-y-5">
            <p role="alert" className="text-[var(--text-secondary)]">
              Check that the Hub is running and this browser can reach it.
            </p>
            <Button variant="default" size="lg" onClick={retry}>Retry</Button>
          </div>
        ) : (
          <form className="space-y-5" onSubmit={submit} method="post">
            {setup && (
              <>
                <div>
                  <label htmlFor="code">Setup Code</label>
                  <Input
                    className="mt-1.5 h-10 font-mono"
                    id="code"
                    name="setup_code"
                    autoComplete="one-time-code"
                    required
                  />
                  <p className="mt-2 text-xs leading-5 text-[var(--text-secondary)]">
                    For a fresh code, run{" "}
                    <code className="select-all text-[var(--accent)]">tokonomi hub setup-code</code>{" "}
                    on the Hub host.
                  </p>
                </div>
                <label className="block">
                  Display name
                  <Input className="mt-1.5 h-10 text-sm" name="name" autoComplete="name" required />
                </label>
              </>
            )}
            <label className="block">
              Email
              <Input
                type="email"
                name="email"
                className="mt-1.5 h-10 text-sm"
                autoComplete="username"
                required
              />
            </label>
            <div>
              <label htmlFor="password">Password</label>
              <Input
                type="password"
                id="password"
                name="password"
                className="mt-1.5 h-10 text-sm"
                autoComplete={setup ? "new-password" : "current-password"}
                required
                minLength={setup ? 8 : undefined}
                maxLength={setup ? 64 : undefined}
              />
              {setup && <p className="mt-2 text-xs text-[var(--text-secondary)]">{passwordHint}</p>}
            </div>
            {signIn.error && (
              <p role="alert" className="text-sm text-[var(--status-err)]">
                {message(signIn.error, setup)}
              </p>
            )}
            <Button className="h-10 w-full" size="lg" variant="default" busy={signIn.isPending}>
              {setup ? "Create owner account" : "Sign in"} {!signIn.isPending && <ArrowRight size={16} />}
            </Button>
          </form>
        )}
        {!setup && !retry && (
          <div className="mt-5 text-sm text-[var(--text-secondary)]">
            <button aria-expanded={help} onClick={() => setHelp(!help)} className="hover:underline">
              Forgot password?
            </button>
            {help && (
              <p className="mt-3 border-l-2 border-[var(--accent)] pl-4 leading-6">
                On the Hub host, run{" "}
                <code className="select-all text-[var(--accent)]">tokonomi hub reset-password</code>{" "}
                in a terminal. This signs out all browsers.
              </p>
            )}
          </div>
        )}
      </div>
    </main>
  );
}
