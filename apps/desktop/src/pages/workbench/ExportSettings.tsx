import { stageNames } from "../../lib/language";
import { sourceDirectory } from "../../lib/preferences";
import type { PowerAction } from "../../lib/types";
import { Badge } from "@astryxdesign/core/Badge";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { Divider } from "@astryxdesign/core/Divider";
import { Icon } from "@astryxdesign/core/Icon";
import { HStack, VStack } from "@astryxdesign/core/Layout";
import { MetadataList, MetadataListItem } from "@astryxdesign/core/MetadataList";
import { Selector } from "@astryxdesign/core/Selector";
import { Switch } from "@astryxdesign/core/Switch";
import { Heading, Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import { FolderOpenIcon, ShieldCheckIcon, SparklesIcon, WrenchScrewdriverIcon } from "@heroicons/react/24/outline";
import { styles, ENGINE_LABELS, type WorkbenchPageProps } from "./types";

import type { WorkbenchDraft } from "./useWorkbenchDraft";
import type { WorkbenchActions } from "./useWorkbenchActions";

export function ExportSettings({
  privateMode, powerEventsReady, onPrivateModeChange, onOpenEngineSettings, output,
  missingActiveEngines,
}: Pick<WorkbenchPageProps,
  "privateMode" | "powerEventsReady" | "onPrivateModeChange" | "onOpenEngineSettings"
> & Pick<WorkbenchActions,
  "missingActiveEngines"
> & {
  output: WorkbenchDraft["output"];
}) {
  const {
    t, activePresetGoal, sameAsSource, checkpointMode, powerAction, onlyIfAllSucceeded, resources,
    persist, outputDirectory, setOutputDirectory, sourcePath, hardwareTierInfo, subtitleEnabled,
    sttEngineId, codec, setCodec, codecOptions, encoder, supportedCodecs, markManualEdit, manualChange,
    selectedEngineIdForStage, activeStageOrder, handleApplyTierPresets, handleBrowseOutputDir,
    applyPreset, lowVram, outputSize,
  } = output;
  const noCodecs = supportedCodecs?.length === 0;
  const codecLabel = noCodecs ? "codecNoneAvailable"
    : !encoder || !supportedCodecs ? "codecUnverified"
    : encoder === "amf" ? "codecAmf" : "codec";
  const hevcDisabled = supportedCodecs != null && !supportedCodecs.includes("hevc");

  return (
    <VStack gap={3}>
      <VStack gap={2}>
        <HStack hAlign="between" vAlign="center">
          <Heading
            level={3}
            accessibilityLevel={2}
          >
            {t("tier")}
          </Heading>
          <Badge
            label={
              hardwareTierInfo
                ? hardwareTierInfo.detected
                  ? hardwareTierInfo.tier_label
                  : `${hardwareTierInfo.tier_label} (${t("fallback")})`
                : t("detecting")
            }
            variant={
              hardwareTierInfo?.detected
                ? "info"
                : "neutral"
            }
          />
        </HStack>
        {hardwareTierInfo && (
          <Text type="supporting" color="secondary">
            {hardwareTierInfo.detected
              ? `${hardwareTierInfo.gpu_name ? `${hardwareTierInfo.gpu_name} · ` : ""}${hardwareTierInfo.compute_backend === "rocm" ? `ROCm${hardwareTierInfo.gpu_arch ? ` (${hardwareTierInfo.gpu_arch})` : ""} · ` : ""}VRAM: ${hardwareTierInfo.total_vram_mb} MiB total · ${hardwareTierInfo.available_vram_mb} MiB free`
              : t("tierMissing")}
          </Text>
        )}
        <Text>{t("hardware")}</Text>
        <Text type="supporting" color="secondary">
          {t("memory")} · {resources?.detected
            ? (resources.available_vram_mb / 1024).toFixed(1) + " / " + resources.total_ram_gb + " GB"
            : t("unknown")}
        </Text>
        {lowVram && <Banner status="warning" title={t("lowVram")} />}
        <HStack gap={1} wrap="wrap">
          {(["fast", "balanced", "max_quality"] as const).map(goal => (
            <Button key={goal} label={t(goal)} size="sm"
              tooltip={t(`${goal}Hint`)}
              variant={activePresetGoal === goal ? "primary" : "secondary"}
              onClick={() => applyPreset(goal)} />
          ))}
        </HStack>
        <Button
          label={t("applyShort")}
          tooltip={t("applyHint")}
          size="sm"
          variant="secondary"
          icon={
            <Icon icon={SparklesIcon} size="xsm" />
          }
          isDisabled={!hardwareTierInfo}
          onClick={handleApplyTierPresets}
        />
      </VStack>

      <Divider />

      <VStack gap={1}>
        <HStack hAlign="between" vAlign="center">
          <Heading
            level={3}
            accessibilityLevel={2}
          >
            {t("active")}
          </Heading>
          <Badge
            label={
              missingActiveEngines.length === 0
                ? t("ready")
                : t("required")
            }
            variant={
              missingActiveEngines.length === 0
                ? "success"
                : "warning"
            }
          />
        </HStack>
        <Text type="supporting" color="secondary">
          {[
            ...activeStageOrder.map((stage, idx) => {
              const eid =
                selectedEngineIdForStage(stage);
              return `${idx + 1}. ${t(stageNames[stage])} (${ENGINE_LABELS[eid] ?? eid})`;
            }),
            ...(subtitleEnabled
              ? [`STT (${sttEngineId})`]
              : []),
          ].join(" -> ") || t("inactive")}
        </Text>
        {outputSize && (
          <Text type="supporting">
            {t("upscaleOutput")} · {outputSize.width} × {outputSize.height}
          </Text>
        )}
        {missingActiveEngines.length > 0 && (
          <Button
            label={t("engines")}
            size="sm"
            variant="secondary"
            icon={
              <Icon
                icon={WrenchScrewdriverIcon}
                size="xsm"
              />
            }
            onClick={() => onOpenEngineSettings(missingActiveEngines[0])}
          />
        )}
      </VStack>

      <Divider />

      <Selector
        label={t(codecLabel)}
        labelTooltip={t("codecHint")}
        isDisabled={noCodecs}
        disabledMessage={t("codecUnavailable")}
        value={codec}
        onChange={(val) => {
          const selected = codecOptions.find(option => option.value === val && !option.disabled);
          if (selected) {
            markManualEdit();
            setCodec(selected.value);
          }
        }}
        options={codecOptions}
      />

      <MetadataList style={styles.metadataCompact}>
        <MetadataListItem label={t("audio")}>
          {t("passthrough")}
        </MetadataListItem>
      </MetadataList>

      <VStack gap={2}>
        <Selector label={t("checkpoint")} labelTooltip={encoder ? t(encoder === "amf" ? "checkpointHintAmf" : "checkpointHint") : undefined} value={checkpointMode}
          options={[
            { value: "lossless_ffv1", label: t("lossless") },
            { value: "near_lossless_nvenc", label: t(!encoder ? "nearGeneric" : encoder === "amf" ? "nearAmf" : "near"), disabled: hevcDisabled },
          ]}
          onChange={value => {
            if (value === "lossless_ffv1" || (value === "near_lossless_nvenc" && !hevcDisabled)) {
              persist({ checkpointMode: value });
            }
          }}
        />
        <Selector label={t("power")} labelTooltip={t("powerHint")} value={powerEventsReady ? powerAction : "none"}
          isDisabled={!powerEventsReady}
          disabledMessage={t("unsupported")}
          options={ (["none", "sleep", "shutdown"] as const).map(value => ({ value, label: t(value) })) }
          onChange={value => persist({ powerAction: value as PowerAction })}
        />
        {powerEventsReady && powerAction !== "none" && (
          <Switch label={t("successOnly")} value={onlyIfAllSucceeded}
            onChange={value => persist({ onlyIfAllSucceeded: value })}
          />
        )}
        <Switch label={t("same")} value={sameAsSource}
          onChange={value => persist({ sameAsSource: value })}
        />
        <TextInput
          isDisabled={sameAsSource}
          label={t("output")}
          value={sameAsSource ? sourceDirectory(sourcePath) : outputDirectory}
          onChange={setOutputDirectory}
          placeholder={t("output")}
          size="sm"
        />
        <Button
          label={t("choose")}
          size="sm"
          variant="secondary"
          icon={
            <Icon
              icon={FolderOpenIcon}
              size="xsm"
            />
          }
          isDisabled={sameAsSource}
          onClick={handleBrowseOutputDir}
        />
      </VStack>

      <Divider />

      <VStack gap={2}>
        <Switch
          label={t("private")} labelTooltip={[t("privateHint"), t("privacy"), t("guideRecovery")].join(" ")}
          description={t("privacy")}
          value={privateMode}
          onChange={manualChange(onPrivateModeChange)}
          labelPosition="start"
          labelSpacing="spread"
        />
        {privateMode && (
          <HStack gap={2} vAlign="center">
            <Icon
              icon={ShieldCheckIcon}
              size="sm"
            />
            <Badge
              label={t("private")}
              variant="purple"
            />
          </HStack>
        )}
      </VStack>
    </VStack>
  );
}
