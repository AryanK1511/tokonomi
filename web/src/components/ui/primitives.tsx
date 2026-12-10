import * as DialogPrimitive from "@radix-ui/react-dialog";
import * as SwitchPrimitive from "@radix-ui/react-switch";
import * as TabsPrimitive from "@radix-ui/react-tabs";
import { cva, type VariantProps } from "class-variance-authority";
import { AlertTriangle, Sparkles, X } from "lucide-react";
import type { ButtonHTMLAttributes, InputHTMLAttributes, ReactNode } from "react";
import type { ToolId } from "@/api/types";
import { TOOL_META } from "@/lib/format";
import { cn } from "@/lib/utils";

const buttonVariants = cva(
  "inline-flex items-center justify-center gap-1.5 rounded-md text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--border-strong)] disabled:pointer-events-none disabled:opacity-45 cursor-pointer",
  {
    variants: {
      variant: {
        default:
          "bg-[var(--text-primary)] text-[var(--bg-canvas)] hover:opacity-90",
        secondary:
          "bg-[var(--bg-elevated)] text-[var(--text-primary)] border border-[var(--border-hairline)] hover:bg-[var(--bg-subtle)]",
        ghost:
          "text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-elevated)]",
        danger:
          "bg-rose-500/12 text-rose-400 border border-rose-500/30 hover:bg-rose-500/20",
      },
      size: {
        sm: "h-7 px-2.5 text-xs",
        md: "h-8 px-3 text-xs",
        lg: "h-9 px-3.5 text-sm",
        icon: "h-8 w-8",
      },
    },
    defaultVariants: {
      variant: "secondary",
      size: "md",
    },
  },
);

export interface ButtonProps
  extends ButtonHTMLAttributes<HTMLButtonElement>,
    VariantProps<typeof buttonVariants> {}

export function Button({ className, variant, size, ...props }: ButtonProps) {
  return (
    <button
      className={cn(buttonVariants({ variant, size }), className)}
      {...props}
    />
  );
}

export function Input({
  className,
  ...props
}: InputHTMLAttributes<HTMLInputElement>) {
  return (
    <input
      className={cn(
        "h-8 w-full rounded-md border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-2.5 text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--border-strong)] focus:outline-none",
        className,
      )}
      {...props}
    />
  );
}

export function Panel({
  className,
  children,
}: {
  className?: string;
  children?: ReactNode;
}) {
  return (
    <div
      className={cn(
        "rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-panel)]",
        className,
      )}
    >
      {children}
    </div>
  );
}

export function ToolBadge({
  tool,
  compact = false,
}: {
  tool: ToolId;
  compact?: boolean;
}) {
  const meta = TOOL_META[tool];
  return (
    <span
      className="inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 text-[11px] font-medium"
      style={{
        backgroundColor: meta.softBg,
        border: `1px solid ${meta.borderColor}`,
        color: meta.color,
      }}
    >
      <span
        className="h-1.5 w-1.5 rounded-full"
        style={{ backgroundColor: meta.color }}
      />
      {compact ? meta.shortLabel : meta.label}
    </span>
  );
}

export function StatusPill({
  status,
  label,
}: {
  status: "online" | "offline" | "revoked" | "warning";
  label?: string;
}) {
  const map = {
    online: {
      dot: "bg-emerald-500",
      text: "text-emerald-400",
      bg: "bg-emerald-500/10 border-emerald-500/25",
      defaultLabel: "Online",
    },
    offline: {
      dot: "bg-zinc-500",
      text: "text-[var(--text-secondary)]",
      bg: "bg-[var(--bg-elevated)] border-[var(--border-hairline)]",
      defaultLabel: "Offline",
    },
    revoked: {
      dot: "bg-rose-500",
      text: "text-rose-400",
      bg: "bg-rose-500/10 border-rose-500/25",
      defaultLabel: "Revoked",
    },
    warning: {
      dot: "bg-amber-500",
      text: "text-amber-400",
      bg: "bg-amber-500/10 border-amber-500/25",
      defaultLabel: "Warning",
    },
  }[status];

  return (
    <span
      className={cn(
        "inline-flex items-center gap-1.5 rounded-full border px-2 py-0.5 text-[11px] font-medium",
        map.bg,
        map.text,
      )}
    >
      <span className={cn("h-1.5 w-1.5 rounded-full", map.dot)} />
      {label ?? map.defaultLabel}
    </span>
  );
}

export function Switch({
  checked,
  onCheckedChange,
  id,
  "aria-label": ariaLabel,
}: {
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  id?: string;
  "aria-label"?: string;
}) {
  return (
    <SwitchPrimitive.Root
      id={id}
      aria-label={ariaLabel}
      checked={checked}
      onCheckedChange={onCheckedChange}
      className={cn(
        "inline-flex h-5 w-9 shrink-0 cursor-pointer items-center rounded-full border border-transparent transition-colors focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--border-strong)]",
        checked ? "bg-emerald-500" : "bg-[var(--bg-subtle)] border-[var(--border-strong)]",
      )}
    >
      <SwitchPrimitive.Thumb
        className={cn(
          "pointer-events-none block h-3.5 w-3.5 rounded-full bg-white shadow-sm transition-transform",
          checked ? "translate-x-4" : "translate-x-0.5",
        )}
      />
    </SwitchPrimitive.Root>
  );
}

