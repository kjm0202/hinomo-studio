import { useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { HStack, VStack } from "@astryxdesign/core/Layout";
import { Text } from "@astryxdesign/core/Text";
import { useToast } from "@astryxdesign/core/Toast";
import { useTranslation } from "../lib/language";
import { clearEngineWeights, formatBytes, openEngineFolder } from "../lib/tauriBridge";
import type { EngineCatalogItem } from "../lib/types";
import { HelpHint } from "./HelpHint";

const labels = {
  unknown: "weightsUnknown",
  missing: "weightsMissing",
  partial: "weightsPartial",
  ready: "ready",
} as const;

export function EngineStorageActions({ engine, onRefresh, busy }: {
  engine: EngineCatalogItem;
  onRefresh: () => Promise<void>;
  busy: boolean;
}) {
  const t = useTranslation();
  const toast = useToast();
  const [confirming, setConfirming] = useState(false);
  const [clearing, setClearing] = useState(false);
  const status = engine.weights_status ?? (engine.weights_ready ? "ready" : engine.weights_bytes > 0 ? "partial" : "unknown");
  const hasExternalWeights = !engine.weights_managed &&
    (Boolean(engine.weights_path) || engine.weights_bytes > 0 || status === "ready" || status === "partial");
  const clearDisabled = busy || clearing;
  const canClear = engine.weights_managed === true &&
    (engine.weights_bytes > 0 || status === "partial" || status === "ready");

  const reportError = (error: unknown) => toast({
    body: String(error), type: "error", uniqueID: `storage-${engine.id}`,
  });
  const clear = async () => {
    if (!canClear || clearDisabled) return;
    setConfirming(false);
    setClearing(true);
    try {
      const bytes = await clearEngineWeights(engine.id);
      toast({ body: t("weightsCleared").replace("{size}", formatBytes(bytes)), uniqueID: `cleared-${engine.id}` });
    } catch (error) {
      reportError(error);
    } finally {
      await onRefresh().catch(reportError);
      setClearing(false);
    }
  };

  const folder = (target: "runtime" | "weights", path: string | null) => path && (
    <HStack gap={2} wrap="wrap" vAlign="center">
      <Text type="supporting">{t(target)} · {path}</Text>
      <Button size="sm" variant="secondary" label={t("openEngineFolder")}
        onClick={() => void openEngineFolder(engine.id, target).catch(reportError)} />
    </HStack>
  );

  return (
    <VStack gap={1} style={{ overflowWrap: "anywhere" }}>
      <Text type="body">
        {t("weights")} · {t(labels[status])}
        {status !== "unknown" && " · " + formatBytes(engine.weights_bytes)} <HelpHint topic="weightsHint" />
      </Text>
      {folder("runtime", engine.venv_path)}
      {folder("weights", engine.weights_path)}
      {hasExternalWeights && <Text type="supporting">{t("externalWeights")}</Text>}
      {canClear && (
        <HStack>
          <Button size="sm" variant="secondary" label={t("clearWeights")} isDisabled={clearDisabled}
            onClick={() => setConfirming(true)} />
        </HStack>
      )}
      <Dialog isOpen={confirming && canClear} onOpenChange={setConfirming} purpose="form" padding={4}>
        <VStack gap={3}>
          <DialogHeader title={engine.display_name} onOpenChange={setConfirming} />
          <Text>{t("clearWeightsConfirm")}</Text>
          <HStack gap={2} hAlign="end">
            <Button label={t("cancel")} variant="secondary" onClick={() => setConfirming(false)} />
            <Button label={t("clearWeights")} isDisabled={clearDisabled} onClick={clear} />
          </HStack>
        </VStack>
      </Dialog>
    </VStack>
  );
}
