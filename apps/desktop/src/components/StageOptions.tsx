import { NumberInput } from "@astryxdesign/core/NumberInput";
import { Selector } from "@astryxdesign/core/Selector";
import { Switch } from "@astryxdesign/core/Switch";
import { TextInput } from "@astryxdesign/core/TextInput";
import { Banner } from "@astryxdesign/core/Banner";
import { HStack, StackItem } from "@astryxdesign/core/Layout";
import { Text } from "@astryxdesign/core/Text";
import { useTranslation } from "../lib/language";
import type { MessageKey } from "../lib/i18n";
import type { OutputSize } from "../lib/types";
import { editSize, resolveUpscaleOutput, type UpscaleOutput } from "../lib/upscaleOutput";
import type { detectionDefaults } from "../lib/watermarkDetection";

export const painterDefaults = {
  neighbor_length: 10,
  ref_stride: 10,
  subvideo_length: 80,
  raft_iter: 20,
  mask_dilation: 4,
  fp16: true,
};

export const flashDefaults = {
  mode: "tiny" as "tiny" | "tiny-long" | "full",
  sparse_ratio: 2,
  local_range: 11,
  color_fix: true,
};

type SettingsProps<T> = { value: T; onChange: (settings: T) => void };

export function PainterOptions({
  value, onChange, allowFp16,
}: SettingsProps<typeof painterDefaults> & { allowFp16: boolean }) {
  const t = useTranslation();
  const fields: [Exclude<keyof typeof value, "fp16">, MessageKey][] = [
    ["neighbor_length", "neighbor"],
    ["ref_stride", "stride"],
    ["subvideo_length", "subvideo"],
    ["raft_iter", "raft"],
    ["mask_dilation", "dilation"],
  ];
  return (
    <>
      <Banner status="warning" title={t("license")} />
      {fields.map(([key, label]) => (
        <NumberInput
          key={key}
          size="sm"
          label={t(label)}
          value={value[key]}
          min={key === "mask_dilation" ? 0 : key === "neighbor_length" || key === "subvideo_length" ? 2 : 1}
          max={4096}
          isIntegerOnly
          onChange={(n) => onChange({ ...value, [key]: n })}
        />
      ))}
      {allowFp16 && (
        <Switch
          label={t("fp16")} labelTooltip={t("precisionHint")}
          value={value.fp16}
          onChange={(fp16) => onChange({ ...value, fp16 })}
        />
      )}
    </>
  );
}

export function UpscaleOutputOptions({
  value, onChange, source,
}: SettingsProps<UpscaleOutput> & { source: OutputSize | null }) {
  const t = useTranslation();
  const { size, error, nativeScale, usesLanczos, changesAspect } = resolveUpscaleOutput(value, source);
  const custom = typeof value === "number" ? null : value;
  return (
    <>
      <Selector
        label={t("upscaleOutput")}
        labelTooltip={t("upscaleOutputHint")}
        value={custom ? "custom" : String(value)}
        options={[
          { label: t("scale15x"), value: "1.5" },
          { label: t("scale2x"), value: "2" },
          { label: t("scale3x"), value: "3" },
          { label: t("scale4x"), value: "4" },
          { label: t("customResolution"), value: "custom" },
        ]}
        onChange={(option) => {
          if (option === "custom") {
            onChange({
              width: size ? String(size.width) : "",
              height: size ? String(size.height) : "",
              lockAspect: !!source,
            });
          } else {
            const factor = Number(option);
            if (factor === 1.5 || factor === 2 || factor === 3 || factor === 4) onChange(factor);
          }
        }}
        size="sm"
      />
      {custom && (
        <>
          <HStack gap={2}>
            {(["width", "height"] as const).map(axis => (
              <StackItem key={axis} size="fill">
                <TextInput
                  label={t(axis === "width" ? "outputWidth" : "outputHeight")}
                  value={custom[axis]}
                  placeholder={axis === "width" ? "1920" : "1080"}
                  inputMode="numeric"
                  size="sm"
                  onChange={text => onChange(editSize(custom, source, axis, text.trim()))}
                />
              </StackItem>
            ))}
          </HStack>
          {source && (
            <Switch
              label={t("keepAspect")}
              value={custom.lockAspect}
              size="sm"
              labelPosition="start"
              labelSpacing="spread"
              onChange={lockAspect => onChange(editSize({ ...custom, lockAspect }, source, "width", custom.width))}
            />
          )}
        </>
      )}
      {error ? <Banner status="error" title={t(error)} /> : (
        <>
          {changesAspect && <Banner status="warning" title={t("aspectChange")} />}
          {nativeScale && (
            <Text type="supporting" color="secondary">
              AI {nativeScale}×{usesLanczos && " → Lanczos"}{size && ` → ${size.width} × ${size.height}`}
            </Text>
          )}
        </>
      )}
    </>
  );
}

