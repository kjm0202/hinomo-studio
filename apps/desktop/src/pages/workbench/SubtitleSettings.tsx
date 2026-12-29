import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { Divider } from "@astryxdesign/core/Divider";
import { HStack, StackItem, VStack } from "@astryxdesign/core/Layout";
import { Selector } from "@astryxdesign/core/Selector";
import { Switch } from "@astryxdesign/core/Switch";
import { Heading, Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import type { EngineCatalogItem } from "../../lib/types";
import { STT_ENGINE_OPTIONS, type WorkbenchPageProps } from "./types";

import type { WorkbenchDraft } from "./useWorkbenchDraft";
import type { WorkbenchJobs } from "./useWorkbenchJobs";
import type { WorkbenchActions } from "./useWorkbenchActions";
import type { ReactNode } from "react";

export function SubtitleSettings({
  privateMode, onOpenEngineSettings, subtitles, isSubmittingJob, missingActiveEngines,
  installButton,
}: Pick<WorkbenchPageProps,
  "privateMode" | "onOpenEngineSettings"
> & Pick<WorkbenchJobs,
  "isSubmittingJob"
> & Pick<WorkbenchActions,
  "missingActiveEngines"
> & {
  subtitles: WorkbenchDraft["subtitles"];
  installButton: (engine?: EngineCatalogItem) => ReactNode;
}) {
  const {
    t, batch, sourcePath, subtitleEnabled, setSubtitleEnabled, sttEngineId, setSttEngineId,
    sourceLanguage, setSourceLanguage, targetLanguage, setTargetLanguage, dryRunStt, setDryRunStt,
    remoteProfileId, setRemoteProfileId, localProfileId, setLocalProfileId, localOnly, setLocalOnly,
    dictionaryName, setDictionaryName, writeSrt, setWriteSrt, dualSubtitles, setDualSubtitles,
    softMux, setSoftMux, setRemoteApproval, remoteOrigin, approval, showDeveloperOptions,
    markManualEdit, manualChange, enginesById, activeStageOrder, remoteProfileOptions,
    localProfileOptions, dictionaryOptions,
  } = subtitles;

  return (
    <VStack gap={3}>
      <Heading level={3} accessibilityLevel={2}>
        {t("subtitleSectionTitle")}
      </Heading>
      <Switch
        label={t("enableSubtitles")} labelTooltip={t("speechHint")}
        description={t("subtitleSectionDesc")}
        value={subtitleEnabled}
        onChange={manualChange(setSubtitleEnabled)}
        labelPosition="start"
        labelSpacing="spread"
        size="sm"
      />
      {subtitleEnabled && (
        <VStack gap={3}>
          <Selector
            label={t("sttEngine")}
            labelTooltip={t("speechHint")}
            value={sttEngineId}
            onChange={(val) => {
              if (
                val === "stt-kotoba-whisper" ||
                val === "stt-whisperx"
              ) {
                markManualEdit();
                setSttEngineId(val);
              }
            }}
            options={STT_ENGINE_OPTIONS}
            size="sm"
          />
          {missingActiveEngines.some(engine => engine.id === sttEngineId) && (
            <HStack gap={2} vAlign="center">
              <Text type="supporting">{t("status")} {t("required")}</Text>
              {installButton(enginesById.get(sttEngineId))}
            </HStack>
          )}
          <HStack gap={2}>
            <StackItem size="fill">
              <TextInput
                label={t("sourceLang")}
                value={sourceLanguage}
                onChange={manualChange(setSourceLanguage)}
                placeholder="ja"
                size="sm"
              />
            </StackItem>
            <StackItem size="fill">
              <TextInput
                label={t("targetLang")}
                value={targetLanguage}
                onChange={manualChange(setTargetLanguage)}
                placeholder="ko"
                size="sm"
              />
            </StackItem>
          </HStack>
          {showDeveloperOptions && (
            <Switch
              label={t("dryStt")}
              labelTooltip={t("dryHint")}
              value={dryRunStt}
              onChange={manualChange(setDryRunStt)}
              labelPosition="start"
              labelSpacing="spread"
              size="sm"
            />
          )}
          <Divider />
          <Selector
            label={t("remoteProfile")}
            labelTooltip={t("translationHint")}
            value={remoteProfileId}
            onChange={(val) => {
              markManualEdit();
              setRemoteProfileId(val ?? "");
              setRemoteApproval(null);
            }}
            options={remoteProfileOptions}
            size="sm"
          />
          <Selector
            label={t("localProfile")}
            labelTooltip={t("translationHint")}
            value={localProfileId}
            onChange={(val) => {
              markManualEdit();
              setLocalProfileId(val ?? "");
            }}
            options={localProfileOptions}
            size="sm"
          />
          <Switch
            label={t("localOnly")}
            description={t("localOnlyDesc")}
            value={localOnly}
            onChange={(checked) => {
              markManualEdit();
              setLocalOnly(checked);
              setRemoteApproval(null);
            }}
            labelPosition="start"
            labelSpacing="spread"
            size="sm"
          />
          <Selector
            label={t("termDict")}
            value={dictionaryName}
            onChange={manualChange(value => setDictionaryName(value ?? ""))}
            options={dictionaryOptions}
            size="sm"
          />
          <Button
            label={t("manageProfiles")}
            size="sm"
            variant="secondary"
            onClick={() => onOpenEngineSettings("translation_profiles")}
          />
          {privateMode && remoteProfileId && !localOnly && (
            <VStack gap={2}>
              <Banner
                status="warning"
                title="Remote translation blocked in Private Mode"
                description={batch.length > 1 ? t("privateBatch") : "Allow this destination for one job only: " + (remoteOrigin ?? "Invalid HTTPS origin")}
              />
              <Switch
                label="Allow Remote Translation for This Job Only (Not Saved)"
                value={!!approval}
                isDisabled={!remoteOrigin || batch.length > 1 || !sourcePath.trim() || isSubmittingJob}
                onChange={enabled => setRemoteApproval(enabled && remoteOrigin ? {
                  profileId: remoteProfileId, origin: remoteOrigin, source: sourcePath.trim(), id: crypto.randomUUID(),
                } : null)}
                labelPosition="start"
                labelSpacing="spread"
                size="sm"
              />
            </VStack>
          )}
          <Divider />
          <Heading level={4} accessibilityLevel={3}>
            {t("subtitleOutputs")}
          </Heading>
          <Switch
            label={t("writeSrt")}
            value={writeSrt}
            onChange={manualChange(setWriteSrt)}
            labelPosition="start"
            labelSpacing="spread"
            size="sm"
          />
          <Switch
            label={t("dualSubtitles")}
            value={dualSubtitles}
            onChange={manualChange(setDualSubtitles)}
            labelPosition="start"
            labelSpacing="spread"
            size="sm"
          />
          <Switch
            label={t("softMux")}
            description={
              activeStageOrder.length === 0
                ? t("softMuxDisabledDesc")
                : t("softMuxEnabledDesc")
            }
            value={softMux}
            isDisabled={activeStageOrder.length === 0}
            onChange={manualChange(setSoftMux)}
            labelPosition="start"
            labelSpacing="spread"
            size="sm"
          />
        </VStack>
      )}
    </VStack>
  );
}
