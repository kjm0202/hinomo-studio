import assert from "node:assert/strict";
import { test } from "node:test";
import { localAppVersion, portableView, checkPortableStartup, showRecoveryNotice, portableAction, portableFailure, appUpdateResult, appVersionLabel, currentAppVersionLabel, sessionDismissal, shouldShowAppUpdateBanner } from "../appUpdate.ts";
import { checkAppUpdate, dismissAppUpdate, openAppRelease } from "../tauriBridge.ts";
import type { AppUpdate } from "../types.ts";

test("Only an available app release shows the banner", () => {
  const update: AppUpdate = {
    status: "update_available", current_version: "1.3.0", latest_version: "1.3.1",
    latest_tag: "v1.3.1", summary: "", release_url: "", auto_check_updates: true,
  };
  assert.equal(shouldShowAppUpdateBanner(update), true);
  assert.equal(shouldShowAppUpdateBanner(null), false);
  assert.equal(shouldShowAppUpdateBanner(undefined), false);
  for (const status of ["up_to_date", "unavailable", "dismissed"] as const) {
    assert.equal(shouldShowAppUpdateBanner({ ...update, status }), false);
  }
});

test("App version labels preserve a single prefix and empty versions", () => {
  assert.equal(appVersionLabel("1.10.0"), "v1.10.0");
  assert.equal(appVersionLabel("v1.3.0"), "v1.3.0");
  assert.equal(appVersionLabel(""), "");
});

test("Browser preview keeps app update actions local", async () => {
  const preview = await checkAppUpdate(false, true);
  assert.equal(preview.status, "unavailable");
  assert.equal(preview.release_url, "");
  assert.deepEqual(await dismissAppUpdate("v1.3.1"), preview);
  await openAppRelease("https://example.org/");
});

test("Private manual results stay session-only after returning to normal mode", () => {
  const release: AppUpdate = {
    status: "update_available", current_version: "1.3.0", latest_version: "1.3.1",
    latest_tag: "v1.3.1", summary: "", release_url: "", auto_check_updates: true,
  };
  const result = appUpdateResult(release, true, "");
  const dismissed = sessionDismissal(result, false);
  assert.equal(dismissed?.status, "dismissed");
  assert.equal(shouldShowAppUpdateBanner(dismissed), false);
  assert.equal(appUpdateResult(release, false, release.latest_tag).status, "dismissed");
  assert.equal(sessionDismissal(appUpdateResult(release, false, ""), false), null);
  assert.equal(sessionDismissal(release, true)?.status, "dismissed");
});

test("Current version survives an interrupted initial update check", async () => {
  assert.equal(currentAppVersionLabel(null), `v${localAppVersion}`);
  const preview = await checkAppUpdate(false, false);
  assert.equal(currentAppVersionLabel({ ...preview, current_version: "" }), `v${localAppVersion}`);
  assert.equal(currentAppVersionLabel(preview), `v${localAppVersion}`);
});

test("Portable replacement never offers manual installation after a security failure", () => {
  assert.equal(portableAction("ready"), "apply");
  for (const code of ["private", "manual", "permission"]) {
    assert.equal(portableAction(portableFailure(code)), "release");
  }
  for (const code of ["security", "conflict", "recovery", "rollback", "busy", "network", "failed", "unexpected"]) {
    assert.equal(portableAction(portableFailure(code)), null);
  }
  for (const stage of ["downloading", "verifying", "preparing", null] as const) {
    assert.equal(portableAction(stage), null);
  }
});

test("Startup recovery survives up-to-date and unavailable release reports", async () => {
  const startup = await checkPortableStartup(async () => { throw new Error("health check failed"); });
  assert.equal(startup, "recovery");
  const preview = await checkAppUpdate(false, false);
  for (const status of ["up_to_date", "unavailable", "update_available"] as const) {
    const release = appUpdateResult({ ...preview, status, latest_tag: "v1.3.0" }, false, "");
    assert.equal(shouldShowAppUpdateBanner(release), status === "update_available");
    assert.equal(showRecoveryNotice(startup, null), true);
  }
  assert.equal(portableAction(showRecoveryNotice(startup) ? "recovery" : "ready"), null);
  assert.equal(showRecoveryNotice("ready", "recovery"), true);
  assert.equal(showRecoveryNotice("ready", "ready"), false);
});

test("Rechecking an app release disables actions without reporting active work", async () => {
  const update: AppUpdate = { ...await checkAppUpdate(false, false), status: "update_available", latest_tag: "v1.3.1" };
  const checking = portableView(update, null, "ready", true, false);
  assert.equal(checking.disabled, true);
  assert.equal(checking.status, "ready");
  assert.equal(checking.banner, update);
  assert.equal(portableView(update, null, "busy", true, false).status, null);
  assert.equal(portableView(update, null, "ready", false, true).status, "busy");
  assert.equal(portableView(update, null, "ready", false, false).disabled, false);
});

test("A dismissed release keeps its progress and failure banner until acknowledged", async () => {
  const update: AppUpdate = { ...await checkAppUpdate(false, false), status: "dismissed", latest_tag: "v1.3.1" };
  assert.equal(portableView(update, null, "ready", false, false).banner, null);
  for (const status of ["downloading", "verifying", "preparing"] as const) {
    const progress = portableView(update, { update, status, running: true }, null, false, false);
    assert.equal(progress.banner, update);
    assert.equal(progress.status, status);
    assert.equal(progress.awaitingConfirmation, false);
    assert.equal(progress.disabled, true);
  }
  const attempt = { update, status: "network" as const, running: false };
  for (const report of [update, null, { ...update, status: "up_to_date" as const }]) {
    const failed = portableView(report, attempt, null, false, true);
    assert.equal(failed.banner, update);
    assert.equal(failed.status, "network");
    assert.equal(failed.awaitingConfirmation, true);
  }
  assert.equal(portableView(update, null, null, false, false).banner, null);
});
