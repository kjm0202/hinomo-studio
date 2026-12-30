import { stageNames, useTranslation } from "../../lib/language";
import { isTerminalJobState } from "../../lib/jobState";
import { openJobOutput } from "../../lib/tauriBridge";
import { Badge } from "@astryxdesign/core/Badge";
import { Button } from "@astryxdesign/core/Button";
import { Divider } from "@astryxdesign/core/Divider";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { Icon } from "@astryxdesign/core/Icon";
import { HStack, Stack, StackItem, VStack } from "@astryxdesign/core/Layout";
import { List, ListItem } from "@astryxdesign/core/List";
import { ProgressBar } from "@astryxdesign/core/ProgressBar";
import { Tab, TabList } from "@astryxdesign/core/TabList";
import { Text } from "@astryxdesign/core/Text";
import { useToast } from "@astryxdesign/core/Toast";
import { ArrowPathIcon, DocumentTextIcon, FilmIcon, PlayIcon, StopIcon, TrashIcon, XMarkIcon } from "@heroicons/react/24/outline";
import { styles, type WorkbenchPageProps } from "./types";
import { jobBadgeVariant } from "./selectors";
import { useJobStorage } from "./JobStorage";

import type { WorkbenchDraft } from "./useWorkbenchDraft";
import type { WorkbenchJobs } from "./useWorkbenchJobs";
import type { ResizableRegion } from "@astryxdesign/core/Resizable";

function OutputActions({ jobId, index }: { jobId: string; index: number }) {
  const t = useTranslation();
  const toast = useToast();
  const open = (folder: boolean) => {
    void openJobOutput(jobId, index, folder).catch(() => toast({
      body: t(folder ? "outputFolderError" : "outputFileError"),
      uniqueID: "output-open-error", type: "error",
    }));
  };
  return (
    <HStack gap={1} vAlign="center" hAlign="end" style={{ marginInlineStart: "auto", flexShrink: 0 }}>
      <Button size="sm" label={t("openOutputFile")} onClick={() => open(false)} />
      <Button size="sm" label={t("openOutputFolder")} variant="ghost" onClick={() => open(true)} />
    </HStack>
  );
}