export function FlashOptions({ value, onChange }: SettingsProps<typeof flashDefaults>) {
  const t = useTranslation();
  return (
    <>
      <Selector
        label={t("mode")}
        value={value.mode}
        options={["tiny", "tiny-long", "full"].map((mode) => ({ value: mode, label: mode }))}
        onChange={(mode) => onChange({ ...value, mode: mode as typeof value.mode })}
      />
      <NumberInput
        label={t("sparse")}
        value={value.sparse_ratio}
        min={0.1}
        step={0.1}
        onChange={(sparse_ratio) => onChange({ ...value, sparse_ratio })}
      />
      <NumberInput
        label={t("local")}
        value={value.local_range}
        min={1}
        isIntegerOnly
        onChange={(local_range) => onChange({ ...value, local_range })}
      />
      <Switch
        label={t("color")} labelTooltip={t("colorHint")}
        value={value.color_fix}
        onChange={(color_fix) => onChange({ ...value, color_fix })}
      />
    </>
  );
}

export function DetectionOptions({ value, onChange, missingTargets, showDeveloperOptions }: SettingsProps<typeof detectionDefaults> & { missingTargets: boolean; showDeveloperOptions: boolean }) {
  const t = useTranslation();
  return (
    <>
      <Switch
        label={t("detect")} labelTooltip={t("detectHint")}
        value={value.enabled}
        onChange={(enabled) => onChange({ ...value, enabled })}
      />
      {value.enabled && (
        <>
          <Selector
            label={t("backend")} labelTooltip={t("detectHint")}
            value={value.backend}
            options={[
              { value: "auto", label: t("auto") },
              { value: "florence2", label: "Florence-2" },
              { value: "ocr", label: "OCR" },
              ...(showDeveloperOptions ? [{ value: "dry_run", label: t("dry") }] : []),
            ]}
            onChange={(backend) => onChange({ ...value, backend: backend as typeof value.backend })}
          />
          <TextInput
            label={t("target")}
            value={value.target_texts}
            onChange={(target_texts) => onChange({ ...value, target_texts })}
          />
          <TextInput
            label={t("preserve")} labelTooltip={t("keepHint")}
            value={value.preserve_texts}
            onChange={(preserve_texts) => onChange({ ...value, preserve_texts })}
          />
          {value.backend === "ocr" ? (
            <Banner status="warning" title={t("ocrTargets")} />
          ) : (
            <TextInput
              label={t("prompts")}
              value={value.prompts}
              onChange={(prompts) => onChange({ ...value, prompts })}
            />
          )}
          {missingTargets && value.backend !== "ocr" && (
            <Banner status="warning" title={t("autoTargets")} />
          )}
          <NumberInput
            label={t("sample")}
            value={value.sample_interval_frames}
            min={1}
            isIntegerOnly
            onChange={(sample_interval_frames) => onChange({ ...value, sample_interval_frames })}
          />
          <NumberInput
            label={t("threshold")}
            value={value.keep_zone_overlap_threshold}
            min={0}
            max={1}
            step={0.05}
            onChange={(keep_zone_overlap_threshold) =>
              onChange({ ...value, keep_zone_overlap_threshold })
            }
          />
        </>
      )}
    </>
  );
}
