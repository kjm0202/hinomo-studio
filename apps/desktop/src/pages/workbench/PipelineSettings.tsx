import { stageNames } from "../../lib/language";
import { PainterOptions, DetectionOptions, FlashOptions } from "../../components/StageOptions";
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
import type { EngineCatalogItem, TspanScale } from "../../lib/types";
import {
  WATERMARK_ENGINE_OPTIONS, MOSAIC_ENGINE_OPTIONS, UPSCALE_ENGINE_OPTIONS, LTX_STAGED_MODE_OPTIONS,
  SEEDVR2_PRECISION_OPTIONS, SEEDVR2_COLOR_CORRECTION_OPTIONS, SEEDVR2_BATCH_SIZE_OPTIONS,
  ENGINE_LABELS, type WorkbenchPageProps,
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
    t, hardwareTierInfo, stageOrder, enabledStages, codec, showDeveloperOptions, showAdvancedPanel,
    setShowAdvancedPanel, markManualEdit, manualChange, toggleDeveloperOptions,
    selectedEngineIdForStage, enginesById, handleApplyTierPresets, handleToggleStage,
    handleMoveStage, handleRestoreDefaultOrder,
  } = pipeline;
  const {
    changeMode, watermarkEngineId, setWatermarkEngineId, detection, setDetection, setPainterEdits,
    maskRegions, autoDetect, isPainter, keepMode, painter,
    cropPadding, setCropPadding, diffuChunkFrames, setDiffuChunkFrames, diffuMaxImgSize,
    setDiffuMaxImgSize, diffuInferenceSteps, setDiffuInferenceSteps, diffuModelPath,
    setDiffuModelPath, dryRunInpaint, setDryRunInpaint,
  } = watermark;
  const {
    sensitivityOptions, mosaicEngineId, setMosaicEngineId, mosaicSensitivity,
    setMosaicSensitivity, ltxStagedMode,
    setLtxStagedMode, ltxStagedPasses, setLtxStagedPasses, mosaicSkipCheck, setMosaicSkipCheck,
    dryRunRestore, setDryRunRestore,
  } = mosaic;
  const {
    flash, setFlash, upscaleEngineId, setUpscaleEngineId, tspanScale, setTspanScale, tspanTileSize, setTspanTileSize,
    tspanTileOverlap, setTspanTileOverlap, tspanModelPath, setTspanModelPath, seedPrecision,
    setSeedPrecision, seedColorCorrection, setSeedColorCorrection, seedEncodeTile,
    setSeedEncodeTile, seedDecodeTile, setSeedDecodeTile, seedVaeOverlap, setSeedVaeOverlap,
    seedBatchSize, setSeedBatchSize, seedBlocksToSwap, setSeedBlocksToSwap, seedModelPath,
    setSeedModelPath, dryRunUpscale, setDryRunUpscale, scaleOptions, applySeedVr2Preset,
  } = upscale;
  const encoder = hardwareTierInfo?.encoder_backend;
  const encoderPrefix = encoder === "amf" ? "AMD VCE " : encoder === "nvenc" ? "NVENC " : "";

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

      {hardwareTierInfo && (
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
        const activeEngineName =
          ENGINE_LABELS[activeEngineId] ??
          activeEngineId;
        const isEnabled = enabledStages[stage];
        const engineItem =
          enginesById.get(activeEngineId);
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
                  labelTooltip={t(`${stageNames[stage]}Hint`)}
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
                  {engineItem && (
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
                      label={t("watermarkEngine")} labelTooltip={t("watermarkHint")}
                      value={watermarkEngineId}
                      onChange={(val) => {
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
                      options={
                        WATERMARK_ENGINE_OPTIONS
                      }
                      size="sm"
                    />
                    <Text>{t("mask")} · {maskRegions.length}</Text>
                    {isPainter && (
                      <>
                        <Switch label={t("keep")} labelTooltip={t("keepHint")} value={keepMode} onChange={changeMode} />
                        <DetectionOptions
                          showDeveloperOptions={showDeveloperOptions}
                          value={detection}
                          onChange={manualChange(setDetection)}
                          missingTargets={!autoDetect}
                        />
                        <PainterOptions value={painter} onChange={manualChange(setPainterEdits)} />
                      </>
                    )}
                    <NumberInput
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
                    />
                    {watermarkEngineId ===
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
                    {showDeveloperOptions && (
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
                      label={t("mosaicEngine")} labelTooltip={t("mosaicHint")}
                      value={mosaicEngineId}
                      onChange={(val) => {
                        if (
                          val ===
                            "mosaic-kukkiri-kiyo-v4" ||
                          val ===
                            "mosaic-kukkiri-kiyo-ltx-v12"
                        ) {
                          markManualEdit();
                          setMosaicEngineId(val);
                        }
                      }}
                      options={MOSAIC_ENGINE_OPTIONS}
                      size="sm"
                    />
                    <Selector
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
                    />
                    {mosaicEngineId ===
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
                    <Switch
                      label={t("skipCheck")}
                      description={t("skipNote")}
                      value={mosaicSkipCheck}
                      onChange={manualChange(setMosaicSkipCheck)}
                      labelPosition="start"
                      labelSpacing="spread"
                      size="sm"
                    />
                    {showDeveloperOptions && (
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
                      label={t("upscaleEngine")} labelTooltip={t("upscaleHint")}
                      value={upscaleEngineId}
                      onChange={(val) => {
                        if (
                          val === "upscale-tspan" ||
                          val === "upscale-flashvsr-plus" ||
                          val ===
                            "upscale-seedvr2-3b" ||
                          val ===
                            "upscale-seedvr2-7b"
                        ) {
                          markManualEdit();
                          setUpscaleEngineId(val);
                          if (
                            hardwareTierInfo &&
                            (val ===
                              "upscale-seedvr2-3b" ||
                              val ===
                                "upscale-seedvr2-7b")
                          ) {
                            applySeedVr2Preset(
                              hardwareTierInfo,
                              val,
                              false
                            );
                          }
                        }
                      }}
                      options={
                        UPSCALE_ENGINE_OPTIONS
                      }
                      size="sm"
                    />
                    {upscaleEngineId !== "upscale-flashvsr-plus" && <Selector
                      label="Upscale Factor"
                      value={String(tspanScale)}
                      onChange={(val) => {
                        if (
                          val === "2" ||
                          val === "4"
                        ) {
                          markManualEdit();
                          setTspanScale(
                            Number(
                              val
                            ) as TspanScale
                          );
                        }
                      }}
                      options={scaleOptions}
                      size="sm"
                    />}
                    {upscaleEngineId === "upscale-flashvsr-plus" ? (
                      <FlashOptions value={flash} onChange={manualChange(setFlash)} />
                    ) : upscaleEngineId === "upscale-tspan" ? (
                      <VStack gap={2}>
                        <NumberInput
                          label="Tile size"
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
                          label="Tile overlap"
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
                          label="Model weights path (optional)"
                          value={tspanModelPath}
                          onChange={manualChange(setTspanModelPath)}
                          placeholder="Default app data cache"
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
                    {showDeveloperOptions && (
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
          description={`${encoderPrefix}${codec.toUpperCase()} + ${t("finalEncodeDesc")}`}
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
