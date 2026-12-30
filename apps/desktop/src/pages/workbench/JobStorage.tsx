import { useCallback, useEffect, useRef, useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { CheckboxInput } from "@astryxdesign/core/CheckboxInput";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { Divider } from "@astryxdesign/core/Divider";
import { HStack, VStack } from "@astryxdesign/core/Layout";
import { Selector } from "@astryxdesign/core/Selector";
import { Text } from "@astryxdesign/core/Text";
import { useToast } from "@astryxdesign/core/Toast";
import { stageNames, useTranslation } from "../../lib/language";
import { isTerminalJobState } from "../../lib/jobState";
import { readPreferences, updatePreferences } from "../../lib/preferences";
import {
  deleteCheckpoint, getJobStorage, openCheckpointFolder, removeJobHistory, setCheckpointRetention,
} from "../../lib/tauriBridge";
import type { CheckpointFile, JobStorage, JobSummary } from "../../lib/types";
import { CheckpointPreview } from "./CheckpointPreview";

type Confirm =
  | { kind: "files"; files: CheckpointFile[] }
  | { kind: "history"; jobs: JobSummary[]; all: boolean; skip: boolean;
      files: CheckpointFile[]; deleteFiles: boolean }
  | { kind: "retention"; days: number };

const fileName = (path: string) => path.split(/[\\/]/).pop() || path;
const volume = (files: CheckpointFile[]) => {
  const total = files.reduce((sum, file) => sum + file.bytes, 0);
  const unit = total < 1000 ? 0 : Math.min(4, Math.floor(Math.log10(total) / 3));
  return (total / 1000 ** unit).toLocaleString(undefined, { maximumFractionDigits: 2 })
    + " " + ["B", "KB", "MB", "GB", "TB"][unit];
};
const stopped = (job: JobSummary) => !job.private_mode && ["failed", "interrupted", "cancelled"].includes(job.state);

export function useJobStorage(
  jobs: JobSummary[],
  refreshJobs: () => Promise<void>,
  busy: boolean,
  onHistoryRemoved: (removed: JobSummary[]) => void,
) {
  const t = useTranslation();
  const toast = useToast();
  const [data, setData] = useState<JobStorage>();
  const [error, setError] = useState("");
  const [preview, setPreview] = useState<CheckpointFile>();
  const [confirmation, setConfirmation] = useState<Confirm>();
  const [saving, setSaving] = useState(false);
  const [inspecting, setInspecting] = useState(false);
  const [skipPrompt, setSkipPrompt] = useState(() => readPreferences().skipHistoryConfirmation);
  const generation = useRef(0);
  // Progress ticks never require another filesystem scan.
  const version = jobs.filter(stopped).map(job => [job.id, job.state, job.run_generation].join("/")).join(",");
  const reload = useCallback(async () => {
    const token = ++generation.current;
    try {
      const storage = await getJobStorage();
      if (generation.current === token) {
        setData(storage);
        setError("");
      }
    } catch (e) {
      if (generation.current === token) {
        setData(undefined);
        setError(String(e));
      }
    }
  }, []);
  useEffect(() => {
    void reload();
    return () => { generation.current++; };
  }, [version, reload]);

  const history = jobs.filter(job => isTerminalJobState(job.state));
  // Saved files outlive their queue entries. Hide stale snapshots during resume.
  const active = new Set(jobs.filter(job => !isTerminalJobState(job.state)).map(job => job.id));
  const files = (data?.files ?? []).filter(file => !active.has(file.job_id));
  const report = (e: unknown) => toast({ body: String(e), type: "error", uniqueID: "storage-error" });
  const refresh = async () => {
    await refreshJobs().catch(report);
    await reload();
  };
  const openFolder = (file: CheckpointFile) => { void openCheckpointFolder(file).catch(report); };
  const remove = (items: CheckpointFile[]) => setConfirmation({ kind: "files", files: items });
  const locked = saving || busy || inspecting;
  const apply = async (action: Confirm) => {
    if (locked) return;
    setSaving(true);
    try {
      if (action.kind === "files") {
        const deleted: CheckpointFile[] = [];
        let failure = "";
        for (const file of action.files) {
          try {
            await deleteCheckpoint(file);
            deleted.push(file);
          } catch (e) { failure = String(e); }
        }
        if (deleted.length) toast({
          body: t("fileDeleted").replace("{count}", String(deleted.length)).replace("{size}", volume(deleted)),
          uniqueID: "storage-deleted",
        });
        if (failure) report(t("fileDeleteFailed") + " " + failure);
      } else if (action.kind === "history") {
        const failed = await removeJobHistory(action.jobs, action.deleteFiles ? action.files : []);
        onHistoryRemoved(action.jobs);
        if (failed) report(t("historyFilesFailed").replace("{count}", String(failed)));
        else if (action.deleteFiles) toast({
          body: t("fileDeleted").replace("{count}", String(action.files.length)).replace("{size}", volume(action.files)),
          uniqueID: "storage-deleted",
        });
        if (!action.all && action.skip !== skipPrompt) {
          try {
            updatePreferences({ skipHistoryConfirmation: action.skip });
            setSkipPrompt(action.skip);
          } catch {
            report(t("storageError"));
          }
        }
      } else {
        await setCheckpointRetention(action.days);
      }
      setConfirmation(undefined);
    } catch (e) {
      if (action.kind === "history") {
        setConfirmation(undefined);
        report(t("historyChanged"));
      } else report(e);
    }
    finally {
      await refresh();
      setSaving(false);
    }
  };

  const requestHistory = async (targets: JobSummary[], all: boolean, showPrompt = false) => {
    if (locked || !targets.length || targets.some(job => !isTerminalJobState(job.state))) return;
    // Fetch a fresh snapshot before deciding whether to skip the single-job
    // prompt. Files kept from other, already removed jobs are never in scope.
    const ids = new Set(targets.filter(stopped).map(job => job.id));
    let linked: CheckpointFile[] = [];
    if (ids.size) {
      setInspecting(true);
      try {
        const storage = await getJobStorage();
        linked = storage.files.filter(file => ids.has(file.job_id));
      } catch {
        report(t("historyScanFailed"));
        return;
      } finally {
        setInspecting(false);
      }
    }
    const action: Confirm = {
      kind: "history", jobs: targets, all, skip: skipPrompt, files: linked, deleteFiles: false,
    };
    if (!all && !linked.length && skipPrompt && !showPrompt) await apply(action);
    else setConfirmation(action);
  };
  const removeHistory = (job: JobSummary, showPrompt: boolean) => void requestHistory([job], false, showPrompt);
  const clearHistory = () => void requestHistory(history, true);

  const renderFile = (file: CheckpointFile) => (
    <HStack key={file.path} wrap="wrap" gap={2} vAlign="center" hAlign="between">
      <Text type="supporting" weight="semibold">
        {t(stageNames[file.stage])} · {volume([file])}
      </Text>
      <HStack gap={1} wrap="wrap">
        <Button size="sm" label={t("browseFrame")} onClick={() => setPreview(file)} />
        <Button size="sm" label={t("openEngineFolder")} variant="ghost" onClick={() => openFolder(file)} />
        <Button size="sm" label={t("intermediateDelete")} variant="ghost"
          isDisabled={locked} onClick={() => remove([file])} />
      </HStack>
    </HStack>
  );
  const renderJob = (job: JobSummary) => {
    if (!data || !stopped(job)) return null;
    const saved = files.filter(file => file.job_id === job.id);
    return saved.length ? (
      <VStack gap={1}>
        {saved.length > 1 && <Text type="supporting">{t("intermediates")} · {volume(saved)}</Text>}
        {saved.map(renderFile)}
      </VStack>
    ) : null;
  };
  const panel = (
    <VStack gap={3} style={{ overflowWrap: "anywhere" }}>
      {error && <Text>{error}</Text>}
      {data && <>
        <HStack hAlign="between" gap={2} vAlign="center" wrap="wrap">
          <Text weight="semibold">{t("intermediates")} · {files.length} · {volume(files)}</Text>
          <Button size="sm" label={t("intermediateDeleteAll")} variant="secondary"
            isDisabled={locked || !files.length} onClick={() => remove(files)} />
        </HStack>
        <Selector size="sm" label={t("retention")} value={String(data.retention_days)}
          isDisabled={locked}
          options={[0, 7, 30].map(days => ({
            label: days ? t("daysOld").replace("{days}", String(days)) : t("keepForever"),
            value: String(days),
          }))}
          onChange={value => {
            if (Number(value) !== data.retention_days) setConfirmation({ kind: "retention", days: Number(value) });
          }} />
        {!files.length && <Text type="supporting">{t("fileEmpty")}</Text>}
        {files.map(file => (
          <VStack key={file.path} gap={1}>
            <Divider />
            <Text weight="semibold">{file.source_name}</Text>
            <Text type="supporting" color="secondary">
              {fileName(file.path)} · {new Date(file.modified_ms).toLocaleString()} · {file.job_id.slice(0, 12)}
            </Text>
            {renderFile(file)}
          </VStack>
        ))}
      </>}
    </VStack>
  );

  const dismiss = () => { if (!saving) setConfirmation(undefined); };
  const title = confirmation?.kind === "retention" ? t("applyRetention")
    : confirmation?.kind === "history" ? t(confirmation.all ? "clearHistoryTitle" : "forgetTitle")
    : confirmation?.files.length === 1 ? t("intermediateDelete") : t("intermediateDeleteAll");
  const dialogs = <>
    {preview && <CheckpointPreview file={preview} openFolder={openFolder} onClose={() => setPreview(undefined)} />}
    {confirmation && (
      <Dialog isOpen onOpenChange={open => { if (!open) dismiss(); }} purpose={saving ? "required" : "form"} padding={4}>
        <VStack gap={3} style={{ overflowWrap: "anywhere" }}>
          <DialogHeader title={title} onOpenChange={saving ? undefined : dismiss} />
          {confirmation.kind === "files" ? <>
            <Text weight="semibold">{t("intermediates")} · {confirmation.files.length} · {volume(confirmation.files)}</Text>
            <VStack gap={1} style={{ maxHeight: "26dvh", overflow: "auto" }}>
              {confirmation.files.map(file => (
                <Text key={file.path} type="supporting">
                  {file.source_name} · {file.job_id.slice(0, 12)}
                  {" · "}{fileName(file.path)} · {volume([file])}
                </Text>
              ))}
            </VStack>
            <Text>{t("fileDeleteNote")}</Text>
          </> : confirmation.kind === "history" ? <>
            {confirmation.all ? (
              <Text weight="semibold">{t("clearHistoryCount").replace("{count}", String(confirmation.jobs.length))}</Text>
            ) : (
              <Text weight="semibold">
                {confirmation.jobs[0].private_mode ? t("private") : fileName(confirmation.jobs[0].source_media)}
                {" · "}{confirmation.jobs[0].id.slice(0, 12)}
              </Text>
            )}
            <Text>{t("forgetNote")}</Text>
            {confirmation.files.length > 0 ? (
              <CheckboxInput size="sm" label={t("historyFiles")
                .replace("{count}", String(confirmation.files.length)).replace("{size}", volume(confirmation.files))}
                description={t(confirmation.deleteFiles ? "historyFilesWarning" : "historyFilesKept")}
                value={confirmation.deleteFiles} isDisabled={locked}
                onChange={deleteFiles => setConfirmation({ ...confirmation, deleteFiles })} />
            ) : !confirmation.all && (
              <CheckboxInput size="sm" label={t("skipHistoryConfirmation")} value={confirmation.skip}
                isDisabled={locked} onChange={skip => setConfirmation({ ...confirmation, skip })} />
            )}
          </> : (
            <Text>{confirmation.days ? t("retentionNote").replace("{days}", String(confirmation.days)) : t("keepForever")}</Text>
          )}
          <HStack gap={2} hAlign="end" wrap="wrap">
            <Button label={t("cancel")} isDisabled={saving} onClick={dismiss} />
            <Button label={confirmation.kind === "retention" ? title
              : confirmation.kind === "history" && confirmation.files.length
                ? t(confirmation.deleteFiles ? "deleteWithFiles" : "deleteHistoryOnly") : t("delete")}
              variant={confirmation.kind === "retention" && !confirmation.days ? "primary" : "destructive"}
              isLoading={saving} isDisabled={locked} onClick={() => void apply(confirmation)} />
          </HStack>
        </VStack>
      </Dialog>
    )}
  </>;

  return {
    refresh, reload, dialogs, panel, renderJob, saving, count: files.length,
    removeHistory, clearHistory, locked, hasHistory: history.length > 0,
    skipsPrompt: (job: JobSummary) => skipPrompt && !files.some(file => file.job_id === job.id),
  };
}
