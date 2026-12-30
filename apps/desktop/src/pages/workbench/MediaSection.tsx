import { clampTimecode, formatTimecode } from "../../lib/timecode";
import { loadMaskPreset } from "../../lib/preferences";
import { Badge } from "@astryxdesign/core/Badge";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { Divider } from "@astryxdesign/core/Divider";
import { Icon } from "@astryxdesign/core/Icon";
import { HStack, LayoutPanel, VStack, StackItem } from "@astryxdesign/core/Layout";
import { List, ListItem } from "@astryxdesign/core/List";
import { MetadataList, MetadataListItem } from "@astryxdesign/core/MetadataList";
import { ResizeHandle, type ResizableRegion } from "@astryxdesign/core/Resizable";
import { Switch } from "@astryxdesign/core/Switch";
import { Heading, Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import { FolderOpenIcon, TrashIcon, EyeIcon } from "@heroicons/react/24/outline";
import { formatDurationMs, formatFps } from "../../lib/tauriBridge";
import { styles, type WorkbenchPageProps } from "./types";
import type { WorkbenchDraft } from "./useWorkbenchDraft";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { OperationProgress, PreviewDownloadDialog } from "../../components/OperationProgress";
import { NumberInput } from "@astryxdesign/core/NumberInput";
import { SegmentedControl, SegmentedControlItem } from "@astryxdesign/core/SegmentedControl";
import { Slider } from "@astryxdesign/core/Slider";
import { MaskEditorCanvas, SplitCompareCanvas } from "../../components/MediaCanvas";
import { previewButtonState } from "./selectors";
import type { WorkbenchJobs } from "./useWorkbenchJobs";
import type { WorkbenchActions } from "./useWorkbenchActions";

export function MediaSource({
  source, startPanel,
}: {
  source: WorkbenchDraft["source"];
  startPanel: ResizableRegion;
}) {
  const {
    t, maskPresets, presetName, setPresetName, keepZones, setKeepZones, batch, startText,
    setStartText, endText, setEndText, changePreset, changeMode, sourcePath, mediaInfo,
    frameTimestampMs, isProbing, useClipRange, setUseClipRange, maskRegions, setMaskRegions,
    isPainter, keepMode, regions, setRegions, selectedRegionIndex, setSelectedRegionIndex,
    durationMs, clipStartMs, clipEndMs, changeSource, handleBrowseSource, handleProbe,
    handleRemoveMaskRegion,
  } = source;

  return (
    <>
      {!startPanel.isCollapsed && (
        <LayoutPanel
          width={startPanel.size}
          hasDivider={false}
          padding={0}
        >
          <VStack gap={4} style={styles.panelScroll}>
            <VStack gap={2}>
              <Heading level={3} accessibilityLevel={2}>
                {t("source")}
              </Heading>
              <TextInput
                label={t("source")}
                value={sourcePath}
                onChange={changeSource}
                placeholder={t("source")}
                size="sm"
              />
              <HStack gap={2}>
                <Button
                  label={t("browse")}
                  size="sm"
                  variant="secondary"
                  icon={<Icon icon={FolderOpenIcon} size="xsm" />}
                  onClick={handleBrowseSource}
                />
                <Button
                  label={t("loadVideo")}
                  size="sm"
                  variant="primary"
                  isLoading={isProbing}
                  onClick={() => handleProbe([sourcePath])}
                />
              </HStack>
            </VStack>

            {batch.length > 1 && (
              <VStack gap={1}>
                <Text>{t("batch")} · {batch.length}</Text>
                <List density="compact">
                  {batch.map(path => <ListItem key={path} label={path.split(/[\\/]/).pop() ?? path} />)}
                </List>
              </VStack>
            )}
            {mediaInfo && (
              <>
                <Divider />
                <VStack gap={2}>
                  <Heading level={4} accessibilityLevel={3}>
                    {t("media")}
                  </Heading>
                  <MetadataList style={styles.metadataCompact}>
                    <MetadataListItem label={t("resolution")}>
                      {mediaInfo.width} x {mediaInfo.height}
                    </MetadataListItem>
                    <MetadataListItem label={t("rate")}>
                      {formatFps(mediaInfo.frame_rate)}
                    </MetadataListItem>
                    <MetadataListItem label={t("duration")}>
                      {formatDurationMs(
                        mediaInfo.duration_seconds * 1000
                      )}
                    </MetadataListItem>
                    <MetadataListItem label={t("video")}>
                      {mediaInfo.video_codec}
                    </MetadataListItem>
                    <MetadataListItem label={t("audio")}>
                      {mediaInfo.audio_codecs.length > 0
                        ? `${mediaInfo.audio_codecs.join(", ")} (${t("audioPassthrough")})`
                        : t("none")}
                    </MetadataListItem>
                  </MetadataList>
                </VStack>
              </>
            )}

            <Divider />

            <VStack gap={2}>
              <Switch
                label={t("clip")}
                value={useClipRange}
                onChange={setUseClipRange}
                labelPosition="start"
                labelSpacing="spread"
              />
              {useClipRange && (
                <VStack gap={2}>
                  {!durationMs && <Banner status="warning" title={t("probeClip")} />}
                  <TextInput label={t("start")} value={startText} onChange={setStartText}
                    placeholder={t("clipHint")} status={clipStartMs === null ? { type: "error", message: t("invalidTime") } : undefined}
                  />
                  <Button label={t("current")} size="sm" variant="secondary"
                    onClick={() => setStartText(formatTimecode(frameTimestampMs))}
                  />
                  <TextInput label={t("end")} value={endText} onChange={setEndText}
                    placeholder={t("clipHint")} status={clipEndMs === null ? { type: "error", message: t("invalidTime") } : undefined}
                  />
                  <Button label={t("plus")} size="sm" variant="secondary"
                    isDisabled={clipStartMs === null}
                    onClick={() => setEndText(formatTimecode(clampTimecode((clipStartMs ?? 0) + 10000, durationMs)))}
                  />
                </VStack>
              )}
            </VStack>

            {!source.maskReadOnly && <>
            <Divider />
            <VStack gap={2}>
              <HStack hAlign="between" vAlign="center">
                <Heading level={4} accessibilityLevel={3}>
                  {t(keepMode ? "keep" : "mask")}
                </Heading>
                <Badge label={String(regions.length)} />
              </HStack>
              {isPainter && <Switch label={t("keep")} labelTooltip={t("keepHint")} value={keepMode} onChange={changeMode} />}
              {regions.length === 0 ? (
                <Text type="supporting" color="secondary">
                  {t("draw")}
                </Text>
              ) : (
                <VStack gap={1}>
                  <List density="compact">
                    {regions.map(([x, y, w, h], index) => (
                      <ListItem
                        key={`${index}-${x}-${y}-${w}-${h}`}
                        label={t("region") + " " + (index + 1)}
                        description={`[${x.toFixed(2)}, ${y.toFixed(2)}, ${w.toFixed(2)}, ${h.toFixed(2)}]`}
                        isSelected={selectedRegionIndex === index}
                        onClick={() =>
                          setSelectedRegionIndex(index)
                        }
                        endContent={
                          <Button
                            label={t("remove") + " " + (index + 1)}
                            variant="ghost"
                            size="sm"
                            isIconOnly
                            icon={
                              <Icon icon={TrashIcon} size="xsm" />
                            }
                            onClick={(e) => {
                              e.stopPropagation();
                              handleRemoveMaskRegion(index);
                            }}
                          />
                        }
                      />
                    ))}
                  </List>
                  <Button
                    label={t("clear")}
                    size="sm"
                    variant="ghost"
                    onClick={() => {
                      setRegions([]);
                      setSelectedRegionIndex(null);
                    }}
                  />
                </VStack>
              )}
              <Divider />
              <Heading level={4} accessibilityLevel={3}>{t("presets")}</Heading>
              <TextInput label={t("name")} value={presetName} onChange={setPresetName} />
              <Button label={t("save")} size="sm" variant="secondary"
                isDisabled={!presetName.trim() || !(maskRegions.length || keepZones.length)}
                onClick={() => changePreset(presetName, false)}
              />
              <List density="compact">
                {maskPresets.map(({ name }) => (
                  <ListItem key={name} label={name} endContent={
                    <HStack gap={1}>
                      <Button label={t("load")} size="sm" variant="secondary" onClick={() => {
                        const preset = loadMaskPreset(name);
                        if (!preset) return;
                        setMaskRegions(preset.maskRegions);
                        setKeepZones(preset.keepZones);
                        changeMode(false);
                      }} />
                      <Button label={t("delete")} size="sm" variant="ghost" onClick={() =>
                        changePreset(name, true)
                      } />
                    </HStack>
                  } />
                ))}
              </List>
            </VStack>
            </>}
          </VStack>
        </LayoutPanel>
      )}
      <ResizeHandle
        direction="horizontal"
        hasDivider
        isAlwaysVisible={false}
        resizable={startPanel.props}
        label="Resize Source and Mask panel"
      />
    </>
  );
}

export function Preview({
  isVisible, cancelling, onCancelling, privateMode, onOpenEngineSettings, preview,
  powerError, hasRunningJob, setInstallPrompt, requestedEngines, handleRunPreviewSample, isMobile,
}: Pick<WorkbenchPageProps,
  "isVisible" | "cancelling" | "onCancelling" | "privateMode" | "onOpenEngineSettings"
> & Pick<WorkbenchJobs,
  "powerError" | "hasRunningJob"
> & Pick<WorkbenchActions,
  "setInstallPrompt" | "requestedEngines" | "handleRunPreviewSample"
> & {
  preview: WorkbenchDraft["preview"];
  isMobile: boolean;
}) {
  const {
    t, keepZones, setFrameRequest, mediaInfo, frameDataUrl, frameTimestampMs, setFrameTimestampMs,
    isExtractingFrame, maskRegions, keepMode, selectedRegionIndex, setSelectedRegionIndex,
    previewDurationSec, setPreviewDurationSec, previewResult, previewFrameIndex,
    setPreviewFrameIndex, splitPercent, setSplitPercent, previewDownloads, setPreviewDownloads,
    isRunningPreview, previewProgress, centerMode, setCenterMode, enginesById, durationMs,
    handleAddMaskRegion,
  } = preview;
  const previewButton = previewButtonState(isRunningPreview, hasRunningJob, preview.needsVideoStage, preview.blockReason);

  return (
    <StackItem
      size="fill"
      style={
        isMobile
          ? styles.editorArea
          : {
              ...styles.editorArea,
              ...styles.besideEndHandle,
            }
      }
    >
      <VStack gap={4}>
        <Dialog isOpen={isVisible && requestedEngines.length > 0} purpose="form" padding={4}
          onOpenChange={open => { if (!open) setInstallPrompt(null); }}>
          <VStack gap={3}>
            <DialogHeader title={t("installMissing")}
              onOpenChange={open => { if (!open) setInstallPrompt(null); }} />
            <Text>{t("installPrompt").replace("{names}", requestedEngines.map(engine => engine.display_name).join(", "))}</Text>
            <HStack gap={2} hAlign="end">
              <Button variant="secondary" label={t("cancel")} onClick={() => setInstallPrompt(null)} />
              <Button label={t("installNow")} onClick={() => {
                setInstallPrompt(null);
                onOpenEngineSettings(requestedEngines[0]);
              }} />
            </HStack>
          </VStack>
        </Dialog>
        <PreviewDownloadDialog engines={isVisible ? previewDownloads : []}
          onClose={() => setPreviewDownloads([])} onConfirm={() => void handleRunPreviewSample(true)} />
        {previewProgress && (
          <OperationProgress operation={previewProgress}
            name={enginesById.get(previewProgress.engine_id ?? "")?.display_name}
            cancelling={cancelling.has(previewProgress.operation_id)} onCancelling={onCancelling} />
        )}
        {powerError && <Banner status="warning" title={t("unsupported")} />}
        <HStack hAlign="between" vAlign="center" gap={3} wrap="wrap">
          <SegmentedControl
            label={t("frameMode")}
            value={centerMode}
            onChange={setCenterMode}
            size="sm"
          >
            <SegmentedControlItem
              label={t(preview.maskReadOnly ? "source" : "editor")}
              value="mask"
            />
            <SegmentedControlItem
              label={t("compare")}
              value="compare"
            />
          </SegmentedControl>
          <HStack gap={2} vAlign="center">
            <NumberInput
              label={t("length")}
              isLabelHidden
              value={previewDurationSec}
              onChange={(val) =>
                setPreviewDurationSec(
                  Math.min(5, Math.max(1, val))
                )
              }
              min={1}
              max={5}
              step={1}
              units="s"
              size="sm"
              isIntegerOnly
            />
            <Button
              label={t("preview")}
              size="sm"
              variant="secondary"
              icon={<Icon icon={EyeIcon} size="xsm" />}
              isLoading={isRunningPreview}
              isDisabled={previewButton.disabled}
              tooltip={previewButton.reason && t(previewButton.reason)}
              onClick={() => void handleRunPreviewSample()}
            />
          </HStack>
        </HStack>

        {privateMode && (
          <Banner
            status="info"
            title={t("private")}
            description={t(preview.mac ? "macPrivate" : "privacy")}
          />
        )}

        {centerMode === "mask" ? (
          <VStack gap={3}>
            <MaskEditorCanvas
              readOnly={preview.maskReadOnly}
              frameDataUrl={frameDataUrl}
              maskRegions={maskRegions}
              keepZones={keepZones}
              keepMode={keepMode}
              selectedRegionIndex={selectedRegionIndex}
              onAddRegion={handleAddMaskRegion}
              onSelectRegion={setSelectedRegionIndex}
            />
            {mediaInfo && (
              <HStack gap={3} vAlign="end">
                <StackItem size="fill">
                  <Slider
                    label={t("frame")}
                    value={frameTimestampMs}
                    min={0}
                    max={Math.max(1, durationMs - 1)}
                    step={100}
                    valueDisplay="text"
                    formatValue={(val) =>
                      formatDurationMs(val)
                    }
                    onChange={(
                      val: number | [number, number]
                    ) => {
                      if (typeof val === "number") {
                        setFrameTimestampMs(val);
                      }
                    }}
                  />
                </StackItem>
                <Button
                  label={t("extract")}
                  size="sm"
                  variant="secondary"
                  isLoading={isExtractingFrame}
                  onClick={() =>
                    setFrameRequest(n => n + 1)
                  }
                />
              </HStack>
            )}
          </VStack>
        ) : (
          <SplitCompareCanvas
            frames={previewResult?.frames ?? []}
            frameIndex={previewFrameIndex}
            splitPercent={splitPercent}
            onFrameIndexChange={setPreviewFrameIndex}
            onSplitPercentChange={setSplitPercent}
          />
        )}
      </VStack>
    </StackItem>
  );
}
