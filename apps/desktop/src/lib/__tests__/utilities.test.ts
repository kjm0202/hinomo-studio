import type { MessageKey } from "../i18n.ts";
import type { MaskPreset, Preferences } from "../preferences.ts";
import type { PresetGoal } from "../hardwarePresets.ts";
import type { SystemResourcesInfo } from "../types.ts";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { createEngineCatalog, installationCounts, sourceGroup, sourcePresentation, withEngineFolder } from "../engineSettings.ts";
import { translations, translate } from "../i18n.ts";
import { clampTimecode, parseTimecode, formatTimecode } from "../timecode.ts";
import {
  outputDirectoryBinding,
  readPreferences,
  updatePreferences,
  saveMaskPreset,
  loadMaskPreset,
  deleteMaskPreset,
  sourceDirectory,
} from "../preferences.ts";
import { createPowerCountdown } from "../powerCountdown.ts";
import type { PowerCountdownEvent, SchedulePowerActionInput } from "../types.ts";
import { approvedFor, httpsOrigin } from "../remoteApproval.ts";
import { clipTime } from "../timecode.ts";
import { isTerminalJobState, trackQueue } from "../jobState.ts";
import { detectionDefaults, detectionInput } from "../watermarkDetection.ts";
import { painterPreset, recommendPreset, seedOffloadMinimum } from "../hardwarePresets.ts";

test("SeedVR2 uses the offload floor only for eligible output dimensions and settings", () => {
  const limits = { min_free_mb: 11264, max_output_pixels: 2560 * 1440 };
  const media = { width: 720, height: 1280 };
  const real = { scale: 2, precision: "fp8", batch_size: 1, dry_run_upscale: false } as const;
  assert.equal(seedOffloadMinimum(limits, media, real), 11264);
  assert.equal(seedOffloadMinimum(undefined, media, real), undefined);
  assert.equal(seedOffloadMinimum(limits, null, real), undefined);
  assert.equal(seedOffloadMinimum(limits, { ...media, height: 0 }, real), undefined);
  assert.equal(seedOffloadMinimum(limits, media, { ...real, scale: 4 }), undefined);
  assert.equal(seedOffloadMinimum(limits, media, { ...real, batch_size: 5 }), undefined);
  assert.equal(seedOffloadMinimum(limits, media, { ...real, precision: "fp16" }), undefined);
  assert.equal(seedOffloadMinimum(limits, media, { ...real, dry_run_upscale: true }), undefined);
});

test("All languages cover every message", () => {
  for (const lang of ["en", "ko", "zh-CN"] as const) {
    assert.deepEqual(Object.keys(translations[lang]), Object.keys(translations.en));
    for (const key of Object.keys(translations.en) as MessageKey[])
      assert.ok(translate(lang, key).trim());
  }
  assert.equal(translate("en", "loadVideo"), "Load Video");
  assert.equal(translate("ko", "skipCheck"), "\uc0ac\uc804 \uac80\uc0ac \uac74\ub108\ub6f0\uae30");
  assert.equal(translate("zh-CN", "loadVideo"), "\u52a0\u8f7d\u89c6\u9891");
});

test("Timecode round trip, bounds and invalid input", () => {
  for (const ms of [0, 1, 993, 60000, 3599999, 3600000, 360000123]) {
    assert.equal(parseTimecode(formatTimecode(ms)), ms);
  }
  assert.equal(formatTimecode(61000), "01:01");
  assert.equal(formatTimecode(3661000), "01:01:01");
  assert.equal(parseTimecode("01:23.5"), 83500);
  assert.equal(parseTimecode("02:00", 5000), 5000);
  assert.equal(clampTimecode(-1), 0);
  for (const input of ["", "1", "00:60", "01:60:00", "-01:00", "00:00.1234"]) {
    assert.equal(parseTimecode(input), null);
  }
});

