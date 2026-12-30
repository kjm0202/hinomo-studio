import { PrivateRecoveryBanner } from "../components/PrivateRecoveryBanner";
import { useState } from "react";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { Divider } from "@astryxdesign/core/Divider";
import { useMediaQuery } from "@astryxdesign/core/hooks";
import { Icon } from "@astryxdesign/core/Icon";
import { Layout, LayoutContent, LayoutPanel, Stack } from "@astryxdesign/core/Layout";
import { ResizeHandle, useResizable } from "@astryxdesign/core/Resizable";
import { SegmentedControl, SegmentedControlItem } from "@astryxdesign/core/SegmentedControl";
import { VisuallyHidden } from "@astryxdesign/core/VisuallyHidden";
import { EyeIcon, PlayIcon } from "@heroicons/react/24/outline";
import { isTauriRuntime } from "../lib/tauriBridge";
import type { EngineCatalogItem } from "../lib/types";
import { styles, type WorkbenchPageProps } from "./workbench/types";
import { runDisabled, previewButtonState } from "./workbench/selectors";

import { useWorkbenchDraft } from "./workbench/useWorkbenchDraft";
import { useWorkbenchJobs } from "./workbench/useWorkbenchJobs";
import { useWorkbenchActions } from "./workbench/useWorkbenchActions";
import { MediaSource, Preview } from "./workbench/MediaSection";
import { JobQueue } from "./workbench/JobQueue";
import { ExportSettings } from "./workbench/ExportSettings";
import { PipelineSettings } from "./workbench/PipelineSettings";
import { SubtitleSettings } from "./workbench/SubtitleSettings";

