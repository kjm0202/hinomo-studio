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
import { styles, type WorkbenchPageProps } from "./types";

import type { WorkbenchDraft } from "./useWorkbenchDraft";
import type { WorkbenchActions } from "./useWorkbenchActions";

function MacHardwareDetails({ resources, t }: Pick<WorkbenchDraft["output"], "resources" | "t">) {
  const hardware = resources?.mac_hardware;
  const model = [hardware?.device_name, hardware?.chip_name].filter(Boolean).join(" · ");
  const coreLabel = (count: number | null | undefined, unit: "CPU" | "GPU") =>
    count ? `${t("macCores").replace("{count}", String(count))} ${unit}` : null;
  const cores = [coreLabel(hardware?.cpu_cores, "CPU"), coreLabel(hardware?.gpu_cores, "GPU")]
    .filter(Boolean).join(" · ");
  const memory = resources?.total_ram_gb ? `${resources.total_ram_gb} GB ${t("macMemory")}` : null;

  return (
    <VStack gap={1}>
      {model && <Text>{model}</Text>}
      {cores && <Text type="supporting" color="secondary">{cores}</Text>}
      {memory && <Text type="supporting" color="secondary">{memory}</Text>}
      {!model && !cores && !memory && (
        <Text type="supporting" color="secondary">{t(resources === undefined ? "detecting" : "unknown")}</Text>
      )}
    </VStack>
  );
}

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
    mac, macError, engineName,
    t, activePresetGoal, sameAsSource, checkpointMode, powerAction, onlyIfAllSucceeded, resources,
    persist, outputDirectory, setOutputDirectory, sourcePath, hardwareTierInfo, subtitleEnabled,
    sttLabel, codec, setCodec, codecOptions, markManualEdit, manualChange,
    selectedEngineIdForStage, activeStageOrder, handleApplyTierPresets, handleBrowseOutputDir,
    applyPreset, lowVram, outputSize,
  } = output;
  const showVideoOutput = !mac || activeStageOrder.length > 0;
  const tierHeading = <Heading level={3} accessibilityLevel={2}>{t("tier")}</Heading>;

  return (
    <VStack gap={3}>
      {mac ? (
        <VStack gap={2}>
          {tierHeading}
          <MacHardwareDetails resources={resources} t={t} />
          {resources?.unified_memory_ready === false && <Banner status="warning" title={t("macPressure")} />}
          {macError && macError !== "macCheckingEngines" && <Banner status="warning" title={t(macError)} />}
        </VStack>
      ) : <VStack gap={2}>
        <HStack hAlign="between" vAlign="center">
          {tierHeading}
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
              ? `GPU VRAM: ${hardwareTierInfo.total_vram_mb} MiB total · ${hardwareTierInfo.available_vram_mb} MiB free`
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
      </VStack>}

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
            label={macError === "macCheckingEngines" ? t(macError)
              : missingActiveEngines.length || macError ? t("required") : t("ready")}
            variant={macError === "macCheckingEngines" ? "neutral"
              : missingActiveEngines.length || macError ? "warning" : "success"}
          />
        </HStack>
        <Text type="supporting" color="secondary">
          {[
            ...activeStageOrder.map((stage, idx) => {
              const eid =
                selectedEngineIdForStage(stage);
              return `${idx + 1}. ${t(stageNames[stage])} (${engineName(eid)})`;
            }),
            ...(subtitleEnabled
              ? [`STT (${sttLabel})`]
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

      {showVideoOutput && codecOptions.length > 0 && <Selector
        label={mac ? "Apple VideoToolbox" : t("codec")} labelTooltip={t(mac ? "macCodec" : "codecHint")}
        value={codec}
        onChange={(val) => {
          const option = codecOptions.find(option => option.value === val);
          if (option) {
            markManualEdit();
            setCodec(option.value);
          }
        }}
        options={codecOptions}
      />}

      {(showVideoOutput || subtitleEnabled) && (
        <MetadataList style={styles.metadataCompact}>
          <MetadataListItem label={t(showVideoOutput ? "audio" : "subtitles")}>
            {t(showVideoOutput ? "passthrough" : "macSrtOnly")}
          </MetadataListItem>
        </MetadataList>
      )}

      <VStack gap={2}>
        {!mac && <>
        <Selector label={t("checkpoint")} labelTooltip={t("checkpointHint")} value={checkpointMode}
          options={[
            { value: "lossless_ffv1", label: t("lossless") },
            { value: "near_lossless_nvenc", label: t("near") },
          ]}
          onChange={value => persist({
            checkpointMode: value === "near_lossless_nvenc" ? value : "lossless_ffv1",
          })}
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
        </>}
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
          label={t("private")} labelTooltip={mac ? t("macPrivate") : [t("privateHint"), t("privacy"), t("guideRecovery")].join(" ")}
          description={t(mac ? "macPrivate" : "privacy")}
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