test("Preferences survive reload and reject corrupt storage", () => {
  const storage = new Map();
  const localStorage = {
    getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => storage.set(key, value),
  };
  Object.defineProperty(globalThis, "localStorage", { value: localStorage, configurable: true });
  const defaults = readPreferences();
  assert.equal(defaults.language, "en");
  assert.equal(defaults.powerAction, "none");
  assert.equal(defaults.onlyIfAllSucceeded, true);
  const changes: Partial<Preferences> = {
    language: "zh-CN",
    outputDirectory: "/out",
    sameAsSource: true,
    checkpointMode: "near_lossless_nvenc",
    powerAction: "sleep",
    onlyIfAllSucceeded: false,
  };
  updatePreferences(changes);
  assert.deepEqual(readPreferences(), { ...defaults, ...changes });
  const preset: MaskPreset = {
    name: "mask",
    maskRegions: [[0, 0, 0.2, 0.2]],
    keepZones: [[0.5, 0, 0.5, 1]],
  };
  saveMaskPreset(preset);
  assert.deepEqual(loadMaskPreset("mask"), preset);
  assert.equal(saveMaskPreset({ ...preset, name: " mask ", keepZones: [] }).length, 1);
  assert.deepEqual(loadMaskPreset("mask")?.keepZones, []);
  assert.throws(() => saveMaskPreset({ ...preset, maskRegions: [[1, 0, 1, 1]] }));
  assert.deepEqual(deleteMaskPreset("mask"), []);
  assert.equal(loadMaskPreset("mask"), undefined);
  assert.deepEqual(readPreferences(), { ...defaults, ...changes });
  storage.set("hinomo.preferences", "bad");
  assert.deepEqual(readPreferences(), defaults);
  storage.set("hinomo.preferences", '{"powerAction":"invalid","maskPresets":[null]}');
  assert.deepEqual(readPreferences(), defaults);
});

test("Same-as-source handles drive roots and nested paths", () => {
  assert.equal(sourceDirectory("D:\\video.mp4"), "D:\\");
  assert.equal(sourceDirectory("D:\\media\\video.mp4"), "D:\\media");
  assert.equal(sourceDirectory("/video.mp4"), "/");
  assert.equal(sourceDirectory("relative.mp4"), "");
});

test("Hardware matrix uses total VRAM, RAM, goal and detection", () => {
  const system: SystemResourcesInfo = {
    detected: true,
    tier: "gb16",
    total_vram_mb: 16384,
    available_vram_mb: 16384,
    total_ram_gb: 32,
  };
  const pick = (changes: Partial<SystemResourcesInfo>, goal: PresetGoal = "max_quality") =>
    recommendPreset({ ...system, ...changes }, goal).upscale;
  assert.equal(pick({}), "upscale-seedvr2-3b");
  assert.equal(pick({}, "balanced"), "upscale-seedvr2-3b");
  assert.equal(pick({}, "fast"), "upscale-flashvsr-plus");
  assert.equal(pick({ total_ram_gb: 24 }), "upscale-seedvr2-3b");
  assert.equal(pick({ total_ram_gb: 8 }), "upscale-tspan");
  assert.equal(pick({ available_vram_mb: 8192 }, "balanced"), "upscale-seedvr2-3b");
  assert.equal(pick({ available_vram_mb: 8191 }), "upscale-seedvr2-3b");
  assert.equal(pick({ total_vram_mb: 15359 }), "upscale-seedvr2-3b");
  assert.equal(pick({ total_vram_mb: 15360, total_ram_gb: 30 }), "upscale-seedvr2-3b");
  assert.equal(pick({ total_ram_gb: 29 }), "upscale-seedvr2-3b");
  const gpu = { ...system, total_vram_mb: 16303, available_vram_mb: 4096, total_ram_gb: 31 };
  const radeon = { ...gpu, gpu_arch: "gfx1030", compute_backend: "rocm", available_vram_mb: 15000 };
  for (const goal of ["fast", "balanced", "max_quality"] as const) {
    assert.deepEqual(recommendPreset(radeon, goal), recommendPreset(gpu, goal));
  }
  const maximum = recommendPreset(gpu, "max_quality");
  assert.equal(maximum.upscale, "upscale-seedvr2-3b");
  assert.equal(maximum.mosaic, "mosaic-kukkiri-kiyo-ltx-v12");
  assert.equal(maximum.mosaicSensitivity, "high");
  assert.equal(recommendPreset(gpu, "balanced").mosaic, "mosaic-kukkiri-kiyo-v4");
  assert.equal(recommendPreset(gpu, "fast").mosaic, "mosaic-kukkiri-kiyo-v4");
  const catalog = readFileSync(new URL("../../../../../catalog/engines.toml", import.meta.url), "utf8");
  const minimum = (id: string) => Number(catalog.split('id = "' + id + '"')[1]?.split("[[")[0].match(/min_vram_mb\s*=\s*(\d+)/)?.[1]);
  assert.equal(minimum(maximum.upscale), 8192);
  assert.equal(minimum("upscale-seedvr2-7b"), 16384);
  assert.ok(minimum("upscale-seedvr2-7b") > gpu.total_vram_mb);
  for (const [vram, ram, expected] of [
    [15360, 30, "upscale-seedvr2-3b"], [16303, 31, "upscale-seedvr2-3b"],
    [20479, 32, "upscale-seedvr2-3b"], [20480, 29, "upscale-seedvr2-3b"],
    [20480, 30, "upscale-seedvr2-7b"], [24576, 32, "upscale-seedvr2-7b"],
  ] as const) {
    const available = vram - 2048;
    const preset = recommendPreset({ ...system, total_vram_mb: vram, available_vram_mb: available, total_ram_gb: ram }, "max_quality");
    assert.equal(preset.upscale, expected);
    assert.equal(preset.mosaic, "mosaic-kukkiri-kiyo-ltx-v12");
    for (const id of [preset.mosaic, preset.upscale, preset.watermark]) assert.ok(minimum(id) <= available);
  }
  const unknown = { ...system, detected: false };
  const goals = ["fast", "balanced", "max_quality"] as const;
  const presets = goals.map(goal => recommendPreset(unknown, goal));
  assert.deepEqual(presets.map(p => p.tile), [256, 512, 512]);
  assert.deepEqual(presets.map(p => p.upscale), ["upscale-tspan", "upscale-tspan", "upscale-flashvsr-plus"]);
  assert.deepEqual(presets.map(p => p.mosaicSensitivity), ["low", "medium", "high"]);
});

