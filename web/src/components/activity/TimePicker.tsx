import * as Dialog from "@radix-ui/react-dialog";
import { CalendarDays, Check, ChevronDown, Globe2 } from "lucide-react";
import { useRef, useState } from "react";
import {
  Button,
  Input,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
} from "@/components/ui/primitives";
import {
  absoluteBounds,
  durationUs,
  formatBucket,
  intervals,
  localInput,
  localInstants,
  presets,
  resolveTime,
} from "@/lib/time";

type Props = {
  params: URLSearchParams;
  zone: string;
  onChange: (next: URLSearchParams) => void;
};

const units = { m: "minutes", h: "hours", d: "days" } as const;
const control =
  "h-[34px] rounded-md border border-[var(--border-strong)] bg-[var(--bg-panel)] text-[13px] text-[var(--text-primary)] hover:bg-[var(--bg-elevated)] focus-visible:outline-2 focus-visible:outline-[var(--accent,var(--text-primary))] focus-visible:outline-offset-2";
const error = "mt-2 text-xs text-[var(--status-err)]";
const icon = "size-3.5 shrink-0 text-[var(--text-secondary)]";

type Bound = { value: string; us?: number };
type Window = { since_us: number; until_us: number };

function DateField({
  name,
  zone,
  bound,
  invalid,
  onChange,
}: {
  name: "Start" | "End";
  zone: string;
  bound: Bound;
  invalid: boolean;
  onChange: (value: Bound) => void;
}) {
  const options = localInstants(bound.value, zone);
  return (
    <div className="flex items-center gap-2">
      <span className="w-10 shrink-0 text-[13px]">{name}</span>
      <Input
        type="datetime-local"
        aria-label={name}
        aria-invalid={invalid}
        className="h-[34px] flex-1 font-mono tabular-nums aria-invalid:border-[var(--status-err)]"
        value={bound.value}
        onChange={({ target: { value } }) => {
          const [first] = localInstants(value, zone);
          onChange({ value, us: first === undefined ? undefined : first * 1000 });
        }}
      />
      {options.length > 1 && (
        <select
          aria-label={name + " offset"}
          className={control + " w-[76px]"}
          value={Math.floor((bound.us ?? 0) / 60_000_000) * 60_000}
          onChange={(e) => onChange({ ...bound, us: Number(e.target.value) * 1000 })}
        >
          {options.map((ms) => (
            <option key={ms} value={ms}>
              {
                new Intl.DateTimeFormat("en-US", { timeZone: zone, timeZoneName: "shortOffset" })
                  .formatToParts(ms)
                  .find((p) => p.type === "timeZoneName")?.value
              }
            </option>
          ))}
        </select>
      )}
    </div>
  );
}

function Absolute({
  params,
  zone,
  apply,
}: Pick<Props, "params" | "zone"> & { apply: (fixed: Window) => void }) {
  const [initial] = useState(() => {
    const now = Math.floor(Date.now() / 60_000) * 60_000;
    const { range, since_us, until_us } = resolveTime(params, zone, now);
    const bound = (us?: number) => ({
      value: us == null ? "" : localInput(Math.floor(us / 1000), zone),
      us,
    });
    const duration = durationUs(range ?? "");
    return {
      start: bound(since_us ?? (duration && now * 1000 - duration)),
      end: bound(until_us ?? now * 1000),
    };
  });
  const [start, setStart] = useState<Bound>(initial.start);
  const [end, setEnd] = useState<Bound>(initial.end);
  const [submitted, setSubmitted] = useState(false);
  const missing = start.us == null ? start : end.us == null ? end : undefined;
  const message = missing
    ? missing.value
      ? "This time does not exist in this zone. Choose another time."
      : "Enter both a start and end time."
    : "End must be later than start.";
  const invalid = submitted && (start.us == null || end.us == null || end.us <= start.us);
  return (
    <form
      className="mt-3 space-y-2.5"
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        if (start.us == null || end.us == null || end.us <= start.us) return setSubmitted(true);
        apply({ since_us: start.us, until_us: end.us });
      }}
    >
      <DateField
        name="Start"
        zone={zone}
        bound={start}
        invalid={invalid && missing === start}
        onChange={setStart}
      />
      <DateField
        name="End"
        zone={zone}
        bound={end}
        invalid={invalid && missing !== start}
        onChange={setEnd}
      />
      {invalid && (
        <p role="alert" className={error}>
          {message}
        </p>
      )}
      <div className="flex items-center justify-between gap-2 text-xs text-[var(--text-secondary)]">
        End time is exclusive.
        <Button variant="default" type="submit">
          Apply
        </Button>
      </div>
    </form>
  );
}

function Relative({ range, apply }: { range: string; apply: (range: string) => void }) {
  const [amount, setAmount] = useState(durationUs(range) ? range.slice(0, -1) : "1");
  const [unit, setUnit] = useState(durationUs(range) ? range.slice(-1) : "h");
  const [submitted, setSubmitted] = useState(false);
  const value = Number(amount) + unit;
  const valid = durationUs(value) !== undefined;
  return (
    <form
      className="mt-3"
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        if (!valid) return setSubmitted(true);
        apply(value);
      }}
    >
      <div className="flex items-center gap-2 text-[13px]">
        Last
        <Input
          aria-label="Duration"
          type="number"
          step="any"
          inputMode="decimal"
          value={amount}
          aria-invalid={submitted && !valid}
          className="h-[34px] flex-1 font-mono tabular-nums aria-invalid:border-[var(--status-err)]"
          onChange={(e) => setAmount(e.target.value)}
        />
        <select
          aria-label="Unit"
          className={control + " px-1.5"}
          value={unit}
          onChange={(e) => setUnit(e.target.value)}
        >
          {Object.entries(units).map(([id, label]) => (
            <option key={id} value={id}>
              {label}
            </option>
          ))}
        </select>
        <Button type="submit" variant="default">
          Apply
        </Button>
      </div>
      {submitted && !valid && (
        <p role="alert" className={error}>
          Enter a positive duration.
        </p>
      )}
    </form>
  );
}

