import { useEffect, useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { HStack, VStack } from "@astryxdesign/core/Layout";
import { ProgressBar } from "@astryxdesign/core/ProgressBar";
import { Text } from "@astryxdesign/core/Text";
import { useToast } from "@astryxdesign/core/Toast";
import { useTranslation } from "../lib/language";
import { macExperimentHint } from "../lib/platform";
import { formatElapsed, formatEstimatedGb, formatEta, formatSpeed } from "../lib/operationState";
import { cancelEngineInstall, cancelPreviewSample, formatBytes } from "../lib/tauriBridge";
import type { EngineCatalogItem, OperationSnapshot } from "../lib/types";

export function OperationProgress({ operation, name, cancelling, onCancelling }: {
  operation: OperationSnapshot;
  name?: string;
  cancelling: boolean;
  onCancelling: (id: string, pending: boolean) => void;
}) {
  const t = useTranslation();
  const toast = useToast();
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);

  const op = operation;
  const stopping = cancelling || op.state === "cancelling";
  const cancel = async () => {
    if (stopping) return;
    onCancelling(op.operation_id, true);
    try {
      if (op.kind === "preview") await cancelPreviewSample();
      else if (op.engine_id) await cancelEngineInstall(op.engine_id);
    } catch (error) {
      onCancelling(op.operation_id, false);
      toast({ body: String(error), type: "error", uniqueID: `cancel-${op.operation_id}` });
    }
  };

  const elapsed = formatElapsed(op.started_at_unix_ms, now);
  const activity = op.last_activity_unix_ms == null ? "" : new Date(op.last_activity_unix_ms).toLocaleTimeString();
  const speed = formatSpeed(op.speed_bytes_per_sec);
  const eta = formatEta(op.eta_seconds);
  const scope = op.progress_scope === "current_file" ? t("opFile") : t("opOverall");
  const metrics = [
    elapsed && `${t("opElapsed")} ${elapsed}`,
    activity && `${t("opActivity")} ${activity}`,
    op.downloaded_bytes != null && formatBytes(op.downloaded_bytes),
    op.total_bytes != null && `/ ${formatBytes(op.total_bytes)}`,
    speed,
    eta && `${t("opEta")} ${eta}`,
  ].filter(Boolean);

  return (
    <VStack gap={1} style={{ overflowWrap: "anywhere" }}>
      <HStack gap={2} wrap="wrap" vAlign="center">
        <Text type="label">
          {name && name + " · "}{t(op.kind)} · {t(stopping ? "opCancelling" : "opRunning")}
          {op.step_index != null && op.step_total != null && ` · ${op.step_index}/${op.step_total}`}
        </Text>
        {(op.cancellable || stopping) && (op.kind === "preview" || op.engine_id) && (
          <Button size="sm" variant="secondary" isDisabled={stopping}
            label={t(stopping ? "opCancelling" : "cancel")} onClick={cancel} />
        )}
      </HStack>
      <Text>{[op.phase, op.message].filter(Boolean).join(" · ") || t("opWaiting")}</Text>
      {op.progress_scope !== "indeterminate" && op.percent != null && Number.isFinite(op.percent) ? (
        <ProgressBar label={scope} value={Math.max(0, Math.min(100, op.percent))} hasValueLabel />
      ) : op.progress_scope === "current_file" && <Text type="supporting">{scope}</Text>}
      {metrics.length > 0 && <Text type="supporting">{metrics.join(" · ")}</Text>}
      {op.current_item && <Text type="supporting">{op.current_item}</Text>}
      {op.target_path && <Text type="supporting">{t("opTarget")} · {op.target_path}</Text>}
      {(op.cancellable || stopping) && <Text type="supporting">{t("opReuse")}</Text>}
    </VStack>
  );
}

export function estimatedWeights(engine: EngineCatalogItem) {
  return engine.estimated_weights_gb ??
    (engine.id === "mosaic-kukkiri-kiyo-ltx-v12" ? (engine.compute_backend === "apple_mps" ? 16.5 : 17) : null);
}

export function InstallEstimates({ engine }: { engine: EngineCatalogItem }) {
  const t = useTranslation();
  const hint = macExperimentHint(engine) ?? (engine.id === "mosaic-kukkiri-kiyo-ltx-v12" ? "opLtx" : null);
  const runtime = formatEstimatedGb(engine.estimated_runtime_gb, t("opEstimate"));
  const weights = formatEstimatedGb(estimatedWeights(engine), t("opEstimate"));
  return (
    <VStack gap={1}>
      <Text>{t("runtime")} · {runtime || t("weightsUnknown")}</Text>
      {engine.weights_ready && engine.weights_bytes > 0
        ? <Text>{t("weights")} · {formatBytes(engine.weights_bytes)} · {t("ready")}</Text>
        : weights && <Text>{t("opFirstRun").replace("{size}", weights)}</Text>}
      {hint && <Text type="supporting">{t(hint)}</Text>}
    </VStack>
  );
}

export function PreviewDownloadDialog({ engines, onClose, onConfirm }: {
  engines: EngineCatalogItem[];
  onClose: () => void;
  onConfirm: () => void;
}) {
  const t = useTranslation();
  return (
    <Dialog isOpen={engines.length > 0} onOpenChange={open => { if (!open) onClose(); }} purpose="form" padding={4}>
      <VStack gap={3}>
        <DialogHeader title={t("preview")} onOpenChange={open => { if (!open) onClose(); }} />
        <Text>{t("opPreviewWarning")}</Text>
        {engines.map(engine => (
          <Text key={engine.id}>{engine.display_name} · {formatEstimatedGb(estimatedWeights(engine), t("opEstimate"))}</Text>
        ))}
        <HStack gap={2} hAlign="end">
          <Button label={t("cancel")} variant="secondary" onClick={onClose} />
          <Button label={t("opContinue")} onClick={onConfirm} />
        </HStack>
      </VStack>
    </Dialog>
  );
}
