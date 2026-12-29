import { stageNames } from "../../lib/language";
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
import { ArrowPathIcon, DocumentTextIcon, FilmIcon, PlayIcon, StopIcon } from "@heroicons/react/24/outline";
import { styles, type WorkbenchPageProps } from "./types";
import { jobBadgeVariant } from "./selectors";

import type { WorkbenchDraft } from "./useWorkbenchDraft";
import type { WorkbenchJobs } from "./useWorkbenchJobs";
import type { ResizableRegion } from "@astryxdesign/core/Resizable";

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
    handleResumeJob, handleCancelJob,
  } = queue;
  if (bottomPanel.isCollapsed) return null;

  return (
    <Stack
      direction="vertical"
      height={bottomPanel.size}
      style={styles.drawerPanel}
    >
      <HStack
        hAlign="between"
        vAlign="center"
        style={styles.tabListPadding}
      >
        <TabList
          value={activeDrawerTab}
          onChange={setActiveDrawerTab}
          size="sm"
          hasDivider={false}
        >
          <Tab label={t("queue")} value="queue" />
          <Tab label={t("outputs")} value="outputs" />
          <Tab label={t("activity")} value="activity" />
        </TabList>
        <Button
          label={t("refresh")}
          size="sm"
          variant="ghost"
          isIconOnly
          icon={<Icon icon={ArrowPathIcon} size="xsm" />}
          onClick={() => void onRefreshJobs()}
        />
      </HStack>

      <StackItem size="fill" style={styles.drawerContent}>
        {activeDrawerTab === "queue" &&
          (jobs.length === 0 ? (
            <EmptyState
              title={t("empty")}
              isCompact
            />
          ) : (
            <VStack gap={3}>
              {jobs.map((job) => {
                const pct =
                  job.total > 0
                    ? Math.round(
                        (job.completed / job.total) * 100
                      )
                    : 0;
                return (
                  <VStack key={job.id} gap={1}>
                    <HStack
                      hAlign="between"
                      vAlign="center"
                      gap={2}
                    >
                      <HStack gap={2} vAlign="center">
                        <Text
                          type="body"
                          weight="semibold"
                        >
                          {job.id}
                        </Text>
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
                            label={`${job.completed_stages.length}/${job.stage_order.length} Stages`}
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
                            label={t("resumeSkipCompleted")}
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
                              hasRunningJob ||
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
                        Stages:{" "}
                        {job.stage_order
                          .map(stage => t(stageNames[stage]))
                          .join(" -> ")}
                        {job.completed_stages.length > 0
                          ? ` · Checkpoints: ${job.completed_stages
                              .map(stage => t(stageNames[stage]))
                              .join(", ")}`
                          : ""}
                      </Text>
                    )}
                    <Text
                      type="supporting"
                      color="secondary"
                    >
                      Phase: {job.phase}
                      {job.message
                        ? ` — ${job.message}`
                        : ""}
                      {job.failure
                        ? ` — Error: ${job.failure}`
                        : ""}
                    </Text>
                    {job.state === "running" && (
                      <ProgressBar
                        label={`Progress for ${job.id}`}
                        value={pct}
                        max={100}
                        hasValueLabel
                        isLabelHidden
                      />
                    )}
                    {job.outputs.map((artifact) => (
                      <HStack
                        key={artifact.path}
                        gap={2}
                        vAlign="center"
                      >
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
                        <Text
                          type="supporting"
                          color="secondary"
                        >
                          {artifact.path}
                        </Text>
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
                  label={entry.artifact.path}
                  description={`Job ${entry.jobId} · ${entry.artifact.kind === "video" ? t("videoArtifact") : t("subtitleArtifact")}`}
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
                    entry.privateMode ? (
                      <Badge label={t("private")} variant="purple" />
                    ) : undefined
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