test("private recovery policy names both actions in every locale", () => {
  for (const messages of Object.values(translations)) {
    assert.ok(messages.privacy.includes("SQLite"));
    assert.ok(messages.guideRecovery.includes(messages.recover));
    assert.ok(messages.guideRecovery.includes(messages.discard));
  }
});

test("private approval is limited to one selected file", () => {
  const a = { id: "once", source: "one.mp4", profileId: "p", origin: "https://a.invalid" };
  assert.equal(approvedFor(a, "p", a.origin, ["one.mp4", "two.mp4"]), null);
  assert.equal(approvedFor(a, "p", a.origin, ["two.mp4"]), null);
  assert.equal(approvedFor(a, "p", a.origin, ["one.mp4"]), a);
});

test("approval is bound to the normalized profile origin", () => {
  const a = { id: "once", source: "one", profileId: "p", origin: "https://a.invalid" };
  assert.equal(httpsOrigin("https://A.invalid:443/v1"), a.origin);
  assert.equal(httpsOrigin("http://a.invalid"), null);
  assert.equal(approvedFor(a, "p", httpsOrigin("https://b.invalid"), ["one"]), null);
  assert.equal(approvedFor(a, "p", httpsOrigin("https://a.invalid:444"), ["one"]), null);
  assert.equal(approvedFor(a, "other", a.origin, ["one"]), null);
});

test("interrupted is inactive and standalone resume starts queue tracking", () => {
  assert.ok(isTerminalJobState("interrupted"));
  assert.equal(isTerminalJobState("running"), false);
  assert.deepEqual(trackQueue({ ids: ["regular"], failed: true }, ["private", "private"]),
    { ids: ["regular", "private"], failed: true });
  assert.deepEqual(trackQueue(null, ["resumed"]), { ids: ["resumed"], failed: false });
});

test("unknown duration and out-of-bounds clips cannot silently truncate", () => {
  assert.equal(clipTime("01:00", 0), null);
  assert.equal(clipTime("01:00", 10000), null);
  assert.equal(clipTime("01:00", 65000), 60000);
  assert.equal(clipTime(formatTimecode(parseTimecode("01:00", 55000)!), 55000), 55000);
});

test("auto and florence2 require a target or prompt without a manual mask", () => {
  for (const backend of ["auto", "florence2"] as const) {
    const input = { ...detectionDefaults, enabled: true, backend, preserve_texts: "subtitle" };
    assert.equal(detectionInput(input), null);
    assert.equal(detectionInput({ ...input, prompts: " , ", target_texts: "  " }), null);
    assert.ok(detectionInput(input, true));
    assert.ok(detectionInput({ ...input, target_texts: "logo" }));
    assert.ok(detectionInput({ ...input, prompts: "logo" }));
  }
});

test("OCR rejects empty targets and omits stale visual prompts", () => {
  const input = { ...detectionDefaults, enabled: true, backend: "ocr" as const, prompts: "logo" };
  for (const target_texts of ["", "  , ", "re:"]) {
    assert.equal(detectionInput({ ...input, target_texts }), null);
  }
  const valid = detectionInput({ ...input, target_texts: " logo , stamp " });
  assert.deepEqual(valid?.target_texts, ["logo", "stamp"]);
  assert.ok(valid && !("prompts" in valid));
  assert.deepEqual(detectionInput({ ...input, backend: "dry_run" })?.prompts, ["logo"]);
});

