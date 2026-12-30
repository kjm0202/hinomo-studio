import { RecoveryGuidance, usePortableUpdate } from "./components/PortableUpdate";
import { isActiveOperation, mergeOperationEvent, reconcileActiveOperations, type OperationMap } from "./lib/operationState";
import { useCallback, useEffect, useRef, useState } from "react";
import { AppShell } from "@astryxdesign/core/AppShell";
import { Button } from "@astryxdesign/core/Button";
import { Banner } from "@astryxdesign/core/Banner";
import { Text } from "@astryxdesign/core/Text";
import { VStack } from "@astryxdesign/core/Layout";
import { formatFfmpegProgress, translate, type MessageKey } from "./lib/i18n";
import { LanguageContext } from "./lib/language";
import { readPreferences, updatePreferences } from "./lib/preferences";
import { createEngineCatalog, settingsDestination, type SettingsDestination, type SettingsTarget } from "./lib/engineSettings";
import { createPowerCountdown } from "./lib/powerCountdown";
import { isMacBackend } from "./lib/platform";
import { cancelPowerAction, onPowerCountdown, schedulePowerAction } from "./lib/tauriBridge";
import type { PowerCountdownEvent } from "./lib/types";
import { Icon } from "@astryxdesign/core/Icon";
import { HStack } from "@astryxdesign/core/Layout";
import { TopNav, TopNavHeading, TopNavItem } from "@astryxdesign/core/TopNav";
import {
  Cog6ToothIcon,
  FilmIcon,
  ShieldCheckIcon,
  WrenchScrewdriverIcon,
} from "@heroicons/react/24/outline";
import { applyJobProgressEvent, mergeJobSummary } from "./lib/jobState";
import {
  checkAppUpdate,
  confirmPortableHealth,
  dismissAppUpdate,
  getFfmpegStatus,
  installFfmpeg,
  isTauriRuntime,
  listEngines,
  saveEnginePaths,
  listJobs,
  listTermDictionaries,
  listTranslationProfiles,
  subscribeFfmpegInstallProgress,
  subscribeInstallProgress,
  listenPreviewProgress,
  listActiveOperations,
  installEngine,
  subscribeJobProgress,
  syncPrivateMode,
} from "./lib/tauriBridge";
import type {
  AppUpdate,
  EngineCatalogItem,
  OperationSnapshot,
  FfmpegInstallProgressEvent,
  FfmpegStatus,
  JobSummary,
  TermDictionary,
  TranslationProfileView,
} from "./lib/types";
import { appUpdateResult, checkPortableStartup, sessionDismissal, type AppUpdateState, type PortableStartup } from "./lib/appUpdate";
import { AppUpdateBanner } from "./components/AppUpdateBanner";
import EngineSettingsPage from "./pages/EngineSettingsPage";
import HelpPage from "./pages/HelpPage";
import WorkbenchPage from "./pages/WorkbenchPage";

type AppRoute = "workbench" | "engines" | "help";

export default function App() {
  const [startup, setStartup] = useState<PortableStartup>("checking");
  const confirmation = useRef<Promise<PortableStartup> | null>(null);
  useEffect(() => {
    confirmation.current ??= checkPortableStartup(confirmPortableHealth);
    void confirmation.current.then(setStartup);
  }, []);
  return startup === "checking" ? null : <AppView startup={startup} />;
}

