import assert from "node:assert/strict";
import { test } from "node:test";
import { engineInstallToast, installCandidates, settingsDestination, isTrialStage } from "../engineSettings.ts";
import { translate, type MessageKey } from "../i18n.ts";

const video = { id: "watermark-lama", stage: "watermark_removal", installed: false } as const;
const speech = { id: "stt-whisperx", stage: "speech_recognition", installed: false } as const;

test("cancelled installs are temporary localized notices and a retry replaces them", () => {
  const engine = { id: video.id, display_name: "LaMa" };
  for (const lang of ["en", "ko", "zh-CN"] as const) {
    const t = (key: MessageKey) => translate(lang, key);
    const retry = engineInstallToast(engine, t, { ok: true });
    for (const error of ["installation cancelled", new Error("installation cancelled")]) {
      const notice = engineInstallToast(engine, t, { ok: false, error });
      assert.equal(notice.type, "info");
      assert.equal(notice.isAutoHide, true);
      assert.equal(notice.uniqueID, retry.uniqueID);
      assert.ok(notice.body !== retry.body);
      assert.ok(notice.body.includes("LaMa"));
      if (lang === "ko") assert.equal(notice.body, "LaMa 설치를 취소했습니다.");
      if (lang === "zh-CN") assert.ok(notice.body.includes("取消"));
    }
  }
});

test("real installation failures stay visible and are scoped to the affected engine", () => {
  const t = (key: MessageKey) => translate("ko", key);
  const engine = { id: video.id, display_name: "LaMa" };
  const message = "installation cancelled: cleanup failed";
  const failed = engineInstallToast(engine, t, { ok: false, error: new Error(message) });
  assert.equal(failed.type, "error");
  assert.equal(failed.body, message);
  assert.equal(failed.isAutoHide, false);
  assert.equal(failed.uniqueID, engineInstallToast(engine, t, { ok: true }).uniqueID);
  const other = engineInstallToast({ id: "upscale-tspan", display_name: "TSPAN" }, t, { ok: true });
  assert.ok(failed.uniqueID !== other.uniqueID);
});

test("navigation preserves the last category without reopening an install dialog", () => {
  const selected = settingsDestination("all", video);
  assert.equal(selected.engineId, video.id);
  assert.deepEqual(settingsDestination(selected.category), { category: video.stage });
  assert.deepEqual(settingsDestination("term_dictionaries"), { category: "term_dictionaries" });
});

test("context opens the selected engine category or translation profiles", () => {
  assert.deepEqual(settingsDestination("all", speech), { category: speech.stage, engineId: speech.id });
  assert.deepEqual(settingsDestination("all", "translation_profiles"), { category: "translation_profiles" });
});

test("installation prompts select only missing active engines and omit STT for previews", () => {
  const active = [video, speech, { ...video, id: "installed", installed: true }];
  assert.deepEqual(installCandidates(active, "preview", true, true), [video]);
  assert.deepEqual(installCandidates(active, "job", true, true), [video, speech]);
  assert.deepEqual(installCandidates(active, "job", false, true), []);
  assert.deepEqual(installCandidates(active, "job", true, false), []);
});

test("trial video stages skip the model download prompt", () => {
  for (const flag of [true, false]) {
    assert.equal(isTrialStage({ stage: "watermark_removal", dry_run_inpaint: flag }), flag);
    assert.equal(isTrialStage({ stage: "mosaic_restoration", dry_run_restore: flag }), flag);
    assert.equal(isTrialStage({ stage: "upscaling", dry_run_upscale: flag }), flag);
  }
});

test("all three languages provide the install prompt and actions", () => {
  for (const lang of ["en", "ko", "zh-CN"] as const) {
    assert.equal(translate(lang, "installPrompt").split("{names}").length, 2);
    for (const key of ["installNow", "installInline", "cancel"] as const) assert.ok(translate(lang, key).trim());
  }
  assert.equal(translate("ko", "installPrompt"), "선택한 엔진({names})이 아직 설치되지 않았습니다. 지금 설치할까요?");
});