export function JobQueue({
  jobs, activityLog, onRefreshJobs, queue, t, bottomPanel,
}: Pick<WorkbenchPageProps,
  "jobs" | "activityLog" | "onRefreshJobs"
> & Pick<WorkbenchDraft,
  "t"
> & {
  queue: WorkbenchJobs["drawer"];
  bottomPanel: ResizableRegion;
}) {
  const {
    resumingJobId, activeDrawerTab, setActiveDrawerTab, hasRunningJob, completedOutputs,
    handleResumeJob, handleCancelJob, handleHistoryRemoved, isSubmittingJob,
  } = queue;
  const storage = useJobStorage(jobs, onRefreshJobs, isSubmittingJob || resumingJobId !== null, handleHistoryRemoved);
  if (bottomPanel.isCollapsed) return null;

  return (
    <Stack
      direction="vertical"
      height={bottomPanel.size}
      style={styles.drawerPanel}
    >
      {storage.dialogs}
      <HStack
        hAlign="between"
        vAlign="center"
        wrap="wrap"
        style={styles.tabListPadding}
      >
        <TabList
          value={activeDrawerTab}
          onChange={tab => {
            setActiveDrawerTab(tab);
            if (tab === "storage") void storage.reload();
          }}
          size="sm"
          hasDivider={false}
        >
          <Tab label={t("queue")} value="queue" />
          <Tab label={t("intermediates") + (storage.count ? " (" + storage.count + ")" : "")} value="storage" />
          <Tab label={t("outputs")} value="outputs" />
          <Tab label={t("activity")} value="activity" />
        </TabList>
        <HStack gap={1} vAlign="center">
          {activeDrawerTab === "queue" && (
            <Button label={t("clearHistory")} tooltip={t("clearHistory")} size="sm" variant="ghost"
              isIconOnly icon={<Icon icon={TrashIcon} size="sm" />}
              isDisabled={!storage.hasHistory || storage.locked} onClick={storage.clearHistory} />
          )}
          <Button label={t("refresh")} tooltip={t("refresh")} size="sm" variant="ghost"
            isIconOnly icon={<Icon icon={ArrowPathIcon} size="xsm" />}
            isDisabled={storage.saving} onClick={() => void storage.refresh()} />
        </HStack>
      </HStack>

      <StackItem size="fill" style={styles.drawerContent}>
        {activeDrawerTab === "storage" && storage.panel}
        {activeDrawerTab === "queue" &&
          (jobs.length === 0 ? (
            <EmptyState
              title={t("empty")}
              isCompact
            />
          ) : (
            <VStack gap={3}>
              {jobs.map((job) => {
                const filename = !job.private_mode && job.source_media
                  ? job.source_media.split(/[\\/]/).pop() : undefined;
                const pct =
                  job.total > 0
                    ? Math.round(
                        (job.completed / job.total) * 100
                      )
                    : 0;
                return (
                  <VStack key={job.id} gap={1} style={{ overflowWrap: "anywhere" }}>
                    <HStack hAlign="between" vAlign="center" gap={2}>
                      <StackItem size="fill" style={{ minWidth: 0 }}>
                        <Text weight="semibold">{filename || job.id}</Text>
                      </StackItem>
                      {isTerminalJobState(job.state) && (
                        <Button label={[t("forgetHistory"), filename, job.id.slice(0, 12)].filter(Boolean).join(" · ")}
                          tooltip={t(storage.skipsPrompt(job) ? "removeWithoutPrompt" : "forgetHistory")}
                          size="sm" variant="ghost" isIconOnly icon={<Icon icon={XMarkIcon} size="sm" />}
                          isDisabled={storage.locked} onClick={event => storage.removeHistory(job, event.shiftKey)} />
                      )}
                    </HStack>
                    <HStack
                      hAlign="between"
                      vAlign="center"
                      wrap="wrap"
                      gap={2}
                    >
                      <HStack gap={2} vAlign="center" wrap="wrap">
                        {filename && <Text type="body" color="secondary">{job.id}</Text>}
                        <Badge
                          label={job.state}
                          variant={jobBadgeVariant(
                            job.state
                          )}
                        />
                        {job.private_mode && (
                          <Badge
                            label={t("private")}
                            variant="purple"
                          />
                        )}
                        {job.untranslated_count > 0 && (
                          <Badge
                            label={`Untranslated: ${job.untranslated_count}`}
                            variant="warning"
                          />
                        )}
                        {job.stage_order.length > 0 && (
                          <Badge
                            label={t("pipeline") + " · " + job.completed_stages.length + "/" + job.stage_order.length}
                            variant={
                              job.completed_stages
                                .length ===
                              job.stage_order.length
                                ? "success"
                                : "neutral"
                            }
                          />
                        )}
                      </HStack>
                      <HStack gap={2} vAlign="center">
                        {job.resumable && (
                          <Button
                            label={t(job.completed_stages.length ? "resumeSkipCompleted" : "restoreBeginning")}
                            size="sm"
                            variant="primary"
                            icon={
                              <Icon
                                icon={PlayIcon}
                                size="xsm"
                              />
                            }
                            isLoading={
                              resumingJobId === job.id
                            }
                            isDisabled={
                              storage.locked || hasRunningJob ||
                              resumingJobId !== null
                            }
                            onClick={() =>
                              handleResumeJob(job.id)
                            }
                          />
                        )}
                        {job.state === "running" && (
                          <Button
                            label={t("cancel")}
                            size="sm"
                            variant="destructive"
                            icon={
                              <Icon
                                icon={StopIcon}
                                size="xsm"
                              />
                            }
                            onClick={() =>
                              handleCancelJob(job.id)
                            }
                          />
                        )}
                      </HStack>
                    </HStack>
                    {job.stage_order.length > 0 && (
                      <Text
                        type="supporting"
                        color="secondary"
                      >
                        {job.stage_order.map(stage => t(stageNames[stage])).join(" → ")}
                      </Text>
                    )}
                    <Text
                      type="supporting"
                      color="secondary"
                    >
                      {t("status")} · {job.phase}
                      {job.message
                        ? ` — ${job.message}`
                        : ""}
                      {job.failure
                        ? ` — ${job.failure}`
                        : ""}
                    </Text>
                    {storage.renderJob(job)}
                    {job.state === "running" && (
                      <ProgressBar
                        label={`Progress for ${job.id}`}
                        value={pct}
                        max={100}
                        hasValueLabel
                        isLabelHidden
                      />
                    )}
                    {job.outputs.map((artifact, index) => (
                      <HStack key={artifact.path} gap={2} vAlign="center" wrap="wrap">
                        <Badge
                          label={
                            artifact.kind === "video"
                              ? t("videoArtifact")
                              : t("subtitleArtifact")
                          }
                          variant={
                            artifact.kind === "video"
                              ? "info"
                              : "teal"
                          }
                        />
                        <StackItem size="fill" style={{ minWidth: 0, flexBasis: "12rem" }}>
                          <Text type="supporting" color="secondary">{artifact.path}</Text>
                        </StackItem>
                        {job.state === "completed" && <OutputActions jobId={job.id} index={index} />}
                      </HStack>
                    ))}
                    <Divider />
                  </VStack>
                );
              })}
            </VStack>
          ))}

        {activeDrawerTab === "outputs" &&
          (completedOutputs.length === 0 ? (
            <EmptyState
              title={t("noOutputsTitle")}
              description={t("noOutputsDesc")}
              isCompact
            />
          ) : (
            <List density="compact">
              {completedOutputs.map((entry) => (
                <ListItem
                  key={`${entry.jobId}-${entry.artifact.path}`}
                  label={entry.artifact.path.split(/[\\/]/).pop() || entry.artifact.path}
                  description={`${entry.artifact.kind === "video" ? t("videoArtifact") : t("subtitleArtifact")} · ${entry.jobId} · ${entry.artifact.path}`}
                  startContent={
                    <Icon
                      icon={
                        entry.artifact.kind === "video"
                          ? FilmIcon
                          : DocumentTextIcon
                      }
                      size="sm"
                    />
                  }
                  endContent={
                    <HStack gap={2} vAlign="center" wrap="wrap">
                      {entry.privateMode && <Badge label={t("private")} variant="purple" />}
                      {entry.completed && <OutputActions jobId={entry.jobId} index={entry.index} />}
                    </HStack>
                  }
                />
              ))}
            </List>
          ))}

        {activeDrawerTab === "activity" &&
          (activityLog.length === 0 ? (
            <EmptyState
              title={t("noActivityTitle")}
              description={t("noActivityDesc")}
              isCompact
            />
          ) : (
            <List density="compact">
              {activityLog.map((line, index) => (
                <ListItem
                  key={`${index}-${line}`}
                  label={line}
                />
              ))}
            </List>
          ))}
      </StackItem>
    </Stack>
  );
}