function AppView({ startup }: { startup: PortableStartup }) {
  const [language, setLanguage] = useState(() => readPreferences().language);
  const [countdown, setCountdown] = useState<PowerCountdownEvent | null>(null);
  const [powerEventsReady, setPowerEventsReady] = useState(false);
  const [power] = useState(() => createPowerCountdown(schedulePowerAction, cancelPowerAction, setCountdown));
  const [cancelError, setCancelError] = useState("");
  const [languageError, setLanguageError] = useState(false);
  const t = (key: MessageKey) => translate(language, key);

  useEffect(() => {
    document.documentElement.lang = language;
  }, [language]);

  useEffect(() => {
    if (startup !== "ready") return;
    let active = true;
    const subscription = onPowerCountdown((event) => {
      if (!active) return;
      setCancelError(event.message ?? "");
      power.receive(event);
    }).then((unlisten) => {
      if (active) setPowerEventsReady(true);
      return unlisten;
    }).catch((error) => {
      if (active) {
        setPowerEventsReady(false);
        setCancelError(String(error));
      }
      return () => {};
    });
    return () => {
      active = false;
      void subscription.then((unlisten) => unlisten());
    };
  }, [power, startup]);

  const cancelCountdown = async () => {
    try {
      await power.cancel();
      setCancelError("");
    } catch (error) {
      setCancelError(String(error));
    }
  };

  const [route, setRoute] = useState<AppRoute>("workbench");
  const [settings, setSettings] = useState<SettingsDestination>({ category: "all" });
  const openEngineSettings = (target?: SettingsTarget) => {
    setSettings(previous => settingsDestination(previous.category, target));
    setRoute("engines");
  };
  const [engines, setEngines] = useState<EngineCatalogItem[]>([]);
  const [enginesLoaded, setEnginesLoaded] = useState(false);
  const [engineLoadFailed, setEngineLoadFailed] = useState(false);
  const [ffmpegStatus, setFfmpegStatus] = useState<FfmpegStatus | null>(null);
  const mac = isMacBackend(engines, ffmpegStatus);
  const [ffmpegProgress, setFfmpegProgress] =
    useState<FfmpegInstallProgressEvent | null>(null);
  const [isInstallingFfmpeg, setIsInstallingFfmpeg] = useState(false);
  const [ffmpegError, setFfmpegError] = useState("");
  const [jobs, setJobs] = useState<JobSummary[]>([]);
  const hasActiveJob = jobs.some(job => job.state === "running" || job.state === "queued");
  const [translationProfiles, setTranslationProfiles] = useState<TranslationProfileView[]>([]);
  const [termDictionaries, setTermDictionaries] = useState<TermDictionary[]>([]);
  const [privateMode, setPrivateMode] = useState(false);
  const [appUpdate, setAppUpdate] = useState<AppUpdateState | null>(null);
  const [appChecking, setAppChecking] = useState(false);
  const initialCheck = useRef<Promise<AppUpdate> | null>(null);
  const appRequest = useRef(0);
  const sessionDismissedTag = useRef("");

  useEffect(() => {
    if (startup !== "ready" || privateMode || mac || !enginesLoaded || initialCheck.current) return;
    const request = ++appRequest.current;
    setAppChecking(true);
    initialCheck.current = checkAppUpdate(privateMode, false);
    void initialCheck.current.then(result => {
      if (request === appRequest.current) setAppUpdate(result);
    }).catch(() => {
      if (request === appRequest.current) setAppUpdate(null);
    }).finally(() => {
      if (request === appRequest.current) setAppChecking(false);
    });
  }, [enginesLoaded, mac, privateMode, startup]);

  const onCheckAppUpdate = async () => {
    const request = ++appRequest.current;
    setAppChecking(true);
    try {
      const result = await checkAppUpdate(privateMode, true);
      if (request === appRequest.current) {
        setAppUpdate(appUpdateResult(result, privateMode, sessionDismissedTag.current));
      }
    } catch {
      if (request === appRequest.current) {
        setAppUpdate(previous => previous && { ...previous, status: "unavailable" });
      }
    } finally {
      if (request === appRequest.current) setAppChecking(false);
    }
  };

  const onDismissAppUpdate = async (latestTag: string) => {
    const local = sessionDismissal(appUpdate, privateMode);
    if (local) {
      sessionDismissedTag.current = latestTag;
      setAppUpdate(local);
      return;
    }
    const request = ++appRequest.current;
    setAppChecking(true);
    try {
      const result = await dismissAppUpdate(latestTag);
      if (request === appRequest.current) setAppUpdate(result);
    } finally {
      if (request === appRequest.current) setAppChecking(false);
    }
  };
  const [operationMap, setOperationMap] = useState<OperationMap>(new Map());
  const [pendingInstalls, setPendingInstalls] = useState<Record<string, OperationSnapshot>>({});
  const [cancelling, setCancelling] = useState<ReadonlySet<string>>(new Set());
  const onCancelling = (id: string, pending: boolean) => {
    setCancelling(previous => {
      const next = new Set(previous);
      if (pending) next.add(id);
      else next.delete(id);
      return next;
    });
  };
  const operations = Array.from(operationMap.values()).filter(isActiveOperation);
  for (const pending of Object.values(pendingInstalls)) {
    if (!operations.some(op => op.engine_id === pending.engine_id && op.kind === "install")) {
      operations.push(pending);
    }
  }
  const portable = usePortableUpdate(appUpdate, privateMode, appChecking,
    hasActiveJob || operations.length > 0 || isInstallingFfmpeg || countdown !== null, startup);
  const operationProps = { operations, cancelling, onCancelling };

  const clearPendingInstall = (engineId: string) => {
    setPendingInstalls(previous => {
      if (!previous[engineId]) return previous;
      const next = { ...previous };
      delete next[engineId];
      return next;
    });
  };
  const startInstall = async (engineId: string) => {
    const pending: OperationSnapshot = {
      operation_id: `pending:${engineId}`, revision: 0, kind: "install", engine_id: engineId,
      state: "running", phase: "", message: "", started_at_unix_ms: Date.now(),
    };
    setPendingInstalls(previous => ({ ...previous, [engineId]: pending }));
    try {
      await installEngine(engineId, true);
    } finally {
      clearPendingInstall(engineId);
    }
  };
  const [activityLog, setActivityLog] = useState<string[]>([]);

  const appendActivity = useCallback((message: string) => {
    const timestamp = new Date().toLocaleTimeString();
    setActivityLog((prev) => [`[${timestamp}] ${message}`, ...prev].slice(0, 60));
  }, []);

  const changePrivateMode = useCallback((enabled: boolean) => {
    if (portable.running) return;
    void syncPrivateMode(enabled).catch(error => appendActivity(String(error)));
    appRequest.current++;
    setAppChecking(false);
    setPrivateMode(enabled);
  }, [appendActivity, portable.running]);

  const [pathLocks, setPathLocks] = useState<ReadonlySet<string>>(new Set());
  const [{ refresh: refreshEngines, changePaths }] = useState(() =>
    createEngineCatalog(listEngines, saveEnginePaths, items => {
      setEngines(items);
      setEngineLoadFailed(false);
      setEnginesLoaded(true);
    }, setPathLocks)
  );

  const refreshFfmpeg = useCallback(async () => {
    try {
      const status = await getFfmpegStatus();
      setFfmpegStatus(status);
      if (status.available) setFfmpegError("");
    } catch (error) {
      setFfmpegError(String(error));
    }
  }, []);

  const handleInstallFfmpeg = useCallback(async () => {
    if (isInstallingFfmpeg) return;
    setIsInstallingFfmpeg(true);
    setFfmpegError("");
    setFfmpegProgress({
      phase: "downloading",
      message: translate(language, "ffmpegInstalling"),
      percent: 0,
    });
    try {
      const status = await installFfmpeg();
      setFfmpegStatus(status);
      setFfmpegProgress(null);
      appendActivity(translate(language, "ffmpegInstalledToast"));
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      setFfmpegError(message);
      appendActivity(`${translate(language, "ffmpegInstallFailed")} · ${message}`);
    } finally {
      setIsInstallingFfmpeg(false);
    }
  }, [appendActivity, isInstallingFfmpeg, language]);

  const jobRequest = useRef(0);
  const refreshJobs = useCallback(async () => {
    const request = ++jobRequest.current;
    const items = await listJobs();
    if (request === jobRequest.current) setJobs(items);
  }, []);

  const refreshProfiles = useCallback(async () => {
    const items = await listTranslationProfiles();
    setTranslationProfiles(items);
  }, []);

  const refreshDictionaries = useCallback(async () => {
    const items = await listTermDictionaries();
    setTermDictionaries(items);
  }, []);

  useEffect(() => {
    if (portable.recovery) return;
    void refreshEngines().catch(error => {
      setEngineLoadFailed(true);
      appendActivity(String(error));
    });
    void refreshFfmpeg();
    void refreshJobs();
    void refreshProfiles();
    void refreshDictionaries();
  }, [portable.recovery, refreshEngines, refreshFfmpeg, refreshJobs, refreshProfiles, refreshDictionaries, appendActivity]);

  useEffect(() => {
    if (portable.recovery) return;
    let active = true;
    const unlistenOperations: (() => void)[] = [];
    let unlistenJob: (() => void) | undefined;
    let unlistenFfmpeg: (() => void) | undefined;

    void subscribeFfmpegInstallProgress((event) => {
      if (!active) return;
      setFfmpegProgress(event);
    }).then((unlisten) => {
      if (active) {
        unlistenFfmpeg = unlisten;
      } else {
        unlisten();
      }
    });

    const receive = (event: OperationSnapshot) => {
      if (!active) return;
      setOperationMap(previous => mergeOperationEvent(previous, event));
      if (!isActiveOperation(event)) {
        onCancelling(event.operation_id, false);
        void refreshEngines().catch(error => appendActivity(String(error)));
      }
    };
    const register = (subscription: Promise<() => void>) => subscription.then(unlisten => {
      if (active) unlistenOperations.push(unlisten);
      else unlisten();
    }).catch(error => appendActivity(String(error)));

    void Promise.all([
      register(subscribeInstallProgress(event => {
        if (!active) return;
        appendActivity(`Engine ${event.engine_id} [${event.phase}]: ${event.message}`);
        if (event.operation_id && event.revision != null) {
          clearPendingInstall(event.engine_id);
          receive({ ...event, operation_id: event.operation_id, revision: event.revision,
            kind: event.kind ?? "install", state: event.state ?? "running" });
        } else {
          setPendingInstalls(previous => {
            const pending = previous[event.engine_id];
            if (!pending) return previous;
            return { ...previous, [event.engine_id]: { ...pending, phase: event.phase, message: event.message } };
          });
        }
      })),
      register(listenPreviewProgress(event => receive({ ...event, kind: "preview" }))),
    ]).then(async () => {
      if (!active) return;
      const snapshots = await listActiveOperations();
      if (active) setOperationMap(previous => reconcileActiveOperations(previous, snapshots));
    }).catch(error => appendActivity(String(error)));

    void subscribeJobProgress((event) => {
      if (!active) return;
      setJobs((prev) => applyJobProgressEvent(prev, event));
      if (event.state !== "running") {
        appendActivity(`Job ${event.job_id} finished with state: ${event.state}`);
      }
    }).then((unlisten) => {
      if (active) {
        unlistenJob = unlisten;
      } else {
        unlisten();
      }
    });

    return () => {
      active = false;
      unlistenOperations.forEach(unlisten => unlisten());
      unlistenJob?.();
      unlistenFfmpeg?.();
    };
  }, [portable.recovery, appendActivity, refreshEngines]);

  const handleJobSubmitted = useCallback(
    (summary: JobSummary) => {
      setJobs((prev) => mergeJobSummary(prev, summary));
      appendActivity(
        summary.private_mode
          ? `Submitted Job ${summary.id} (Private Mode)`
          : `Submitted Job ${summary.id}`,
      );
    },
    [appendActivity],
  );

  const handleJobResumed = useCallback(
    (summary: JobSummary) => {
      setJobs((prev) => mergeJobSummary(prev, summary));
      appendActivity(`Resumed Job ${summary.id} from saved Checkpoint`);
    },
    [appendActivity],
  );

  return (
    <LanguageContext.Provider value={t}>
      <AppShell
        height="fill"
        contentPadding={0}
        topNav={
          <TopNav
            heading={
              <TopNavHeading
                logo={<Icon icon={FilmIcon} size="md" />}
                heading="Hinomo Studio"
                subheading={t("offline")}
              />
            }
            startContent={
              <>
                <TopNavItem
                  label={t("workbench")}
                  icon={<Icon icon={WrenchScrewdriverIcon} size="sm" />}
                  isSelected={route === "workbench"}
                  onClick={() => setRoute("workbench")}
                />
                <TopNavItem
                  label={t("engines")}
                  icon={<Icon icon={Cog6ToothIcon} size="sm" />}
                  isSelected={route === "engines"}
                  onClick={() => openEngineSettings()}
                />
                <TopNavItem
                  label={t("help")}
                  isSelected={route === "help"}
                  onClick={() => setRoute("help")}
                />
              </>
            }
            endContent={
              <HStack gap={2} vAlign="center">
                {privateMode && (
                  <HStack gap={1} vAlign="center">
                    <Icon icon={ShieldCheckIcon} size="sm" />
                    <Text>{t("private")}</Text>
                  </HStack>
                )}
                {!isTauriRuntime() && (
                  <Text type="supporting" color="secondary">
                    {t("browser")}
                  </Text>
                )}
                {(["en", "ko", "zh-CN"] as const).map((value, index) => (
                  <Button
                    key={value}
                    size="sm"
                    variant={language === value ? "secondary" : "ghost"}
                    label={["EN", "한국어", "中文"][index]}
                    onClick={() => {
                      setLanguage(value);
                      try {
                        updatePreferences({ language: value });
                        setLanguageError(false);
                      } catch {
                        setLanguageError(true);
                      }
                    }}
                  />
                ))}
              </HStack>
            }
          />
        }
      >
        <VStack height="100%" gap={0}>
          {!mac && <AppUpdateBanner onDismiss={onDismissAppUpdate} portable={portable} busy={appChecking || portable.running} />}
          {!portable.recovery && route !== "engines" && ffmpegStatus && !ffmpegStatus.available && (
            <Banner
              status="warning"
              title={t("ffmpegMissingTitle")}
              description={
                ffmpegError
                  ? ffmpegError
                  : isInstallingFfmpeg && ffmpegProgress
                    ? formatFfmpegProgress(t, ffmpegProgress)
                    : t(
                        ffmpegStatus.auto_install_supported
                          ? "ffmpegMissingDesc"
                          : mac ? "macFfmpeg" : "ffmpegManualDesc"
                      )
              }
              endContent={
                <HStack gap={2} vAlign="center">
                  {ffmpegStatus.auto_install_supported && (
                    <Button
                      label={
                        isInstallingFfmpeg
                          ? t("ffmpegInstalling")
                          : t("ffmpegInstallBtn")
                      }
                      variant="primary"
                      size="sm"
                      isLoading={isInstallingFfmpeg}
                      onClick={() => void handleInstallFfmpeg()}
                    />
                  )}
                  <Button
                    label={t("ffmpegCheckBtn")}
                    variant="secondary"
                    size="sm"
                    isDisabled={isInstallingFfmpeg}
                    onClick={() => void refreshFfmpeg()}
                  />
                </HStack>
              }
            />
          )}
          {cancelError && !countdown && (
            <Banner status="warning" title={t("unsupported")} description={cancelError} />
          )}
          {languageError && <Banner status="warning" title={t("storageError")} />}
          {countdown && (
            <Banner
              status="warning"
              title={t(countdown.action) + " · " + countdown.remaining_seconds + " " + t("seconds")}
              description={cancelError || countdown.message || undefined}
              endContent={<Button label={t("cancel")} onClick={cancelCountdown} />}
            />
          )}
          {portable.recovery && route === "workbench" && <RecoveryGuidance title={t("workbench")} />}
          {!portable.recovery && <VStack
            height="100%"
            style={{ minHeight: 0, display: route === "workbench" ? undefined : "none" }}
          >
            <WorkbenchPage
              mac={mac}
              ffmpegStatus={ffmpegStatus}
              {...operationProps}
              isVisible={route === "workbench"}
              engines={engines}
              enginesLoaded={enginesLoaded}
              engineLoadFailed={engineLoadFailed}
              jobs={jobs}
              translationProfiles={translationProfiles}
              termDictionaries={termDictionaries}
              privateMode={privateMode}
              powerEventsReady={powerEventsReady && !mac}
              onSchedulePower={power.schedule}
              activityLog={activityLog}
              onPrivateModeChange={changePrivateMode}
              onJobSubmitted={handleJobSubmitted}
              onJobResumed={handleJobResumed}
              onRefreshJobs={refreshJobs}
              onOpenEngineSettings={openEngineSettings}
              onAppendActivity={appendActivity}
            />
          </VStack>}
          {route === "help" && <HelpPage mac={mac} />}
          {route === "engines" && (
            <EngineSettingsPage
              hasActiveJob={hasActiveJob}
              activeCategory={settings.category}
              setActiveCategory={category => setSettings({ category })}
              initialEngineId={settings.engineId}
              privateMode={privateMode}
              appUpdate={portable.release}
              appChecking={appChecking}
              portable={portable}
              onCheckAppUpdate={onCheckAppUpdate}
              onAutoCheckChange={enabled => setAppUpdate(previous =>
                previous && { ...previous, auto_check_updates: enabled }
              )}
              engines={engines}
              ffmpegStatus={ffmpegStatus}
              ffmpegProgress={ffmpegProgress}
              isInstallingFfmpeg={isInstallingFfmpeg}
              ffmpegError={ffmpegError}
              onInstallFfmpeg={handleInstallFfmpeg}
              onRefreshFfmpeg={refreshFfmpeg}
              translationProfiles={translationProfiles}
              termDictionaries={termDictionaries}
              {...operationProps}
              onInstall={startInstall}
              onRefreshEngines={refreshEngines}
              pathLocks={pathLocks}
              onChangePaths={changePaths}
              onRefreshProfiles={refreshProfiles}
              onRefreshDictionaries={refreshDictionaries}
              onAppendActivity={appendActivity}
            />
          )}
        </VStack>
      </AppShell>
    </LanguageContext.Provider>
  );
}
