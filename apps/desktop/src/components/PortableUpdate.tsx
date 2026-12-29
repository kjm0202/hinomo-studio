import { useEffect, useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { VStack } from "@astryxdesign/core/Layout";
import { Heading, Text } from "@astryxdesign/core/Text";
import { useToast } from "@astryxdesign/core/Toast";
import { portableAction, portableFailure, portableView, showRecoveryNotice, type PortableAttempt, type PortableStartup } from "../lib/appUpdate";
import { useTranslation } from "../lib/language";
import { applyPortableUpdate, openAppRelease, portableStatus } from "../lib/tauriBridge";
import type { AppUpdateState } from "../lib/appUpdate";
import type { PortableStatus } from "../lib/types";

export function usePortableUpdate(
  update: AppUpdateState | null,
  privateMode: boolean,
  checking: boolean,
  busy: boolean,
  startup: PortableStartup,
) {
  const tag = update?.latest_tag ?? "";
  const [result, setResult] = useState<{ tag: string; status: PortableStatus } | null>(null);
  const [attempt, setAttempt] = useState<PortableAttempt | null>(null);
  const [blocked, setBlocked] = useState("");
  const recovery = showRecoveryNotice(startup, attempt?.status ?? result?.status);
  const restricted = privateMode || !!update?.sessionOnly;
  useEffect(() => {
    if (recovery || !tag || attempt || checking || blocked === tag || restricted || busy) return;
    let active = true;
    setResult(null);
    void portableStatus(tag).then(() => {
      if (active) setResult({ tag, status: "ready" });
    }).catch(error => {
      if (active) setResult({ tag, status: portableFailure(error) });
    });
    return () => { active = false; };
  }, [update, tag, restricted, checking, busy, attempt, blocked, recovery]);

  const status: PortableStatus | null = recovery ? "recovery" : blocked === tag && tag ? "security"
    : restricted ? "private" : result?.tag === tag ? result.status : null;
  const view = portableView(update, attempt, status, checking, busy);

  const apply = async () => {
    if (!update || !tag || attempt || view.disabled || view.status !== "ready") return;
    setAttempt({ update, status: "downloading", running: true });
    try {
      await applyPortableUpdate(tag, progress => {
        setAttempt(previous => previous?.running ? { ...previous, status: progress } : previous);
      });
    } catch (error) {
      const failure = portableFailure(error);
      if (failure === "security") setBlocked(tag);
      setAttempt({ update, status: failure, running: false });
    }
  };
  const acknowledge = () => {
    if (view.awaitingConfirmation) {
      setResult(null);
      setAttempt(null);
    }
  };
  return { ...view, tag: view.release?.latest_tag ?? "", apply, acknowledge, recovery };
}

export type PortableControl = ReturnType<typeof usePortableUpdate>;

export function PortableUpdate({ control }: { control: PortableControl }) {
  const t = useTranslation();
  const toast = useToast();
  const { tag, status, apply } = control;
  const action = portableAction(status);
  return (
    <>
      {status && status !== "ready" && status !== "manual" &&
        <Text type="supporting">{t(`portable_${status}`)}</Text>}
      {action === "apply" && <Button size="sm" label={t("updateNow")} isDisabled={control.disabled} onClick={apply} />}
      {action === "release" && <Button size="sm" variant="secondary" label={t("openDownload")} isDisabled={control.disabled}
        onClick={() => void openAppRelease(tag).catch(error => toast({ body: String(error) }))} />}
      {control.awaitingConfirmation && <Button size="sm" variant="ghost" label={t("acknowledgeUpdate")} onClick={control.acknowledge} />}
    </>
  );
}

export function RecoveryGuidance({ title }: { title: string }) {
  const t = useTranslation();
  return (
    <VStack gap={2} style={{ padding: "var(--spacing-4)" }}>
      <Heading level={2} accessibilityLevel={1}>{title}</Heading>
      <Text>{t("recoverySteps")}</Text>
    </VStack>
  );
}