test("ProPainterX applies hardware recommendations including crop padding", () => {
  for (const [tier, neighbor_length, subvideo_length, crop_padding] of [
    ["below8_gb", 6, 40, 32], ["gb8", 6, 40, 32], ["gb12", 8, 60, 64],
    ["gb16", 10, 80, 64], ["gb24_plus", 10, 80, 64],
  ] as const) {
    assert.deepEqual(painterPreset({ tier, recommended_params: {} }), { neighbor_length, subvideo_length, crop_padding });
  }
  const custom = { neighbor_length: 7, subvideo_length: 48, crop_padding: 40 };
  assert.deepEqual(painterPreset({ tier: "gb8", recommended_params: { "watermark-propainterx": custom } }), custom);
});

test("private output edits and picker results never reach saved preferences", () => {
  const writes: string[] = [];
  const storage = new Map<string, string>();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (key: string) => storage.get(key) ?? null,
      setItem: (key: string, value: string) => {
        writes.push(value);
        storage.set(key, value);
      },
    },
  });
  let session = "";
  const output = (privateMode: boolean) => outputDirectoryBinding(
    privateMode, readPreferences().outputDirectory, session, value => { session = value; }, updatePreferences,
  );
  output(false).onChange("/ordinary");
  const saved = storage.get("hinomo.preferences");
  assert.equal(output(true).value, "");
  output(true).onChange("/private/typed");
  assert.equal(output(true).value, "/private/typed");
  output(true).onChange("/private/picked");
  assert.equal(output(true).value, "/private/picked");
  assert.equal(storage.get("hinomo.preferences"), saved);
  assert.equal(writes.length, 1);
  updatePreferences({ sameAsSource: true });
  assert.equal(output(false).value, "/ordinary");
  session = "";
  assert.equal(output(true).value, "");
  assert.equal(readPreferences().outputDirectory, "/ordinary");
  assert.ok(writes.every(value => !value.includes("/private/")));
});

test("queue power requires a live subscription and displays a cancellable reservation without a tick", async () => {
  const input: SchedulePowerActionInput = { action: "sleep", tracked_job_ids: ["job"], grace_seconds: 60 };
  const displayed: (PowerCountdownEvent | null)[] = [];
  let calls = 0;
  let cancels = 0;
  const power = createPowerCountdown(async request => {
    calls++;
    return { scheduled: true, action: request.action, status: "countdown" };
  }, async () => { cancels++; return true; }, event => displayed.push(event));
  assert.equal(await power.schedule(false, input), false);
  assert.equal(calls, 0);
  assert.equal(displayed.length, 0);
  assert.equal(await power.schedule(true, input), true);
  assert.equal(calls, 1);
  assert.equal(displayed.at(-1)?.remaining_seconds, 60);
  power.receive({ action: "sleep", status: "countdown", remaining_seconds: 59, message: null });
  assert.equal(displayed.at(-1)?.remaining_seconds, 59);
  await power.cancel();
  assert.equal(cancels, 1);
  assert.equal(displayed.at(-1), null);
});

test("a late power response cannot revive an already cancelled countdown", async () => {
  const displayed: (PowerCountdownEvent | null)[] = [];
  const power = createPowerCountdown(async ({ action }) => ({
    scheduled: true, action, status: "countdown",
  }), async () => true, event => displayed.push(event));
  const pending = power.schedule(true, { action: "sleep", tracked_job_ids: ["job"] });
  power.receive({ action: "sleep", status: "cancelled", remaining_seconds: 0, message: null });
  await pending;
  assert.deepEqual(displayed, [null]);
});

test("Optional SDK counts stay separate, including when registered", () => {
  for (const registered of [false, true]) {
    assert.deepEqual(installationCounts([
      { installed: true, byob: false },
      { installed: false, byob: false },
      { installed: registered, byob: true },
    ]), { installed: 1, total: 2, registered: Number(registered), optional: 1 });
  }
});

test("Changing source ownership preserves the independently chosen model folder", () => {
  const original = { custom_root: "install", external_source_dir: null, custom_model_dir: "models" };
  const connected = withEngineFolder(original, "external_source_dir", "checkout");
  assert.equal(connected.custom_root, null);
  assert.equal(connected.external_source_dir, "checkout");
  assert.deepEqual(withEngineFolder(connected, "custom_root", "install"), original);
  assert.equal(withEngineFolder(connected, "custom_model_dir", null).external_source_dir, "checkout");
  assert.equal(withEngineFolder(connected, "custom_root", null).external_source_dir, null);
});

