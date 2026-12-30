// Vendored verbatim by sourccey-kiosk for offline builds.
const catalog = ["base", "lift", "left", "right"] as const;
type Part = typeof catalog[number];
type Profile = { version: 1; device: string; boot: string; revision: string; parts: Part[] };
type Caps = {
  connector?: unknown;
  base_ready?: boolean;
  lift_ready?: boolean;
  arms?: Record<string, { ready?: boolean }>;
  joint_units?: string;
  command_expiry?: boolean;
  stop_motion?: boolean;
};
type Control = { studio_parts?: string[]; actions_enabled?: boolean; owner?: string | null; drivers?: Record<string, string> };

export function validateProfile(value: unknown): Profile {
  const p = value as Profile;
  if (!p || p.version !== 1 || Object.keys(p).length !== 5 ||
      ![p.device, p.boot, p.revision].every(id => typeof id === "string" && /^[A-Za-z0-9_-]{1,96}$/.test(id)) ||
      !Array.isArray(p.parts) || p.parts.length > catalog.length ||
      !p.parts.every(part => catalog.includes(part)) || new Set(p.parts).size !== p.parts.length)
    throw Error("Unsupported robot profile");
  return { ...p, parts: [...p.parts] };
}

// Protocol 3 fixes the meaning of each slot. A host can narrow this catalog
// but cannot supply action names, prompts, limits, or transport addresses.
export function robotAccess(raw: unknown, control: Control | undefined, live: boolean) {
  const caps = raw as Caps | undefined;
  let profile: Profile | undefined;
  let invalid = false;
  try {
    if (caps && caps.connector !== undefined) profile = validateProfile(caps.connector);
  } catch {
    invalid = true;
  }
  const parts = invalid ? [] : profile?.parts ?? [...catalog];
  const status = (part: Part) => {
    if (!live) return "Offline";
    if (!parts.includes(part)) return "Unavailable";
    const owner = control?.drivers?.[part] ?? control?.owner;
    if (owner && owner !== "lan") return owner === "kiosk" ? "Kiosk" : owner === "cloud" ? "Cloud" : "In use";
    if (control?.actions_enabled !== true) return "Observe only";
    if (profile && control.studio_parts !== undefined &&
        (!Array.isArray(control.studio_parts) || !control.studio_parts.includes(part))) return "Observe only";
    if (profile && (caps?.command_expiry !== true || caps.stop_motion !== true)) return "Observe only";
    const ready = part === "base" ? caps?.base_ready : part === "lift" ? caps?.lift_ready :
      caps?.arms?.[part]?.ready && caps.joint_units === "normalized";
    return ready === true ? owner === "lan" ? "Studio" : "Ready" : "Unavailable";
  };
  const available = (part: Part) => ["Ready", "Studio"].includes(status(part));
  return { profile, invalid, parts, status, available };
}
