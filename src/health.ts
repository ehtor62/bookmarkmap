import { Health, LinkStatus } from "./api";

/** How the list can be filtered by link health. */
export type HealthFilter = "all" | "problems" | "broke" | "moved" | "unknown" | "ok" | "unchecked";

export const HEALTH_FILTERS: { value: HealthFilter; label: string }[] = [
  { value: "all", label: "All links" },
  { value: "problems", label: "Dead or gone" },
  { value: "broke", label: "Stopped working" },
  { value: "moved", label: "Moved" },
  { value: "unknown", label: "Couldn't check" },
  { value: "ok", label: "Working" },
  { value: "unchecked", label: "Not checked yet" },
];

export function matchesHealth(health: Health | null, filter: HealthFilter): boolean {
  const s = health?.status;
  switch (filter) {
    case "all":
      return true;
    case "problems":
      return s === "dead" || s === "soft_dead" || s === "parked";
    case "broke":
      // Worked at an earlier check, broken now.
      return health?.brokeAt != null;
    case "moved":
      return s === "redirected";
    case "unknown":
      return s === "unknown";
    case "ok":
      return s === "ok";
    case "unchecked":
      return s === undefined;
  }
}

export const STATUS_LABEL: Record<LinkStatus, string> = {
  ok: "Works",
  redirected: "Moved",
  soft_dead: "Probably gone",
  parked: "Domain for sale",
  dead: "Dead",
  unknown: "Couldn't check",
};

export const isGone = (status: LinkStatus) => status === "dead" || status === "soft_dead" || status === "parked";

/** Why a link has its label, in words. */
export function healthReason(h: Health): string {
  if (h.foundStatus === null) return h.reason ?? STATUS_LABEL[h.status];
  return `You said this link works. The last check found: ${STATUS_LABEL[h.foundStatus]}. ${h.reason ?? ""}`.trim();
}

/** CSS class for the badge colour. */
export const STATUS_TONE: Record<LinkStatus, string> = {
  ok: "good",
  redirected: "moved",
  soft_dead: "warn",
  parked: "warn",
  dead: "bad",
  unknown: "neutral",
};
