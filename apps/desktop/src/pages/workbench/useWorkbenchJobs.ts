import { trackQueue, isTerminalJobState } from "../../lib/jobState";
import { useTranslation } from "../../lib/language";
import { useEffect, useMemo, useState } from "react";
import { cancelJob, resumeJob } from "../../lib/tauriBridge";
import type { JobSummary } from "../../lib/types";
import type { WorkbenchPageProps } from "./types";

import type { WorkbenchDraft } from "./useWorkbenchDraft";

export function useWorkbenchJobs({
  jobs, powerEventsReady, onSchedulePower, onJobResumed, onAppendActivity, power,
}: Pick<WorkbenchPageProps,
  "jobs" | "powerEventsReady" | "onSchedulePower" | "onJobResumed" |
  "onAppendActivity"
> & {
  power: WorkbenchDraft["power"];
}) {
  const {
    showToast, powerAction, onlyIfAllSucceeded,
  } = power;

  const t = useTranslation();
  const [pendingQueue, setPendingQueue] = useState<{ ids: string[]; failed: boolean } | null>(null);
  const [powerError, setPowerError] = useState(false);
  const [isSubmittingJob, setIsSubmittingJob] = useState(false);
  const [resumingJobId, setResumingJobId] = useState<string | null>(null);
  const [activeDrawerTab, setActiveDrawerTab] = useState("queue");

  const hasRunningJob = useMemo(
    () => jobs.some((job) => job.state === "running"),
    [jobs]
  );

  const completedOutputs = useMemo(
    () =>
      jobs.flatMap((job) =>
        job.outputs.map((artifact, index) => ({
          jobId: job.id,
          privateMode: job.private_mode,
          completed: job.state === "completed",
          index,
          artifact,
        }))
      ),
    [jobs]
  );

  useEffect(() => {
    if (!pendingQueue || isSubmittingJob || resumingJobId !== null) return;
    const active = jobs.filter(job => !isTerminalJobState(job.state));
    if (active.length) {
      const added = active.filter(job => !pendingQueue.ids.includes(job.id));
      if (added.length) setPendingQueue({ ...pendingQueue, ids: [...pendingQueue.ids, ...added.map(job => job.id)] });
      return;
    }
    if (!pendingQueue.ids.every(id => jobs.some(job => job.id === id))) return;
    setPendingQueue(null);
    if (!powerEventsReady || powerAction === "none" || !pendingQueue.ids.length) return;
    if (onlyIfAllSucceeded && (pendingQueue.failed || jobs.some(job =>
      pendingQueue.ids.includes(job.id) && job.state !== "completed"
    ))) return;
    setPowerError(false);
    void onSchedulePower(powerEventsReady, {
      action: powerAction,
      only_if_all_succeeded: onlyIfAllSucceeded,
      grace_seconds: 60,
      tracked_job_ids: pendingQueue.ids,
    })
      .then(scheduled => setPowerError(!scheduled))
      .catch(() => setPowerError(true));
  }, [jobs, pendingQueue, isSubmittingJob, resumingJobId, powerAction, onlyIfAllSucceeded, powerEventsReady, onSchedulePower]);

  const trackSubmittedJobs = (ids: string[], failed: boolean) => {
    setPendingQueue(prev => trackQueue(prev, [...jobs.filter(job => !isTerminalJobState(job.state)).map(job => job.id), ...ids], failed));
  };

  const handleHistoryRemoved = (removed: JobSummary[]) => {
    // A batch can still be running while the user clears its finished jobs.
    // Preserve any failures for the "only if all succeeded" power setting.
    setPendingQueue(prev => {
      if (!prev) return null;
      const finished = removed.filter(job => prev.ids.includes(job.id));
      if (!finished.length) return prev;
      const cleared = new Set(finished.map(job => job.id));
      return {
        ids: prev.ids.filter(id => !cleared.has(id)),
        failed: prev.failed || finished.some(job => job.state !== "completed"),
      };
    });
  };

  const registerResumedJob = (job: JobSummary) => {
    onJobResumed(job);
    setPendingQueue(prev => trackQueue(prev, [job.id]));
    setActiveDrawerTab("queue");
  };

  const handleResumeJob = async (jobId: string) => {
    if (resumingJobId !== null) return;
    setResumingJobId(jobId);
    try {
      const resumed = await resumeJob(jobId);
      registerResumedJob(resumed);
      showToast({
        body: `${t("checkingSavedStages")} · ${resumed.id}`,
        uniqueID: `job-resume-${resumed.id}`,
      });
    } catch (error) {
      showToast({
        body: error instanceof Error ? error.message : String(error),
        type: "error",
        uniqueID: `job-resume-err-${jobId}`,
      });
    } finally {
      setResumingJobId(null);
    }
  };

  const handleCancelJob = async (jobId: string) => {
    try {
      await cancelJob(jobId);
      onAppendActivity(`Cancellation requested for ${jobId}`);
    } catch (error) {
      showToast({
        body: error instanceof Error ? error.message : String(error),
        type: "error",
        uniqueID: `job-cancel-${jobId}`,
      });
    }
  };

  return {
    powerError,
    isSubmittingJob,
    hasRunningJob,
    registerResumedJob,
    drawer: {
      resumingJobId, activeDrawerTab, setActiveDrawerTab, hasRunningJob, completedOutputs,
      handleResumeJob, handleCancelJob, handleHistoryRemoved, isSubmittingJob,
    },
    submission: {
      isSubmittingJob, setIsSubmittingJob, setActiveDrawerTab, hasRunningJob, trackSubmittedJobs,
    },
  };
}

export type WorkbenchJobs = ReturnType<typeof useWorkbenchJobs>;