function rangeLabel(range: string, fixed: Window | undefined, zone: string) {
  if (fixed)
    return [fixed.since_us, fixed.until_us]
      .map((us) => formatBucket(us, "minute", zone))
      .join(" – ");
  if (Object.hasOwn(presets, range)) return presets[range as keyof typeof presets];
  if (!durationUs(range)) return presets["30d"];
  const count = Number(range.slice(0, -1));
  const unit = units[range.slice(-1) as keyof typeof units];
  return `Last ${count} ${count === 1 ? unit.slice(0, -1) : unit}`;
}

export function TimePicker({ params, zone, onChange }: Props) {
  const anchor = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState<DOMRect>();
  const fixed = absoluteBounds(params);
  const range = params.get("range") ?? "30d";
  const label = rangeLabel(range, fixed, zone);
  const tab = fixed
    ? "absolute"
    : !Object.hasOwn(presets, range) && durationUs(range)
      ? "relative"
      : "presets";

  function change(values: { interval: string } | { range: string } | Window) {
    const next = new URLSearchParams(params);
    for (const key of ["bucket_start_us", "frozen_since_us", "frozen_until_us"]) next.delete(key);
    if (!("interval" in values)) {
      for (const key of ["range", "since_us", "until_us"]) next.delete(key);
    }
    for (const [key, value] of Object.entries(values)) next.set(key, String(value));
    setPosition(undefined);
    onChange(next);
  }

  return (
    <div className="flex max-w-full items-center gap-2" ref={anchor}>
      <Dialog.Root
        modal={false}
        open={!!position}
        onOpenChange={(open) =>
          setPosition(open ? anchor.current?.getBoundingClientRect() : undefined)
        }
      >
        <Dialog.Trigger asChild>
          <Button
            type="button"
            aria-label={`Time range, ${label}`}
            title={label + " · " + zone}
            className={control + " min-w-0 gap-2 px-2.5 font-normal"}
          >
            <CalendarDays className={icon} aria-hidden />
            <span className="truncate tabular-nums">{label}</span>
            <ChevronDown aria-hidden className={icon} />
          </Button>
        </Dialog.Trigger>
        <Dialog.Portal>
          <Dialog.Content
            aria-describedby={undefined}
            className="fixed z-50 max-h-[calc(100dvh-16px)] w-[358px] max-w-[calc(100vw-16px)] overflow-y-auto rounded-lg border border-[var(--border-strong)] bg-[var(--bg-panel)] p-3 text-[var(--text-primary)] shadow-xl focus:outline-none"
            style={{
              top: `clamp(8px, ${(position?.bottom ?? 0) + 6}px, 100dvh - 316px)`,
              right: `clamp(8px, ${window.innerWidth - (position?.right ?? 0)}px, 100vw - 366px)`,
            }}
          >
            <Dialog.Title className="sr-only">Time range</Dialog.Title>
            <Tabs defaultValue={tab}>
              <TabsList aria-label="Range type" className="grid w-full grid-cols-3">
                {["Presets", "Relative", "Absolute"].map((name) => (
                  <TabsTrigger key={name} className="h-7 text-[13px]" value={name.toLowerCase()}>
                    {name}
                  </TabsTrigger>
                ))}
              </TabsList>
              <TabsContent
                value="presets"
                className="mt-2 grid grid-flow-col grid-cols-2 grid-rows-6 gap-x-2"
              >
                {Object.entries(presets).map(([value, text]) => {
                  const active = !fixed && range === value;
                  return (
                    <Button
                      key={value}
                      type="button"
                      variant="ghost"
                      aria-pressed={active}
                      className="h-[34px] justify-between gap-0.5 px-2 text-[13px] font-normal text-[var(--text-primary)] aria-pressed:bg-[var(--bg-elevated)] aria-pressed:font-medium"
                      onClick={() => change({ range: value })}
                    >
                      {text}
                      {active && (
                        <Check
                          className="size-3.5 text-[var(--accent,var(--text-primary))]"
                          aria-hidden
                        />
                      )}
                    </Button>
                  );
                })}
              </TabsContent>
              <TabsContent value="relative">
                <Relative range={range} apply={(value) => change({ range: value })} />
              </TabsContent>
              <TabsContent value="absolute">
                <Absolute params={params} zone={zone} apply={change} />
              </TabsContent>
            </Tabs>
            <div className="mt-2.5 flex items-center gap-1.5 border-t px-1 pt-2.5 text-xs text-[var(--text-secondary)]">
              <Globe2 className={icon} aria-hidden />
              <span className="truncate" title={zone}>
                {zone}
              </span>
            </div>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>
      <label className="relative shrink-0">
        <select
          aria-label="Interval"
          title="Chart interval"
          className={control + " cursor-pointer appearance-none pr-7 pl-2.5"}
          value={params.get("interval") ?? "auto"}
          onChange={(e) => change({ interval: e.target.value })}
        >
          {intervals.map((value) => (
            <option key={value} value={value}>
              {value[0].toUpperCase() + value.slice(1)}
            </option>
          ))}
        </select>
        <ChevronDown
          className={icon + " pointer-events-none absolute top-1/2 right-2 -translate-y-1/2"}
          aria-hidden
        />
      </label>
    </div>
  );
}
