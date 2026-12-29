import packageInfo from "../../package.json" with { type: "json" };
import type { AppUpdate, PortableStatus } from "./types";

export const localAppVersion = packageInfo.version;
export type AppUpdateState = AppUpdate & { sessionOnly?: boolean };

export function appUpdateResult(update: AppUpdate, privateMode: boolean, dismissedTag: string): AppUpdateState {
  const dismissed = update.status === "update_available" && update.latest_tag === dismissedTag;
  return { ...update, sessionOnly: privateMode, status: dismissed ? "dismissed" : update.status };
}

export function sessionDismissal(update: AppUpdateState | null, privateMode: boolean): AppUpdateState | null {
  if (!shouldShowAppUpdateBanner(update) || (!privateMode && !update.sessionOnly)) return null;
  return { ...update, status: "dismissed" };
}

export function shouldShowAppUpdateBanner<T extends AppUpdate>(
  update: T | null | undefined,
): update is T & { status: "update_available" } {
  return update?.status === "update_available";
}

export function appVersionLabel(version: string): string {
  return version && !version.startsWith("v") ? `v${version}` : version;
}

export function currentAppVersionLabel(update: AppUpdate | null): string {
  return appVersionLabel(update?.current_version || localAppVersion);
}

export function portableFailure(error: unknown): PortableStatus {
  switch (error) {
    case "manual": case "private": case "security": case "permission": case "busy":
    case "conflict": case "network": case "rollback": case "recovery": return error;
    default: return "failed";
  }
}

export function portableAction(status: PortableStatus | null) {
  if (status === "ready") return "apply";
  if (status === "manual" || status === "permission" || status === "private") return "release";
  return null;
}

export type PortableStartup = "checking" | "ready" | "recovery";

export async function checkPortableStartup(confirm: () => Promise<void>): Promise<PortableStartup> {
  try {
    await confirm();
    return "ready";
  } catch {
    return "recovery";
  }
}

export function showRecoveryNotice(startup: PortableStartup, status?: PortableStatus | null) {
  return startup === "recovery" || status === "recovery";
}

export interface PortableAttempt {
  update: AppUpdate;
  status: PortableStatus;
  running: boolean;
}

export function portableView(
  update: AppUpdate | null,
  attempt: PortableAttempt | null,
  status: PortableStatus | null,
  checking: boolean,
  busy: boolean,
) {
  const release = attempt?.update ?? update;
  const banner = attempt?.update ?? (shouldShowAppUpdateBanner(update) ? update : null);
  const running = attempt?.running ?? false;
  const visibleStatus = attempt?.status ?? (busy ? "busy" : status);
  return {
    release, banner, running,
    status: checking && visibleStatus === "busy" ? null : visibleStatus,
    awaitingConfirmation: !!attempt && !running,
    disabled: checking || busy || running,
  };
}