export const Tabs = TabsPrimitive.Root;

export function TabsList({
  className,
  ...props
}: TabsPrimitive.TabsListProps) {
  return (
    <TabsPrimitive.List
      className={cn(
        "inline-flex items-center gap-0.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-elevated)] p-0.5",
        className,
      )}
      {...props}
    />
  );
}

export function TabsTrigger({
  className,
  ...props
}: TabsPrimitive.TabsTriggerProps) {
  return (
    <TabsPrimitive.Trigger
      className={cn(
        "rounded-md px-2.5 py-1 text-xs font-medium text-[var(--text-secondary)] transition-colors cursor-pointer hover:text-[var(--text-primary)] data-[state=active]:bg-[var(--bg-panel)] data-[state=active]:text-[var(--text-primary)] data-[state=active]:shadow-xs",
        className,
      )}
      {...props}
    />
  );
}

export const TabsContent = TabsPrimitive.Content;

export function Modal({
  open,
  onOpenChange,
  title,
  description,
  children,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description?: string;
  children: ReactNode;
}) {
  return (
    <DialogPrimitive.Root open={open} onOpenChange={onOpenChange}>
      <DialogPrimitive.Portal>
        <DialogPrimitive.Overlay className="fixed inset-0 z-40 bg-black/60 backdrop-blur-[2px]" />
        <DialogPrimitive.Content className="fixed top-1/2 left-1/2 z-50 w-full max-w-lg -translate-x-1/2 -translate-y-1/2 rounded-xl border border-[var(--border-strong)] bg-[var(--bg-panel)] p-5 shadow-2xl focus:outline-none">
          <div className="flex items-start justify-between gap-3">
            <div>
              <DialogPrimitive.Title className="text-sm font-semibold text-[var(--text-primary)]">
                {title}
              </DialogPrimitive.Title>
              {description && (
                <DialogPrimitive.Description className="mt-1 text-xs text-[var(--text-secondary)]">
                  {description}
                </DialogPrimitive.Description>
              )}
            </div>
            <DialogPrimitive.Close
              aria-label="Close dialog"
              className="rounded-md p-1 text-[var(--text-muted)] hover:bg-[var(--bg-elevated)] hover:text-[var(--text-primary)] cursor-pointer"
            >
              <X className="h-4 w-4" />
            </DialogPrimitive.Close>
          </div>
          <div className="mt-4">{children}</div>
        </DialogPrimitive.Content>
      </DialogPrimitive.Portal>
    </DialogPrimitive.Root>
  );
}

export function PageHeader({
  title,
  subtitle,
  actions,
}: {
  title: string;
  subtitle: string;
  actions?: ReactNode;
}) {
  return (
    <div className="mb-5 flex flex-wrap items-end justify-between gap-3">
      <div>
        <h1 className="text-lg font-semibold tracking-tight text-[var(--text-primary)]">
          {title}
        </h1>
        <p className="mt-0.5 text-xs text-[var(--text-secondary)]">{subtitle}</p>
      </div>
      {actions && <div className="flex items-center gap-2">{actions}</div>}
    </div>
  );
}

export function HubUnavailableBanner({
  error,
  onEnableDemo,
  onRetry,
}: {
  error: Error;
  onEnableDemo?: () => void;
  onRetry?: () => void;
}) {
  return (
    <Panel className="p-6">
      <div className="flex items-start gap-3">
        <div className="mt-0.5 rounded-md bg-amber-500/12 p-2 text-amber-400">
          <AlertTriangle className="h-4 w-4" />
        </div>
        <div className="flex-1">
          <h2 className="text-sm font-semibold text-[var(--text-primary)]">
            Unable to reach Tokonomi Hub API
          </h2>
          <p className="mt-1 text-xs text-[var(--text-secondary)]">
            {error.message}. Ensure <code className="font-mono">tokonomi hub</code> is running on{" "}
            <code className="font-mono">127.0.0.1:7742</code>, or switch to built-in Demo Mode to
            inspect the full dashboard locally.
          </p>
          <div className="mt-4 flex items-center gap-2">
            {onEnableDemo && (
              <Button variant="default" onClick={onEnableDemo}>
                <Sparkles className="h-3.5 w-3.5" />
                Launch Demo Mode
              </Button>
            )}
            {onRetry && (
              <Button variant="secondary" onClick={onRetry}>
                Retry Connection
              </Button>
            )}
          </div>
        </div>
      </div>
    </Panel>
  );
}
