/**
 * Display helpers. Money arrives from the API as whole cents and is only formatted here, never calculated.
 */

/** 123456 → "R1 234.56" (South African style: space for thousands, point for cents). */
export function rand(cents: number | null | undefined): string {
  if (cents === null || cents === undefined) {
    return "–";
  }
  const negative = cents < 0;
  const abs = Math.abs(Math.trunc(cents));
  const whole = Math.floor(abs / 100)
    .toString()
    .replace(/\B(?=(\d{3})+(?!\d))/g, " ");
  const part = (abs % 100).toString().padStart(2, "0");
  return `${negative ? "-" : ""}R${whole}.${part}`;
}

/** "12.50" → 1250. Returns null when it isn't a valid amount. */
export function parseRand(text: string): number | null {
  const m = /^\s*R?\s*(\d{1,9})(?:[.,](\d{1,2}))?\s*$/.exec(text.replace(/\s(?=\d)/g, ""));
  if (!m) {
    return null;
  }
  return Number(m[1]) * 100 + Number((m[2] ?? "0").padEnd(2, "0"));
}

const TZ = "Africa/Johannesburg";

export function dateTime(iso: string | null | undefined): string {
  if (!iso) {
    return "–";
  }
  return new Intl.DateTimeFormat("en-ZA", {
    timeZone: TZ,
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  }).format(new Date(iso));
}

export function date(iso: string | null | undefined): string {
  if (!iso) {
    return "–";
  }
  // Plain dates (YYYY-MM-DD) have no time zone: show them as they are.
  const d = /^\d{4}-\d{2}-\d{2}$/.test(iso) ? new Date(`${iso}T12:00:00Z`) : new Date(iso);
  return new Intl.DateTimeFormat("en-ZA", { timeZone: TZ, weekday: "short", day: "numeric", month: "short" }).format(d);
}

export function duration(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined) {
    return "–";
  }
  return `${Math.floor(seconds / 60)}:${(seconds % 60).toString().padStart(2, "0")}`;
}

export function words(s: string | null | undefined): string {
  return (s ?? "").replaceAll("_", " ");
}

/** Today in South Africa as YYYY-MM-DD. */
export function todayIso(): string {
  return new Intl.DateTimeFormat("en-CA", { timeZone: TZ }).format(new Date());
}

export function orderRef(n: number | null | undefined): string {
  return n === null || n === undefined ? "Draft" : `VX-${n.toString().padStart(5, "0")}`;
}
