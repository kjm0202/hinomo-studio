import assert from "node:assert/strict";
import { test } from "node:test";
import { editSize, resolveUpscaleOutput } from "../upscaleOutput.ts";

const hd = { width: 1280, height: 720 };
const custom = { width: "1920", height: "1080", lockAspect: true };

test("multipliers keep per-file sizing and expose the native AI pass", () => {
  for (const [scale, native, width, height] of [
    [1.5, 2, 1920, 1080], [2, 2, 2560, 1440],
    [3, 4, 3840, 2160], [4, 4, 5120, 2880],
  ] as const) {
    const plan = resolveUpscaleOutput(scale, hd);
    assert.deepEqual(plan.params, { scale });
    assert.deepEqual(plan.size, { width, height });
    assert.equal(plan.nativeScale, native);
    assert.equal(plan.usesLanczos, scale !== native);
    assert.equal(plan.error, null);
  }
  assert.deepEqual(resolveUpscaleOutput(1.5, null).params, { scale: 1.5 });
  assert.deepEqual(resolveUpscaleOutput(1.5, { width: 854, height: 480 }).size, { width: 1282, height: 720 });
});

test("custom dimensions select the smallest model covering both axes", () => {
  const plan = resolveUpscaleOutput(custom, hd);
  assert.deepEqual(plan.params, { output_size: { width: 1920, height: 1080 } });
  assert.equal(plan.nativeScale, 2);
  assert.equal(plan.usesLanczos, true);
  assert.equal(plan.changesAspect, false);
  assert.equal(resolveUpscaleOutput(custom, null).error, null);
  const taller = resolveUpscaleOutput({ ...custom, height: "1600", lockAspect: false }, hd);
  assert.equal(taller.nativeScale, 4);
  assert.equal(taller.changesAspect, true);
  for (const factor of [2, 4]) {
    const exact = editSize(custom, hd, "width", String(hd.width * factor));
    assert.equal(resolveUpscaleOutput(exact, hd).usesLanczos, false);
  }
});

test("editing either dimension preserves the source aspect ratio until unlocked", () => {
  assert.equal(editSize(custom, hd, "width", "2048").height, "1152");
  assert.equal(editSize(custom, hd, "height", "1440").width, "2560");
  assert.equal(editSize(custom, hd, "width", "1602").height, "902");
  assert.equal(editSize({ ...custom, lockAspect: false }, hd, "height", "1440").width, "1920");
});

test("invalid, incomplete and oversized custom resolutions surface a validation error", () => {
  for (const width of ["", "0", "1921", "-2", "12.5", "2e3", "NaN", "4294967296"]) {
    assert.equal(resolveUpscaleOutput({ ...custom, width }, hd).error, "invalidOutputSize");
  }
  assert.equal(resolveUpscaleOutput({ ...custom, width: "5122" }, hd).error, "outputTooLarge");
  assert.equal(resolveUpscaleOutput({ ...custom, height: "2882" }, hd).error, "outputTooLarge");
});
