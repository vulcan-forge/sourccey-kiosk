export type UpdateStatus = {
  state: string;
  message: string;
  source?: "build" | "download" | "runtime";
  operation_id?: string;
  started_at?: number;
  updated_at?: number;
  version?: string;
  current_version?: string;
  stable_check?: { version: string | null; checked_at: number };
  ready_version?: string;
  configured?: boolean;
  development?: boolean;
  maintenance_ready?: boolean;
  runtime_enabled?: boolean;
  restart_required?: boolean;
  completed_bytes?: number;
  total_bytes?: number;
  failed_stage?: string;
  failure?: string;
  hardware_warning?: string;
  runtime_installed?: Record<string, string | number>;
  runtime_target?: Record<string, string | number>;
};
export const busyStates = new Set([
  "preparing",
  "checking",
  "building",
  "downloading",
  "verifying",
  "installing",
  "repairing_runtime",
  "restarting",
]);
export const stageLabels: Record<string, string> = {
  preparing: "Preparing setup",
  checking: "Checking releases",
  building: "Building from source",
  downloading: "Downloading release",
  verifying: "Verifying package",
  installing: "Installing kiosk",
  repairing_runtime: "Installing robot runtime",
  restarting: "Restarting kiosk",
  ready: "Ready to install",
  installed: "Update installed",
  runtime_installed: "Runtime installed",
  up_to_date: "Up to date",
  error: "Update needs attention",
  interrupted: "Update interrupted",
  rolled_back: "Previous version restored",
  preview: "Robot updates",
  idle: "Software updates",
  unavailable: "No release available",
  unconfigured: "Updates not configured",
};

export function readyVersion(status: UpdateStatus) {
  if (status.state === "ready") return status.version;
  if (status.state === "runtime_installed") return status.ready_version;
}

export function stableUpdate(status: UpdateStatus) {
  return /^\d+\.\d+\.\d+$/.test(readyVersion(status) ?? "");
}

export function latestStable(status: UpdateStatus) {
  const version = status.stable_check?.version;
  if (version) return `v${version}`;
  if (version === null || status.state === "unavailable")
    return "No stable release yet";
  // Older updaters only expose a version when an update is staged.
  if (stableUpdate(status)) return `v${readyVersion(status)}`;
  return status.state === "checking" ? "Checking…" : "Not checked";
}
