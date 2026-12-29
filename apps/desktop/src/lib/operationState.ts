import type { OperationSnapshot, OperationState } from "./types.ts";

export type OperationMap = ReadonlyMap<string, OperationSnapshot>;

export function isActiveOperation({ state }: { state: OperationState }): boolean {
  return state === "running" || state === "cancelling";
}

export function mergeOperationEvent(current: OperationMap, incoming: OperationSnapshot): OperationMap {
  const previous = current.get(incoming.operation_id);
  if (previous && (
    !isActiveOperation(previous) ||
    incoming.revision < previous.revision ||
    (incoming.revision === previous.revision && previous.state === "cancelling" && incoming.state === "running")
  )) return current;

  // Keep terminal revisions for late snapshots and events, including equal revisions.
  return new Map(current).set(incoming.operation_id, incoming);
}

export function reconcileActiveOperations(current: OperationMap, snapshots: OperationSnapshot[]): OperationMap {
  return snapshots.reduce(mergeOperationEvent, current);
}

export function formatSpeed(bytesPerSec?: number | null): string {
  if (bytesPerSec == null || !Number.isFinite(bytesPerSec) || bytesPerSec < 0) return "";
  const units = ["B", "KB", "MB", "GB"];
  let size = bytesPerSec;
  let index = 0;
  while (size >= 1024 && index < units.length - 1) {
    size /= 1024;
    index++;
  }
  return `${Number(size.toFixed(1))} ${units[index]}/s`;
}

export function formatEta(seconds?: number | null): string {
  if (seconds == null || !Number.isFinite(seconds) || seconds < 0) return "";
  const total = Math.floor(seconds);
  const minutes = Math.floor(total / 60);
  const clock = [minutes % 60, total % 60].map(value => String(value).padStart(2, "0")).join(":");
  return minutes >= 60 ? `${Math.floor(minutes / 60)}:${clock}` : clock;
}

export function formatElapsed(startedAtMs: number | null | undefined, nowMs: number): string {
  return startedAtMs == null ? "" : formatEta(Math.max(0, nowMs - startedAtMs) / 1000);
}

export function formatEstimatedGb(gb?: number | null, estimate = "예상"): string {
  return gb == null || !Number.isFinite(gb) || gb < 0 ? "" : `~${gb} GB (${estimate})`;
}