test("Engine setup and update notices distinguish optional and unverified features", () => {
  for (const language of ["en", "ko", "zh-CN"] as const) {
    assert.ok(translate(language, "byobHint").includes("MPC-BE"));
    assert.ok(translate(language, "extraSetupDiffueraser").includes("model_index.json"));
    assert.ok(translate(language, "updateUnavailable") !== translate(language, "upstreamNew"));
    assert.ok(translate(language, "oneClickBadge") !== translate(language, "extraSetupBadge"));
  }
  assert.equal(translate("ko", "keepPinned"), "현재 검증 버전 유지");
  assert.equal(translate("ko", "optionalUnset"), "선택 기능 · 미설정");
});

test("Private mode is synchronized by the app even when engine settings are unmounted", () => {
  const app = readFileSync(new URL("../../App.tsx", import.meta.url), "utf8");
  const bridge = readFileSync(new URL("../tauriBridge.ts", import.meta.url), "utf8");
  const page = readFileSync(new URL("../../pages/EngineSettingsPage.tsx", import.meta.url), "utf8");
  assert.ok(app.includes("onPrivateModeChange={changePrivateMode}"));
  assert.ok(app.includes("syncPrivateMode(enabled)"));
  assert.ok(bridge.includes('invoke<void>("set_private_mode", { privateMode })'));
  assert.ok(page.includes("checkEngineUpdates(privateMode, false)"));
  assert.ok(page.includes("checkEngineUpdates(privateMode, true)"));
});

test("Install dialog and cards show the effective source and lock environment overrides", () => {
  assert.deepEqual(sourcePresentation("env"), { label: "envSource", unverified: true, locked: true });
  assert.deepEqual(sourcePresentation("external"), { label: "existingSource", unverified: true, locked: false });
  for (const origin of ["managed", "custom_root"] as const) {
    assert.equal(sourcePresentation(origin).unverified, false);
  }
  for (const language of ["en", "ko", "zh-CN"] as const) {
    assert.ok(translate(language, "envSource") !== translate(language, "recommendedPath"));
    assert.ok(translate(language, "unverifiedSource") !== translate(language, "sourceInfo"));
  }
  assert.equal(translate("ko", "unverifiedSource"), "외부 소스 · 미검증");
  const page = readFileSync(new URL("../../pages/EngineSettingsPage.tsx", import.meta.url), "utf8");
  assert.ok(page.includes("<EngineFolders engine={licenseDialogEngine}"));
  assert.ok(page.includes("<EngineFolders engine={engine}"));
});

test("SeedVR2 installation stays locked until the saved paths reach the catalog", async () => {
  const seed = "upscale-seedvr2-3b";
  const sibling = "upscale-seedvr2-7b";
  const paths = { external_source_dir: "checkout", custom_root: null, custom_model_dir: null };
  let locks: ReadonlySet<string> = new Set();
  let displayed = "managed";
  let saves = 0;
  const loads: Array<(items: string[]) => void> = [];
  const catalog = createEngineCatalog<string>(
    () => new Promise(resolve => loads.push(resolve)),
    async () => { saves++; },
    items => { displayed = items[0]; },
    groups => { locks = groups; },
  );
  const old = catalog.refresh();
  const pending = catalog.changePaths(seed, paths);
  await Promise.resolve();
  assert.equal(saves, 1);
  assert.equal(loads.length, 2);
  assert.ok(locks.has(sourceGroup(seed)) && locks.has(sourceGroup(sibling)));
  assert.ok(!locks.has(sourceGroup("watermark-propainterx")));
  await catalog.changePaths(sibling, paths);
  assert.equal(saves, 1);
  loads[1](["external"]);
  await pending;
  assert.equal(locks.size, 0);
  loads[0](["managed"]);
  await old;
  assert.equal(displayed, "external");
});

test("A failed catalog refresh keeps installation blocked until a successful retry", async () => {
  let locks: ReadonlySet<string> = new Set();
  let fail = true;
  const catalog = createEngineCatalog(
    async () => { if (fail) throw new Error("unavailable"); return []; },
    async () => {}, () => {}, groups => { locks = groups; },
  );
  const id = "watermark-propainterx";
  await catalog.changePaths(id, { custom_root: "new", external_source_dir: null, custom_model_dir: null })
    .catch(error => assert.equal(error.message, "unavailable"));
  assert.ok(locks.has(id));
  fail = false;
  await catalog.refresh();
  assert.equal(locks.size, 0);
});
