import { stageNames } from "../../lib/language";
import { macExperimentHint, macStageHints } from "../../lib/platform";
import { PainterOptions, DetectionOptions, FlashOptions, UpscaleOutputOptions } from "../../components/StageOptions";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { Divider } from "@astryxdesign/core/Divider";
import { Icon } from "@astryxdesign/core/Icon";
import { HStack, StackItem, VStack } from "@astryxdesign/core/Layout";
import { List, ListItem } from "@astryxdesign/core/List";
import { NumberInput } from "@astryxdesign/core/NumberInput";
import { Selector } from "@astryxdesign/core/Selector";
import { Switch } from "@astryxdesign/core/Switch";
import { Heading, Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import { ArrowDownIcon, ArrowUpIcon, CpuChipIcon, FilmIcon } from "@heroicons/react/24/outline";
import type { EngineCatalogItem } from "../../lib/types";
import {
  WATERMARK_ENGINE_OPTIONS, MOSAIC_ENGINE_OPTIONS, LTX_STAGED_MODE_OPTIONS,
  SEEDVR2_PRECISION_OPTIONS, SEEDVR2_COLOR_CORRECTION_OPTIONS, SEEDVR2_BATCH_SIZE_OPTIONS,
  type WorkbenchPageProps,
} from "./types";
import { isValidFourNPlusOne } from "./selectors";

import type { WorkbenchDraft } from "./useWorkbenchDraft";
import type { WorkbenchActions } from "./useWorkbenchActions";
import type { ReactNode } from "react";

export function PipelineSettings({
  onOpenEngineSettings, pipeline, watermark, mosaic, upscale, missingActiveEngines, installButton,
}: Pick<WorkbenchPageProps,
  "onOpenEngineSettings"
> & Pick<WorkbenchActions,
  "missingActiveEngines"
> & {
  pipeline: WorkbenchDraft["pipeline"];
  watermark: WorkbenchDraft["watermark"];
  mosaic: WorkbenchDraft["mosaic"];
  upscale: WorkbenchDraft["upscale"];
  installButton: (engine?: EngineCatalogItem) => ReactNode;
}) {
  const {
    mac, engineName, t, hardwareTierInfo, stageOrder, enabledStages, codec, showDeveloperOptions, showAdvancedPanel,
    setShowAdvancedPanel, markManualEdit, manualChange, toggleDeveloperOptions,
    selectedEngineIdForStage, enginesById, handleApplyTierPresets, handleToggleStage,
    handleMoveStage, handleRestoreDefaultOrder,
  } = pipeline;
  const {
    macWatermarkOptions, macDiffu,
    changeMode, watermarkEngineId, setWatermarkEngineId, detection, setDetection, setPainterEdits,
    maskRegions, autoDetect, isPainter, keepMode, painter,
    cropPadding, setCropPadding, diffuChunkFrames, setDiffuChunkFrames, diffuMaxImgSize,
    setDiffuMaxImgSize, diffuInferenceSteps, setDiffuInferenceSteps, diffuModelPath,
    setDiffuModelPath, dryRunInpaint, setDryRunInpaint,
  } = watermark;
  const {
    macMosaicOptions, macLtx,
    sensitivityOptions, mosaicEngineId, setMosaicEngineId, mosaicSensitivity,
    setMosaicSensitivity, ltxStagedMode,
    setLtxStagedMode, ltxStagedPasses, setLtxStagedPasses, mosaicSkipCheck, setMosaicSkipCheck,
    dryRunRestore, setDryRunRestore,
  } = mosaic;
  const {
    upscaleOptions, macSeed, macFlash,
    flash, setFlash, upscaleEngineId, setUpscaleEngineId, upscaleOutput, setUpscaleOutput, mediaInfo,
    tspanTileSize, setTspanTileSize,
    tspanTileOverlap, setTspanTileOverlap, tspanModelPath, setTspanModelPath, seedPrecision,
    setSeedPrecision, seedColorCorrection, setSeedColorCorrection, seedEncodeTile,
    setSeedEncodeTile, seedDecodeTile, setSeedDecodeTile, seedVaeOverlap, setSeedVaeOverlap,
    seedBatchSize, setSeedBatchSize, seedBlocksToSwap, setSeedBlocksToSwap, seedModelPath,
    setSeedModelPath, dryRunUpscale, setDryRunUpscale, applySeedVr2Preset,
  } = upscale;

  return (
    <VStack gap={3}>
      <HStack hAlign="between" vAlign="center">
        <Heading level={3} accessibilityLevel={2}>
          {t("order")}
        </Heading>
        <Button
          label={t("defaultOrder")}
          size="sm"
          variant="ghost"
          onClick={handleRestoreDefaultOrder}
        />
      </HStack>

      {!mac && hardwareTierInfo && (
        <HStack hAlign="between" vAlign="center" gap={2} wrap="wrap">
          <Text type="supporting" color="secondary">
            {t("tier")} · {hardwareTierInfo.tier_label}
            {hardwareTierInfo.detected
              ? ` (${hardwareTierInfo.total_vram_mb} MiB)`
              : ` (${t("fallback")})`}
          </Text>
          <Button
            label={t("applyShort")}
            tooltip={t("applyHint")}
            size="sm"
            variant="secondary"
            onClick={handleApplyTierPresets}
          />
        </HStack>
      )}

      <Divider />

      {stageOrder.map((stage, index) => {
        const title = t(stageNames[stage]);
        const activeEngineId =
          selectedEngineIdForStage(stage);
        const activeEngineName = engineName(activeEngineId);
        const isEnabled = enabledStages[stage];
        const engineItem =
          enginesById.get(activeEngineId);
        const hint = mac && engineItem ? macExperimentHint(engineItem) : null;
        return (
          <VStack key={stage} gap={2}>
            <HStack
              hAlign="between"
              vAlign="center"
              gap={2}
            >
              <StackItem size="fill">
                <Switch
                  label={`${index + 1}. ${title}`}
                  labelTooltip={mac ? t(macStageHints[stage]) : t(`${stageNames[stage]}Hint`)}
                  description={activeEngineName}
                  value={isEnabled}
                  onChange={(checked) =>
                    handleToggleStage(
                      stage,
                      checked
                    )
                  }
                  size="sm"
                />
              </StackItem>
              <HStack gap={1} vAlign="center">
                <Button
                  label={t("up") + " · " + title}
                  size="sm"
                  variant="ghost"
                  isIconOnly
                  isDisabled={index === 0}
                  icon={
                    <Icon
                      icon={ArrowUpIcon}
                      size="xsm"
                    />
                  }
                  onClick={() =>
                    handleMoveStage(index, -1)
                  }
                />
                <Button
                  label={t("down") + " · " + title}
                  size="sm"
                  variant="ghost"
                  isIconOnly
                  isDisabled={
                    index === stageOrder.length - 1
                  }
                  icon={
                    <Icon
                      icon={ArrowDownIcon}
                      size="xsm"
                    />
                  }
                  onClick={() =>
                    handleMoveStage(index, 1)
                  }
                />
              </HStack>
            </HStack>

            {isEnabled && (
              <VStack gap={2}>
                <HStack
                  hAlign="between"
                  vAlign="center"
                  wrap="wrap"
                  gap={1}
                >
                  <Text
                    type="supporting"
                    color="secondary"
                  >
                    {t("status")}{" "}
                    {engineItem?.installed
                      ? t("installed")
                      : t("required")}
                  </Text>
                  {installButton(engineItem)}
                  {engineItem && !mac && (
                    <Text
                      type="supporting"
                      color="secondary"
                    >
                      {t("minVram")}{" "}
                      {engineItem.min_vram_mb} MB
                    </Text>
                  )}
                </HStack>

                {stage === "watermark_removal" && (
                  <VStack gap={2}>
                    <Selector
                      label={t("watermarkEngine")} labelTooltip={t(mac ? "macMask" : "watermarkHint")}
                      value={watermarkEngineId}
                      onChange={(val) => {
                        if (mac && !macWatermarkOptions.some(option => option.value === val)) return;
                        if (
                          val ===
                            "watermark-lama" ||
                          val === "watermark-propainterx" ||
                          val ===
                            "watermark-diffueraser"
                        ) {
                          markManualEdit();
                          setWatermarkEngineId(val);
                        }
                      }}
                      options={mac ? macWatermarkOptions : WATERMARK_ENGINE_OPTIONS}
                      size="sm"
                    />
                    {hint && <Banner status="warning" title={t("macExperimental")} description={t(hint)} />}
                    {macDiffu && <Text type="supporting">{t("macDiffuLicense")}</Text>}
                    {macDiffu && engineItem?.estimated_weights_gb != null && !engineItem.weights_ready && (
                      <Text type="supporting" color="secondary">
                        {t("opFirstRun").replace("{size}", `${engineItem.estimated_weights_gb} GB`)}
                      </Text>
                    )}
                    <Text>{t("mask")} · {maskRegions.length}</Text>
                    {isPainter && (
                      <>
                        <Switch label={t("keep")} labelTooltip={t(mac ? "macKeep" : "keepHint")} value={keepMode} onChange={changeMode} />
                        {!mac && <DetectionOptions
                          showDeveloperOptions={showDeveloperOptions}
                          value={detection}
                          onChange={manualChange(setDetection)}
                          missingTargets={!autoDetect}
                        />}
                        <PainterOptions allowFp16={!mac} value={painter} onChange={manualChange(setPainterEdits)} />
                      </>
                    )}
                    {!macDiffu && <NumberInput
                      label={t("crop")}
                      value={cropPadding}
                      onChange={(val) => {
                        markManualEdit();
                        setCropPadding(val);
                      }}
                      min={0}
                      max={256}
                      step={8}
                      units={t("pixels")}
                      size="sm"
                      isIntegerOnly
                    />}
                    {!mac && watermarkEngineId ===
                      "watermark-diffueraser" && (
                      <VStack gap={2}>
                        <NumberInput
                          label="Chunk frames"
                          value={diffuChunkFrames}
                          onChange={(val) => {
                            markManualEdit();
                            setDiffuChunkFrames(
                              val
                            );
                          }}
                          min={1}
                          max={64}
                          step={1}
                          size="sm"
                          isIntegerOnly
                        />
                        <NumberInput
                          label="Max image size"
                          value={diffuMaxImgSize}
                          onChange={(val) => {
                            markManualEdit();
                            setDiffuMaxImgSize(val);
                          }}
                          min={256}
                          max={4096}
                          step={64}
                          units={t("pixels")}
                          size="sm"
                          isIntegerOnly
                        />
                        <NumberInput
                          label="Inference steps"
                          value={
                            diffuInferenceSteps
                          }
                          onChange={(val) => {
                            markManualEdit();
                            setDiffuInferenceSteps(
                              val
                            );
                          }}
                          min={1}
                          max={50}
                          step={1}
                          size="sm"
                          isIntegerOnly
                        />
                        <TextInput
                          label="Model weights path (optional)"
                          value={diffuModelPath}
                          onChange={manualChange(setDiffuModelPath)}
                          placeholder="Default app data cache"
                          size="sm"
                        />
                      </VStack>
                    )}
                    {showDeveloperOptions && !macDiffu && (
                      <Switch
                        label={t("dryWatermark")}
                        labelTooltip={t("dryHint")}
                        value={dryRunInpaint}
                        onChange={manualChange(setDryRunInpaint)}
                        labelPosition="start"
                        labelSpacing="spread"
                        size="sm"
                      />
                    )}
                  </VStack>
                )}

                {stage === "mosaic_restoration" && (
                  <VStack gap={2}>
                    <Selector
                      label={t("mosaicEngine")} labelTooltip={t(mac ? "macMosaic" : "mosaicHint")}
                      value={mosaicEngineId}
                      onChange={(val) => {
                        if (mac && !macMosaicOptions.some(option => option.value === val && !option.disabled)) return;
                        if (
                          val ===
                            "mosaic-kukkiri-kiyo-v4" ||
                          (mac && val === "mosaic-lada-basicvsrpp") ||
                          val ===
                            "mosaic-kukkiri-kiyo-ltx-v12"
                        ) {
                          markManualEdit();
                          setMosaicEngineId(val);
                        }
                      }}
                      options={mac ? macMosaicOptions : MOSAIC_ENGINE_OPTIONS}
                      size="sm"
                    />
                    {hint && <Banner status="warning" title={t("macExperimental")} description={t(hint)} />}
                    {mosaicEngineId !== "mosaic-lada-basicvsrpp" && <Selector
                      label={t("sensitivity")}
                      value={mosaicSensitivity}
                      onChange={(val) => {
                        if (
                          val === "low" ||
                          val === "medium" ||
                          val === "high"
                        ) {
                          markManualEdit();
                          setMosaicSensitivity(val);
                        }
                      }}
                      options={sensitivityOptions}
                      size="sm"
                    />}
                    {!mac && mosaicEngineId ===
                      "mosaic-kukkiri-kiyo-ltx-v12" && (
                      <VStack gap={2}>
                        <Banner
                          status="warning"
                          title="LTX-2.5 weights & memory"
                          description="Approx. 17 GB weights download, 32 GB RAM recommended, LTX-2.x Community License."
                        />
                        <Selector
                          label="Staged mode"
                          value={ltxStagedMode}
                          onChange={(val) => {
                            if (
                              val === "auto" ||
                              val === "single" ||
                              val === "staged"
                            ) {
                              markManualEdit();
                              setLtxStagedMode(val);
                            }
                          }}
                          options={
                            LTX_STAGED_MODE_OPTIONS
                          }
                          size="sm"
                        />
                        <NumberInput
                          label="Staged passes"
                          value={ltxStagedPasses}
                          onChange={(val) => {
                            markManualEdit();
                            setLtxStagedPasses(val);
                          }}
                          min={1}
                          max={8}
                          step={1}
                          size="sm"
                          isIntegerOnly
                        />
                      </VStack>
                    )}
                    {!macLtx && mosaicEngineId !== "mosaic-lada-basicvsrpp" && <Switch
                      label={t("skipCheck")}
                      description={t("skipNote")}
                      value={mosaicSkipCheck}
                      onChange={manualChange(setMosaicSkipCheck)}
                      labelPosition="start"
                      labelSpacing="spread"
                      size="sm"
                    />}
                    {showDeveloperOptions && !macLtx && mosaicEngineId !== "mosaic-lada-basicvsrpp" && (
                      <Switch
                        label={t("dryMosaic")}
                        labelTooltip={t("dryHint")}
                        value={dryRunRestore}
                        onChange={manualChange(setDryRunRestore)}
                        labelPosition="start"
                        labelSpacing="spread"
                        size="sm"
                      />
                    )}
                  </VStack>
                )}

                {stage === "upscaling" && (
                  <VStack gap={2}>
                    <Selector
                      label={t("upscaleEngine")} labelTooltip={t(mac ? "macUpscale" : "upscaleHint")}
                      value={upscaleEngineId}
                      onChange={(val) => {
                        if (!upscaleOptions.some(option => option.value === val && !("disabled" in option && option.disabled))) return;
                        if (
                          val === "upscale-tspan" ||
                          val === "upscale-flashvsr-plus" ||
                          val === "upscale-seedvr2-3b" ||
                          val === "upscale-seedvr2-7b"
                        ) {
                          markManualEdit();
                          setUpscaleEngineId(val);
                          if (
                            !mac && hardwareTierInfo &&
                            (val === "upscale-seedvr2-3b" || val === "upscale-seedvr2-7b")
                          ) {
                            applySeedVr2Preset(hardwareTierInfo, val);
                          }
                        }
                      }}
                      options={upscaleOptions}
                      size="sm"
                    />
                    {!macSeed && !macFlash && <UpscaleOutputOptions
                      value={upscaleOutput}
                      onChange={manualChange(setUpscaleOutput)}
                      source={mediaInfo}
                    />}
                    {macSeed ? (
                      <Banner status="warning" title={t("macSeedTitle")} description={t(hint ?? "macSeedMemory")} />
                    ) : macFlash ? (
                      <Banner status="warning" title={t("macFlashTitle")} description={t("macFlashMemory")} />
                    ) : upscaleEngineId === "upscale-flashvsr-plus" ? (
                      <FlashOptions value={flash} onChange={manualChange(setFlash)} />
                    ) : upscaleEngineId === "upscale-tspan" ? (
                      <VStack gap={2}>
                        <NumberInput
                          label={t("tileSize")}
                          labelTooltip={t("tileHint")}
                          value={tspanTileSize}
                          onChange={(val) => {
                            markManualEdit();
                            setTspanTileSize(val);
                          }}
                          min={64}
                          max={2048}
                          step={64}
                          units={t("pixels")}
                          size="sm"
                          isIntegerOnly
                        />
                        <NumberInput
                          label={t("tileOverlap")}
                          labelTooltip={t("overlapHint")}
                          value={tspanTileOverlap}
                          onChange={(val) => {
                            markManualEdit();
                            setTspanTileOverlap(
                              val
                            );
                          }}
                          min={0}
                          max={1023}
                          step={8}
                          units={t("pixels")}
                          size="sm"
                          isIntegerOnly
                        />
                        <TextInput
                          label={t("weightsFile")}
                          value={tspanModelPath}
                          onChange={manualChange(setTspanModelPath)}
                          placeholder={t("defaultWeightsCache")}
                          size="sm"
                        />
                      </VStack>
                    ) : (
                      <VStack gap={2}>
                        <Banner
                          status="info"
                          title="SeedVR2 runtime & 16 GB VRAM note"
                          description="Keep VAE decode tile <= 512 on 16 GB VRAM. Real inference requires the NumZ SeedVR2 runtime package and local model weights."
                        />
                        <Selector
                          label="Precision"
                          labelTooltip={t("precisionHint")}
                          value={seedPrecision}
                          onChange={(val) => {
                            if (
                              val === "fp8" ||
                              val === "bf16" ||
                              val === "fp16"
                            ) {
                              markManualEdit();
                              setSeedPrecision(val);
                            }
                          }}
                          options={
                            SEEDVR2_PRECISION_OPTIONS
                          }
                          size="sm"
                        />
                        <Selector
                          label="Color correction"
                          labelTooltip={t("colorHint")}
                          value={
                            seedColorCorrection
                          }
                          onChange={(val) => {
                            if (
                              val === "lab" ||
                              val === "none"
                            ) {
                              markManualEdit();
                              setSeedColorCorrection(
                                val
                              );
                            }
                          }}
                          options={
                            SEEDVR2_COLOR_CORRECTION_OPTIONS
                          }
                          size="sm"
                        />
                        <NumberInput
                          label="VAE encode tile size"
                          labelTooltip={t("tileHint")}
                          value={seedEncodeTile}
                          onChange={(val) => {
                            markManualEdit();
                            setSeedEncodeTile(val);
                          }}
                          min={128}
                          max={2048}
                          step={64}
                          units={t("pixels")}
                          size="sm"
                          isIntegerOnly
                        />
                        <NumberInput
                          label="VAE decode tile size"
                          labelTooltip={t("tileHint")}
                          value={seedDecodeTile}
                          onChange={(val) => {
                            markManualEdit();
                            setSeedDecodeTile(val);
                          }}
                          min={128}
                          max={512}
                          step={64}
                          units={t("pixels")}
                          size="sm"
                          isIntegerOnly
                        />
                        <NumberInput
                          label="VAE overlap"
                          labelTooltip={t("overlapHint")}
                          value={seedVaeOverlap}
                          onChange={(val) => {
                            markManualEdit();
                            setSeedVaeOverlap(val);
                          }}
                          min={0}
                          max={511}
                          step={16}
                          units={t("pixels")}
                          size="sm"
                          isIntegerOnly
                        />
                        <Selector
                          label="Batch size (4n+1)"
                          labelTooltip={t("batchHint")}
                          value={String(
                            seedBatchSize
                          )}
                          onChange={(val) => {
                            const parsed =
                              Number(val);
                            if (
                              isValidFourNPlusOne(
                                parsed
                              )
                            ) {
                              markManualEdit();
                              setSeedBatchSize(
                                parsed
                              );
                            }
                          }}
                          options={
                            SEEDVR2_BATCH_SIZE_OPTIONS
                          }
                          size="sm"
                        />
                        <NumberInput
                          label="Blocks to swap"
                          value={seedBlocksToSwap}
                          onChange={(val) => {
                            markManualEdit();
                            setSeedBlocksToSwap(
                              val
                            );
                          }}
                          min={0}
                          max={32}
                          step={1}
                          size="sm"
                          isIntegerOnly
                        />
                        <TextInput
                          label="Model weights path (optional)"
                          value={seedModelPath}
                          onChange={manualChange(setSeedModelPath)}
                          placeholder="Default app data cache"
                          size="sm"
                        />
                      </VStack>
                    )}
                    {showDeveloperOptions && !macSeed && !macFlash && (
                      <Switch
                        label={t("dryUpscale")}
                        labelTooltip={t("dryHint")}
                        value={dryRunUpscale}
                        onChange={manualChange(setDryRunUpscale)}
                        labelPosition="start"
                        labelSpacing="spread"
                        size="sm"
                      />
                    )}
                  </VStack>
                )}
              </VStack>
            )}
            <Divider />
          </VStack>
        );
      })}

      <List density="compact">
        <ListItem
          label={t("encode")}
          description={`${mac ? "VideoToolbox" : "NVENC"} ${codec.toUpperCase()} + ${t("finalEncodeDesc")}`}
          startContent={
            <Icon icon={FilmIcon} size="sm" />
          }
        />
      </List>

      {missingActiveEngines.length > 0 && (
        <Button
          label={t("installMissing")}
          size="sm"
          variant="secondary"
          icon={
            <Icon icon={CpuChipIcon} size="xsm" />
          }
          onClick={() => onOpenEngineSettings(missingActiveEngines[0])}
        />
      )}

      <Divider />

      <VStack gap={2}>
        <Button
          label={t("advancedOptions")}
          size="sm"
          variant="ghost"
          onClick={() =>
            setShowAdvancedPanel((prev) => !prev)
          }
        />
        {(showAdvancedPanel || showDeveloperOptions) && (
          <Switch
            label={t("developerOptions")}
            labelTooltip={t("dryHint")}
            value={showDeveloperOptions}
            onChange={toggleDeveloperOptions}
            size="sm"
          />
        )}
      </VStack>
    </VStack>
  );
}