export default function WorkbenchPage({
  mac,
  ffmpegStatus,
  isVisible,
  operations,
  cancelling,
  onCancelling,
  engines,
  enginesLoaded = false,
  engineLoadFailed = false,
  jobs,
  translationProfiles,
  termDictionaries,
  privateMode,
  powerEventsReady,
  onSchedulePower,
  activityLog,
  onPrivateModeChange,
  onJobSubmitted,
  onJobResumed,
  onRefreshJobs,
  onOpenEngineSettings,
  onAppendActivity,
}: WorkbenchPageProps) {
  const draft = useWorkbenchDraft({
    mac,
    ffmpegStatus,
    isVisible,
    operations,
    engines,
    enginesLoaded,
    engineLoadFailed,
    translationProfiles,
    termDictionaries,
    privateMode,
    onAppendActivity,
  });
  const jobsState = useWorkbenchJobs({
    jobs,
    powerEventsReady,
    onSchedulePower,
    onJobResumed,
    onAppendActivity,
    power: draft.power,
  });
  const actions = useWorkbenchActions({
    enginesLoaded,
    privateMode,
    onJobSubmitted,
    onAppendActivity,
    media: draft.media,
    preview: draft.previewActions,
    submission: draft.submission,
    queue: jobsState.submission,
  });
  const {
    t, privateOutputDirectory, sameAsSource, isProbing, isRunningPreview, hasAnyInstalledEngine,
  } = draft;
  const { isSubmittingJob, hasRunningJob, registerResumedJob } = jobsState;
  const { missingActiveEngines, handleRunPreviewSample, handleSubmitJob } = actions;
  const previewButton = previewButtonState(isRunningPreview, hasRunningJob, draft.preview.needsVideoStage, draft.preview.blockReason);

  const installButton = (engine?: EngineCatalogItem) => engine && missingActiveEngines.includes(engine) && (
    <Button label={t("installInline")} size="sm" variant="secondary"
      isDisabled={operations.some(op => op.engine_id === engine.id)}
      onClick={() => onOpenEngineSettings(engine)} />
  );

  const isMobile = useMediaQuery("(max-width: 48rem)");

  const [activeInspectorTab, setActiveInspectorTab] = useState("export");

  const startPanel = useResizable({
    defaultSize: 300,
    minSize: 220,
    maxSize: 440,
    collapsible: true,
    collapsedSize: 50,
  });

  const endPanel = useResizable({
    defaultSize: 340,
    minSize: 240,
    maxSize: 500,
    collapsible: true,
    collapsedSize: 50,
  });

  const bottomPanel = useResizable({
    defaultSize: 240,
    minSize: 96,
    maxSize: 520,
    direction: "vertical",
    collapsible: true,
    collapsedSize: 44,
  });

  return (
    <Layout
      height="fill"
      header={
        !mac && <PrivateRecoveryBanner
          outputDirectory={sameAsSource ? "" : privateOutputDirectory}
          sameAsSource={sameAsSource}
          onJobResumed={registerResumedJob}
          onRefreshJobs={onRefreshJobs}
        />
      }
      content={
        <LayoutContent role="main" padding={0}>
          <VisuallyHidden as="h1">Hinomo Studio Workbench</VisuallyHidden>
          <Layout
            height="fill"
            start={
              isMobile ? undefined : (
                <MediaSource
                  source={draft.source}
                  startPanel={startPanel}
                />
              )
            }
            content={
              <LayoutContent padding={0}>
                <Layout
                  height="fill"
                  content={
                    <LayoutContent padding={0}>
                      <Stack direction="vertical" style={styles.contentFill}>
                        <Preview
                          isVisible={isVisible}
                          cancelling={cancelling}
                          onCancelling={onCancelling}
                          privateMode={privateMode}
                          onOpenEngineSettings={onOpenEngineSettings}
                          preview={draft.preview}
                          powerError={jobsState.powerError}
                          hasRunningJob={jobsState.hasRunningJob}
                          setInstallPrompt={actions.setInstallPrompt}
                          requestedEngines={actions.requestedEngines}
                          handleRunPreviewSample={actions.handleRunPreviewSample}
                          isMobile={isMobile}
                        />

                        <ResizeHandle
                          direction="vertical"
                          hasDivider
                          isReversed
                          isAlwaysVisible={false}
                          resizable={bottomPanel.props}
                          label="Resize Job Queue drawer"
                        />

                        <JobQueue
                          jobs={jobs}
                          activityLog={activityLog}
                          onRefreshJobs={onRefreshJobs}
                          queue={jobsState.drawer}
                          t={t}
                          bottomPanel={bottomPanel}
                        />
                      </Stack>
                    </LayoutContent>
                  }
                  end={
                    isMobile ? undefined : (
                      <>
                        <ResizeHandle
                          direction="horizontal"
                          hasDivider
                          isReversed
                          isAlwaysVisible={false}
                          resizable={endPanel.props}
                          label="Resize Export inspector"
                        />
                        {!endPanel.isCollapsed && (
                          <LayoutPanel
                            width={endPanel.size}
                            hasDivider={false}
                            padding={4}
                          >
                            <Stack
                              direction="vertical"
                              gap={3}
                              style={styles.propertiesPanel}
                            >
                              <SegmentedControl
                                label={t("inspector")}
                                value={activeInspectorTab}
                                onChange={setActiveInspectorTab}
                                size="sm"
                                layout="fill"
                              >
                                <SegmentedControlItem
                                  label={t("export")}
                                  value="export"
                                />
                                <SegmentedControlItem
                                  label={t("pipeline")}
                                  value="pipeline"
                                />
                                <SegmentedControlItem
                                  label={t("subtitles")}
                                  value="subtitles"
                                />
                              </SegmentedControl>

                              <Stack
                                direction="vertical"
                                gap={3}
                                style={styles.propertiesContent}
                              >
                                {enginesLoaded &&
                                  isTauriRuntime() &&
                                  !hasAnyInstalledEngine && (
                                    <Banner
                                      status="info"
                                      title={t("noEnginesTitle")}
                                      description={t(mac ? "macInstall" : "noEnginesDesc")}
                                      endContent={
                                        <Button
                                          label={t("goToEngines")}
                                          size="sm"
                                          variant="primary"
                                          onClick={() => onOpenEngineSettings()}
                                        />
                                      }
                                    />
                                  )}
                                {activeInspectorTab === "export" ? (
                                  <ExportSettings
                                    privateMode={privateMode}
                                    powerEventsReady={powerEventsReady}
                                    onPrivateModeChange={onPrivateModeChange}
                                    onOpenEngineSettings={onOpenEngineSettings}
                                    output={draft.output}
                                    missingActiveEngines={actions.missingActiveEngines}
                                  />
                                ) : activeInspectorTab === "pipeline" ? (
                                  <PipelineSettings
                                    onOpenEngineSettings={onOpenEngineSettings}
                                    pipeline={draft.pipeline}
                                    watermark={draft.watermark}
                                    mosaic={draft.mosaic}
                                    upscale={draft.upscale}
                                    missingActiveEngines={actions.missingActiveEngines}
                                    installButton={installButton}
                                  />
                                ) : null}

                                {activeInspectorTab === "subtitles" && (
                                  <SubtitleSettings
                                    privateMode={privateMode}
                                    onOpenEngineSettings={onOpenEngineSettings}
                                    subtitles={draft.subtitles}
                                    isSubmittingJob={jobsState.isSubmittingJob}
                                    missingActiveEngines={actions.missingActiveEngines}
                                    installButton={installButton}
                                  />
                                )}
                              </Stack>

                              <Divider />

                              <Stack
                                direction="vertical"
                                gap={2}
                                style={styles.propertyActions}
                              >
                                <Button
                                  label={t("run")}
                                  variant="primary"
                                  icon={<Icon icon={PlayIcon} size="sm" />}
                                  isLoading={isSubmittingJob}
                                  isDisabled={Boolean(draft.preview.blockReason) || runDisabled(isProbing, isSubmittingJob)}
                                  tooltip={draft.preview.blockReason && t(draft.preview.blockReason)}
                                  onClick={handleSubmitJob}
                                />
                                <Button
                                  label={t("preview")}
                                  variant="secondary"
                                  icon={<Icon icon={EyeIcon} size="sm" />}
                                  isLoading={isRunningPreview}
                                  isDisabled={previewButton.disabled}
                                  tooltip={previewButton.reason && t(previewButton.reason)}
                                  onClick={() => void handleRunPreviewSample()}
                                />
                              </Stack>
                            </Stack>
                          </LayoutPanel>
                        )}
                      </>
                    )
                  }
                />
              </LayoutContent>
            }
          />
        </LayoutContent>
      }
    />
  );
}
