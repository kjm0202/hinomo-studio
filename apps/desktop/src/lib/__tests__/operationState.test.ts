import assert from "node:assert/strict";
import { test } from "node:test";
import type { OperationSnapshot } from "../types.ts";
import {
  formatElapsed, formatEstimatedGb, formatEta, formatSpeed, isActiveOperation,
  mergeOperationEvent, reconcileActiveOperations,
} from "../operationState.ts";

const install: OperationSnapshot = {
  operation_id: "a", kind: "install", revision: 2, state: "running", phase: "download", message: "",
};

test("late snapshots preserve newer events and restore independent operations", () => {
  const current = mergeOperationEvent(new Map(), install);
  const preview = { ...install, operation_id: "b", kind: "preview" as const };
  const restored = reconcileActiveOperations(current, [{ ...install, revision: 1 }, preview]);
  assert.equal(restored.get("a"), install);
  assert.equal(restored.get("b"), preview);
  assert.equal(current.size, 1);
  assert.equal(mergeOperationEvent(restored, { ...install, revision: 0 }), restored);
});

test("terminal operations cannot be revived by a delayed snapshot or event", () => {
  for (const state of ["cancelled", "completed", "failed"] as const) {
    const ended = mergeOperationEvent(new Map(), { ...install, state, revision: 3 });
    assert.deepEqual(Array.from(ended.values()).filter(isActiveOperation), []);
    assert.equal(reconcileActiveOperations(ended, [install]), ended);
    assert.equal(mergeOperationEvent(ended, { ...install, revision: 3 }), ended);
    assert.equal(mergeOperationEvent(ended, { ...install, revision: 4 }), ended);
  }
});

test("equal revisions cannot undo cancellation", () => {
  const current = mergeOperationEvent(new Map(), { ...install, state: "cancelling" });
  assert.equal(mergeOperationEvent(current, install), current);
  assert.equal(mergeOperationEvent(current, { ...install, state: "cancelled" }).get("a")?.state, "cancelled");
});

test("metrics distinguish unknown, zero and estimates", () => {
  assert.equal(formatSpeed(null), "");
  assert.equal(formatSpeed(0), "0 B/s");
  assert.equal(formatSpeed(1572864), "1.5 MB/s");
  assert.equal(formatEta(3661), "1:01:01");
  assert.equal(formatEta(null), "");
  assert.equal(formatElapsed(1000, 85000), "01:24");
  assert.equal(formatElapsed(null, 85000), "");
  assert.equal(formatEstimatedGb(17), "~17 GB (예상)");
  assert.equal(formatEstimatedGb(null), "");
});
