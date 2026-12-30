import { PortableUpdate, RecoveryGuidance, type PortableControl } from "../components/PortableUpdate";
import { exportCodecs, isMacBackend, isMacDiffu, macExperimentHint, macMemoryWarning, needsMacH264 } from "../lib/platform";
import { appVersionLabel, currentAppVersionLabel } from "../lib/appUpdate";
import { formatFfmpegProgress } from "../lib/i18n";
import { HelpHint } from "../components/HelpHint";
import { stageNames, useTranslation } from "../lib/language";
import { type CategoryKey, engineInstallToast, installationCounts, sourceGroup, sourcePresentation, withEngineFolder } from "../lib/engineSettings";
import { useMemo, useEffect, useState, type CSSProperties } from "react";
import { Badge } from "@astryxdesign/core/Badge";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { CheckboxInput } from "@astryxdesign/core/CheckboxInput";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { Divider } from "@astryxdesign/core/Divider";
import { useMediaQuery } from "@astryxdesign/core/hooks";
import { Icon } from "@astryxdesign/core/Icon";
import {
  HStack,
  Layout,
  LayoutContent,
  LayoutPanel,
  StackItem,
  VStack,
} from "@astryxdesign/core/Layout";
import { List, ListItem } from "@astryxdesign/core/List";
import { InstallEstimates, OperationProgress } from "../components/OperationProgress";
import { EngineStorageActions } from "../components/EngineStorageActions";
import { Switch } from "@astryxdesign/core/Switch";
import { Heading, Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import { useToast } from "@astryxdesign/core/Toast";
import { Toolbar } from "@astryxdesign/core/Toolbar";
import { rtlStyles } from "@astryxdesign/core/utils";
import {
  ArrowDownTrayIcon,
  ArrowLeftIcon,
  ArrowPathIcon,
  ArrowsPointingOutIcon,
  BookOpenIcon,
  ChevronRightIcon,
  CpuChipIcon,
  FolderOpenIcon,
  KeyIcon,
  LanguageIcon,
  MicrophoneIcon,
  PencilSquareIcon,
  PlusIcon,
  SparklesIcon,
  Squares2X2Icon,
  TrashIcon,
} from "@heroicons/react/24/outline";
import {
  deleteTermDictionary,
  deleteTranslationProfile,
  formatBytes,
  checkEngineUpdates,
  dismissEngineUpdate,
  openEngineChanges,
  setAutoCheckUpdates,
  isTauriRuntime,
  pickDirectory,
  registerByobEngine,
  saveTermDictionary,
  saveTranslationProfile,
  uninstallEngine,
} from "../lib/tauriBridge";
import type {
  EngineCatalogItem,
  EnginePaths,
  AppUpdate,
  UpdateReport,
  OperationSnapshot,
  FfmpegInstallProgressEvent,
  FfmpegStatus,
  Stage,
  TermDictionary,
  TermEntry,
  TranslationProfileView,
} from "../lib/types";

const fillViewport: CSSProperties = {
  minHeight: "100%",
};
const installForm: CSSProperties = {
  maxHeight: "calc(75vh - var(--spacing-4) * 2 - var(--spacing-1))",
  minHeight: 0,
};
const installBody: CSSProperties = {
  flex: "1 1 auto",
  minHeight: 0,
  maxHeight: "100%",
  overflowY: "auto",
};
const rowPadding: CSSProperties = {
  paddingBlock: "var(--spacing-4)",
};
const sideNavPadding: CSSProperties = {
  paddingBlock: "var(--spacing-4)",
  paddingInline: "var(--spacing-3)",
};
const sideNavHeading: CSSProperties = {
  marginInline: "var(--spacing-4)",
};

const CATEGORY_ITEMS: { key: "all" | Stage; icon: typeof CpuChipIcon }[] = [
  { key: "all", icon: Squares2X2Icon },
  { key: "watermark_removal", icon: SparklesIcon },
  { key: "mosaic_restoration", icon: CpuChipIcon },
  { key: "upscaling", icon: ArrowsPointingOutIcon },
  { key: "speech_recognition", icon: MicrophoneIcon },
];

interface EngineSettingsPageProps {
  hasActiveJob: boolean;
  activeCategory: CategoryKey;
  setActiveCategory: (category: CategoryKey) => void;
  initialEngineId?: string;
  privateMode: boolean;
  appUpdate: AppUpdate | null;
  appChecking: boolean;
  portable: PortableControl;
  onCheckAppUpdate: () => Promise<void>;
  onAutoCheckChange: (enabled: boolean) => void;
  engines: EngineCatalogItem[];
  ffmpegStatus?: FfmpegStatus | null;
  ffmpegProgress?: FfmpegInstallProgressEvent | null;
  isInstallingFfmpeg?: boolean;
  ffmpegError?: string;
  onInstallFfmpeg?: () => Promise<void>;
  onRefreshFfmpeg?: () => Promise<void>;
  translationProfiles: TranslationProfileView[];
  termDictionaries: TermDictionary[];
  operations: OperationSnapshot[];
  cancelling: ReadonlySet<string>;
  onCancelling: (id: string, pending: boolean) => void;
  onInstall: (engineId: string) => Promise<void>;
  onRefreshEngines: () => Promise<void>;
  pathLocks: ReadonlySet<string>;
  onChangePaths: (id: string, paths: EnginePaths) => Promise<void>;
  onRefreshProfiles: () => Promise<void>;
  onRefreshDictionaries: () => Promise<void>;
  onAppendActivity: (message: string) => void;
}

function EngineFolders({ engine, busy, changePaths }: {
  engine: EngineCatalogItem;
  busy: boolean;
  changePaths: EngineSettingsPageProps["onChangePaths"];
}) {
  const t = useTranslation();
  const showToast = useToast();
  const paths = engine.paths;
  if (!paths) return null;
  const source = sourcePresentation(paths.source_origin);
  const modelOnly = isMacDiffu(engine);
  const choose = async (field: keyof EnginePaths, title?: string) => {
    if (busy || (modelOnly && field !== "custom_model_dir")) return;
    try {
      const selected = title ? await pickDirectory(title) : null;
      if (title && !selected) return;
      await changePaths(engine.id, modelOnly
        ? { custom_root: null, external_source_dir: null, custom_model_dir: selected }
        : withEngineFolder(paths.settings, field, selected));
    } catch (error) {
      showToast({ body: String(error), uniqueID: "engine-path-error" });
    }
  };

  return (
    <VStack gap={2} style={{ overflowWrap: "anywhere" }}>
      {paths.default_source_dir && (
        <>
          <VStack gap={1}>
            <Text type="label">{t("sourcePath")} · {t(source.label)}{paths.env_override && " · " + paths.env_override}</Text>
            <Text type="supporting">{paths.source_dir}</Text>
            {paths.source_origin !== "managed" && (
              <Text type="supporting" color="secondary">{t("recommendedPath")} · {paths.default_source_dir}</Text>
            )}
            {source.unverified ? (
              <Banner status="warning" title={t("unverifiedSource")}
                description={source.locked ? t("sourceWarning") + " " + t("envHelp") : t("sourceWarning")} />
            ) : engine.id.startsWith("upscale-seedvr2-") && (
              <Text type="supporting" color="secondary">{t("sourceInfo")}</Text>
            )}
          </VStack>
          {!source.locked && !modelOnly && (
            <HStack gap={2} wrap="wrap">
              <Button size="sm" variant="secondary" label={t("manageRoot")} isDisabled={busy}
                onClick={() => void choose("custom_root", t("manageRoot"))} />
              <Button size="sm" variant="secondary" label={t("linkSource")} isDisabled={busy}
                onClick={() => void choose("external_source_dir", t("linkSource"))} />
              {paths.source_origin !== "managed" && (
                <Button size="sm" variant="ghost" label={t("restoreDefault")} isDisabled={busy}
                  onClick={() => void choose("custom_root")} />
              )}
            </HStack>
          )}
        </>
      )}
      <VStack gap={1}>
        <Text type="label">{t("modelFolder")} · {t(paths.settings.custom_model_dir ? "customModel" : "recommendedPath")}</Text>
        <Text type="supporting">{paths.model_dir}</Text>
        {paths.settings.custom_model_dir && (
          <Text type="supporting" color="secondary">{t("recommendedPath")} · {paths.default_model_dir}</Text>
        )}
      </VStack>
      <HStack gap={2} wrap="wrap">
        <Button size="sm" variant="secondary" label={t("chooseModel")} isDisabled={busy}
          onClick={() => void choose("custom_model_dir", t("chooseModel"))} />
        {paths.settings.custom_model_dir && (
          <Button size="sm" variant="ghost" label={t("restoreDefault")} isDisabled={busy}
            onClick={() => void choose("custom_model_dir")} />
        )}
      </HStack>
      {paths.error && <Banner status="warning" title={t("reconnect")} description={paths.error} />}
    </VStack>
  );
}

export default function EngineSettingsPage(props: EngineSettingsPageProps) {
  const t = useTranslation();
  if (props.portable.recovery) {
    return <RecoveryGuidance title={t("engines")} />;
  }
  return <EngineSettingsContent {...props} />;
}

function EngineSettingsContent({
  hasActiveJob,
  activeCategory,
  setActiveCategory,
  initialEngineId,
  privateMode,
  appUpdate,
  appChecking,
  portable,
  onCheckAppUpdate,
  onAutoCheckChange,
  engines,
  ffmpegStatus = null,
  ffmpegProgress = null,
  isInstallingFfmpeg = false,
  ffmpegError = "",
  onInstallFfmpeg,
  onRefreshFfmpeg,
  translationProfiles,
  termDictionaries,
  operations,
  cancelling,
  onCancelling,
  onInstall,
  onRefreshEngines,
  pathLocks,
  onChangePaths,
  onRefreshProfiles,
  onRefreshDictionaries,
  onAppendActivity,
}: EngineSettingsPageProps) {
  const showToast = useToast();
  const isNarrow = useMediaQuery("(max-width: 48rem)");
  const [mobileView, setMobileView] = useState<"nav" | "detail">(activeCategory === "all" ? "nav" : "detail");
  const initialEngine = engines.find(engine =>
    engine.id === initialEngineId && !engine.installed && !pathLocks.has(sourceGroup(engine.id)) &&
    !operations.some(op => op.engine_id === engine.id)
  );
  const hasActiveOperation = operations.length > 0;
  const [busyEngineIds, setBusyEngineIds] = useState<Record<string, boolean>>(
    {}
  );

  const setEngineBusy = (engineId: string, busy: boolean) => {
    setBusyEngineIds((prev) => {
      if (busy) {
        return prev[engineId] ? prev : { ...prev, [engineId]: true };
      }
      if (!prev[engineId]) return prev;
      const next = { ...prev };
      delete next[engineId];
      return next;
    });
  };

  const [licenseDialogId, setLicenseDialogId] = useState<string | null>(
    initialEngine?.installable && !initialEngine.byob ? initialEngine.id : null
  );
  const licenseDialogEngine = engines.find(engine => engine.id === licenseDialogId &&
    engine.unavailable_reason !== "insufficient_unified_memory") ?? null;
  const macDiffuDialog = isMacDiffu(licenseDialogEngine);
  const pathsLocked = (id: string) => pathLocks.has(sourceGroup(id));
  const savingInstallPaths = licenseDialogId !== null && pathsLocked(licenseDialogId);
  const [acceptedFor, setAcceptedFor] = useState<string | null>(null);
  const selection = JSON.stringify([licenseDialogId, licenseDialogEngine?.paths]);
  const licenseAccepted = acceptedFor === selection;
  const changePaths = (id: string, paths: EnginePaths) => {
    setAcceptedFor(null);
    return onChangePaths(id, paths);
  };

  const [expandedByobId, setExpandedByobId] = useState<string | null>(initialEngine?.byob ? initialEngine.id : null);
  const [byobPathInput, setByobPathInput] = useState(initialEngine?.byob_path ?? "");
  const [byobLicenseAccepted, setByobLicenseAccepted] = useState(false);

  const [profileDialogOpen, setProfileDialogOpen] = useState(false);
  const [editingProfileId, setEditingProfileId] = useState<string | null>(null);
  const [editingHasCredential, setEditingHasCredential] = useState(false);
  const [profileName, setProfileName] = useState("");
  const [profileBaseUrl, setProfileBaseUrl] = useState("");
  const [profileModel, setProfileModel] = useState("");
  const [profileIsLocal, setProfileIsLocal] = useState(false);
  const [profileApiKey, setProfileApiKey] = useState("");
  const [profileClearApiKey, setProfileClearApiKey] = useState(false);
  const [isSavingProfile, setIsSavingProfile] = useState(false);

  const [dictDialogOpen, setDictDialogOpen] = useState(false);
  const [dictName, setDictName] = useState("");
  const [dictNameLocked, setDictNameLocked] = useState(false);
  const [dictEntries, setDictEntries] = useState<TermEntry[]>([
    { source: "", target: "" },
  ]);
  const [isSavingDict, setIsSavingDict] = useState(false);

  const isEngineCategory =
    activeCategory !== "translation_profiles" &&
    activeCategory !== "term_dictionaries";

  const t = useTranslation();
  const mac = isMacBackend(engines, ffmpegStatus ?? null);
  const codecs = exportCodecs(mac, ffmpegStatus);
  const [showPlanned, setShowPlanned] = useState(false);
  const visibleEngines = useMemo(() => engines.filter(engine => showPlanned || engine.entrypoint || engine.byob), [showPlanned, engines]);
  const filteredEngines = useMemo(
    () => visibleEngines.filter(engine =>
      isEngineCategory && (activeCategory === "all" || engine.stage === activeCategory)
    ),
    [activeCategory, visibleEngines, isEngineCategory]
  );

  const activeCategoryLabel =
    activeCategory === "translation_profiles"
      ? t("profile")
      : activeCategory === "term_dictionaries"
        ? t("dictionary")
        : t(activeCategory === "all" ? "all" : stageNames[activeCategory]);

  const counts = installationCounts(visibleEngines);
  const hasNewAppVersion = appUpdate?.status === "update_available" || appUpdate?.status === "dismissed";
  const appStatus = hasNewAppVersion
    ? t("appNewVersion").replace("{version}", appVersionLabel(appUpdate.latest_version)) +
      (appUpdate.status === "dismissed" && !portable.running && !portable.awaitingConfirmation ? ` · ${t("appUpdateDismissed")}` : "")
    : t(appUpdate?.status === "up_to_date" ? "appUpToDate" : "appUpdateUnavailable");
  const [report, setReport] = useState<UpdateReport | null>(null);
  const [checking, setChecking] = useState(false);
  const [checkFailed, setCheckFailed] = useState(false);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    setChecking(true);
    checkEngineUpdates(privateMode, false)
      .then(result => { if (active) setReport(result); })
      .catch(() => { if (active) setCheckFailed(true); })
      .finally(() => { if (active) setChecking(false); });
    return () => { active = false; };
  }, [privateMode]);

  const updateReport = async (request: Promise<UpdateReport>) => {
    setChecking(true);
    try {
      const result = await request;
      setReport(result);
      onAutoCheckChange(result.auto_check_updates);
      setCheckFailed(false);
    } catch {
      setCheckFailed(true);
    } finally {
      setChecking(false);
    }
  };

  const handleOpenInstallDialog = (engine: EngineCatalogItem) => {
    if (pathsLocked(engine.id)) return;
    setLicenseDialogId(engine.id);
    setAcceptedFor(null);
  };

  const handleConfirmInstall = async () => {
    if (!licenseDialogEngine || !licenseAccepted || savingInstallPaths || licenseDialogEngine.paths?.error) return;
    const target = licenseDialogEngine;
    setLicenseDialogId(null);
    setEngineBusy(target.id, true);
    try {
      await onInstall(target.id);
      await onRefreshEngines();
      const notice = engineInstallToast(target, t, { ok: true });
      onAppendActivity(notice.body);
      showToast(notice);
    } catch (error) {
      const notice = engineInstallToast(target, t, { ok: false, error });
      if (notice.type === "info") onAppendActivity(notice.body);
      showToast(notice);
    } finally {
      setEngineBusy(target.id, false);
    }
  };

  const handleUninstall = async (engine: EngineCatalogItem) => {
    setEngineBusy(engine.id, true);
    try {
      await uninstallEngine(engine.id);
      await onRefreshEngines();
      onAppendActivity(`Removed Engine ${engine.display_name} (${engine.id})`);
      showToast({
        body: `${engine.display_name} removed.`,
        uniqueID: `uninstall-ok-${engine.id}`,
      });
    } catch (error) {
      showToast({
        body: error instanceof Error ? error.message : String(error),
        type: "error",
        uniqueID: `uninstall-err-${engine.id}`,
      });
    } finally {
      setEngineBusy(engine.id, false);
    }
  };

  const handleBrowseByobFolder = async () => {
    const picked = await pickDirectory("Select NVIDIA RTX Video SDK Folder");
    if (!picked) {
      if (!isTauriRuntime()) {
        showToast({
          body: "Folder picker requires the Tauri desktop app. Type the SDK path directly.",
          uniqueID: "byob-picker-fallback",
        });
      }
      return;
    }
    setByobPathInput(picked);
  };

  const handleRegisterByob = async (engine: EngineCatalogItem) => {
    if (!byobPathInput.trim() || !byobLicenseAccepted) {
      showToast({
        body: "Provide the local SDK directory and accept the proprietary SDK license first.",
        type: "error",
        uniqueID: "byob-validation",
      });
      return;
    }
    setEngineBusy(engine.id, true);
    try {
      await registerByobEngine(engine.id, byobPathInput.trim(), true);
      await onRefreshEngines();
      setExpandedByobId(null);
      setByobPathInput("");
      setByobLicenseAccepted(false);
      onAppendActivity(`Registered BYOB SDK for ${engine.display_name}`);
      showToast({
        body: `${engine.display_name} SDK registered.`,
        uniqueID: `byob-ok-${engine.id}`,
      });
    } catch (error) {
      showToast({
        body: error instanceof Error ? error.message : String(error),
        type: "error",
        uniqueID: `byob-err-${engine.id}`,
      });
    } finally {
      setEngineBusy(engine.id, false);
    }
  };

  const resetProfileForm = () => {
    setEditingProfileId(null);
    setEditingHasCredential(false);
    setProfileName("");
    setProfileBaseUrl("");
    setProfileModel("");
    setProfileIsLocal(false);
    setProfileApiKey("");
    setProfileClearApiKey(false);
  };

  const handleOpenNewProfile = () => {
    resetProfileForm();
    setProfileDialogOpen(true);
  };

  const handleEditProfile = (profile: TranslationProfileView) => {
    setEditingProfileId(profile.id);
    setEditingHasCredential(profile.has_credential);
    setProfileName(profile.name);
    setProfileBaseUrl(profile.base_url);
    setProfileModel(profile.model);
    setProfileIsLocal(profile.is_local);
    setProfileApiKey("");
    setProfileClearApiKey(false);
    setProfileDialogOpen(true);
  };

  const handleSaveProfile = async () => {
    if (!profileName.trim() || !profileBaseUrl.trim() || !profileModel.trim()) {
      showToast({
        body: "Name, base URL, and model are required.",
        type: "error",
        uniqueID: "profile-validation",
      });
      return;
    }
    setIsSavingProfile(true);
    try {
      const saved = await saveTranslationProfile({
        id: editingProfileId,
        name: profileName.trim(),
        base_url: profileBaseUrl.trim(),
        model: profileModel.trim(),
        is_local: profileIsLocal,
        api_key: profileApiKey.trim() ? profileApiKey.trim() : null,
        clear_api_key: profileClearApiKey,
      });
      setProfileApiKey("");
      setProfileDialogOpen(false);
      resetProfileForm();
      await onRefreshProfiles();
      onAppendActivity(`Saved Translation Profile ${saved.name}`);
      showToast({
        body: `Saved Translation Profile "${saved.name}". API key stored only in OS Keyring.`,
        uniqueID: `profile-ok-${saved.id}`,
      });
    } catch (error) {
      showToast({
        body: error instanceof Error ? error.message : String(error),
        type: "error",
        uniqueID: "profile-save-err",
      });
    } finally {
      setIsSavingProfile(false);
    }
  };

  const handleDeleteProfile = async (profile: TranslationProfileView) => {
    try {
      await deleteTranslationProfile(profile.id);
      await onRefreshProfiles();
      onAppendActivity(`Deleted Translation Profile ${profile.name}`);
      showToast({
        body: `Deleted Translation Profile "${profile.name}".`,
        uniqueID: `profile-del-${profile.id}`,
      });
    } catch (error) {
      showToast({
        body: error instanceof Error ? error.message : String(error),
        type: "error",
        uniqueID: `profile-del-err-${profile.id}`,
      });
    }
  };

  const handleOpenNewDictionary = () => {
    setDictName("");
    setDictNameLocked(false);
    setDictEntries([{ source: "", target: "" }]);
    setDictDialogOpen(true);
  };

  const handleEditDictionary = (dictionary: TermDictionary) => {
    setDictName(dictionary.name);
    setDictNameLocked(true);
    setDictEntries(
      dictionary.entries.length > 0
        ? dictionary.entries.map((entry) => ({ ...entry }))
        : [{ source: "", target: "" }]
    );
    setDictDialogOpen(true);
  };

  const handleSaveDictionary = async () => {
    const cleanedEntries = dictEntries
      .map((entry) => ({
        source: entry.source.trim(),
        target: entry.target.trim(),
      }))
      .filter((entry) => entry.source.length > 0 || entry.target.length > 0);
    if (!dictName.trim()) {
      showToast({
        body: "Dictionary name is required.",
        type: "error",
        uniqueID: "dict-name-err",
      });
      return;
    }
    if (
      cleanedEntries.some(
        (entry) => entry.source.length === 0 || entry.target.length === 0
      )
    ) {
      showToast({
        body: "Each term entry requires both source and target text.",
        type: "error",
        uniqueID: "dict-entry-err",
      });
      return;
    }
    setIsSavingDict(true);
    try {
      const saved = await saveTermDictionary({
        name: dictName.trim(),
        entries: cleanedEntries,
      });
      setDictDialogOpen(false);
      await onRefreshDictionaries();
      onAppendActivity(
        `Saved Term Dictionary ${saved.name} (${saved.entries.length} entries)`
      );
      showToast({
        body: `Saved Term Dictionary "${saved.name}".`,
        uniqueID: `dict-ok-${saved.name}`,
      });
    } catch (error) {
      showToast({
        body: error instanceof Error ? error.message : String(error),
        type: "error",
        uniqueID: "dict-save-err",
      });
    } finally {
      setIsSavingDict(false);
    }
  };

  const handleDeleteDictionary = async (name: string) => {
    try {
      await deleteTermDictionary(name);
      await onRefreshDictionaries();
      onAppendActivity(`Deleted Term Dictionary ${name}`);
      showToast({
        body: `Deleted Term Dictionary "${name}".`,
        uniqueID: `dict-del-${name}`,
      });
    } catch (error) {
      showToast({
        body: error instanceof Error ? error.message : String(error),
        type: "error",
        uniqueID: `dict-del-err-${name}`,
      });
    }
  };

  const navList = (
    <VStack gap={4} style={sideNavPadding}>
      <Heading level={2} accessibilityLevel={1} style={sideNavHeading}>
        {t("settings")}
      </Heading>
      <List density="spacious">
        {CATEGORY_ITEMS.map((item) => {
          if (mac && item.key !== "all" && !engines.some(engine => engine.stage === item.key)) return null;
          const count =
            item.key === "all"
              ? visibleEngines.length
              : visibleEngines.filter((engine) => engine.stage === item.key).length;
          return (
            <ListItem
              key={item.key}
              label={t(item.key === "all" ? "all" : stageNames[item.key])}
              startContent={<Icon icon={item.icon} />}
              endContent={
                isNarrow ? (
                  <Icon
                    icon={ChevronRightIcon}
                    size="sm"
                    color="secondary"
                    xstyle={rtlStyles.mirror}
                  />
                ) : (
                  <Badge label={String(count)} />
                )
              }
              isSelected={!isNarrow && activeCategory === item.key}
              aria-current={
                !isNarrow && activeCategory === item.key ? "page" : undefined
              }
              onClick={() => {
                setActiveCategory(item.key);
                setMobileView("detail");
              }}
            />
          );
        })}
      </List>
      <Divider />
      <Heading level={4} accessibilityLevel={2} style={sideNavHeading}>
        {t("subtitlesAndTranslation")}
      </Heading>
      <List density="spacious">
        <ListItem
          label={t("profile")}
          startContent={<Icon icon={LanguageIcon} />}
          endContent={
            isNarrow ? (
              <Icon
                icon={ChevronRightIcon}
                size="sm"
                color="secondary"
                xstyle={rtlStyles.mirror}
              />
            ) : (
              <Badge label={String(translationProfiles.length)} />
            )
          }
          isSelected={!isNarrow && activeCategory === "translation_profiles"}
          aria-current={
            !isNarrow && activeCategory === "translation_profiles"
              ? "page"
              : undefined
          }
          onClick={() => {
            setActiveCategory("translation_profiles");
            setMobileView("detail");
          }}
        />
        <ListItem
          label={t("dictionary")}
          startContent={<Icon icon={BookOpenIcon} />}
          endContent={
            isNarrow ? (
              <Icon
                icon={ChevronRightIcon}
                size="sm"
                color="secondary"
                xstyle={rtlStyles.mirror}
              />
            ) : (
              <Badge label={String(termDictionaries.length)} />
            )
          }
          isSelected={!isNarrow && activeCategory === "term_dictionaries"}
          aria-current={
            !isNarrow && activeCategory === "term_dictionaries"
              ? "page"
              : undefined
          }
          onClick={() => {
            setActiveCategory("term_dictionaries");
            setMobileView("detail");
          }}
        />
      </List>
      <Divider />
      <VStack gap={2} style={sideNavHeading}>
        <Text type="supporting" color="secondary">
          {t("installed")} · {counts.installed} / {counts.total}
        </Text>
        {!mac && <Text type="supporting" color="secondary">
          {t("optionalSdk")} · {counts.registered} / {counts.optional}
        </Text>}
        <Button
          label={t("refreshStatus")}
          size="sm"
          variant="secondary"
          icon={<Icon icon={ArrowPathIcon} size="xsm" />}
          onClick={() => {
            void onRefreshEngines();
            if (!isInstallingFfmpeg) void onRefreshFfmpeg?.();
            void onRefreshProfiles();
            void onRefreshDictionaries();
          }}
        />
      </VStack>
    </VStack>
  );

  if (isNarrow && mobileView === "nav") {
    return (
      <Layout
        height="fill"
        style={fillViewport}
        content={
          <LayoutContent role="main" padding={2}>
            {navList}
          </LayoutContent>
        }
      />
    );
  }

  return (
    <>
      <Layout
        height="fill"
        contentWidth={1200}
        style={fillViewport}
        start={
          isNarrow ? undefined : (
            <LayoutPanel hasDivider padding={0}>
              {navList}
            </LayoutPanel>
          )
        }
        content={
          <LayoutContent role="main" padding={4}>
            <VStack gap={4}>
              {isNarrow && (
                <Toolbar
                  label={`Back to Engine Catalog — ${activeCategoryLabel}`}
                  gap={2}
                  startContent={
                    <>
                      <Button
                        label="Back to Engine Catalog"
                        variant="ghost"
                        size="sm"
                        isIconOnly
                        icon={
                          <Icon
                            icon={ArrowLeftIcon}
                            size="sm"
                            xstyle={rtlStyles.mirror}
                          />
                        }
                        onClick={() => setMobileView("nav")}
                      />
                      <Heading level={2} accessibilityLevel={1}>
                        {activeCategoryLabel}
                      </Heading>
                    </>
                  }
                  endContent={
                    activeCategory === "translation_profiles" ? (
                      <Button
                        label="Add Profile"
                        size="sm"
                        variant="primary"
                        icon={<Icon icon={PlusIcon} size="xsm" />}
                        onClick={handleOpenNewProfile}
                      />
                    ) : activeCategory === "term_dictionaries" ? (
                      <Button
                        label="Add Dictionary"
                        size="sm"
                        variant="primary"
                        icon={<Icon icon={PlusIcon} size="xsm" />}
                        onClick={handleOpenNewDictionary}
                      />
                    ) : undefined
                  }
                />
              )}

              {!isNarrow && (
                <HStack hAlign="between" vAlign="center">
                  <VStack gap={1}>
                    <Heading level={2}>{activeCategoryLabel}</Heading>
                    <Text type="supporting" color="secondary">
                      {activeCategory === "translation_profiles"
                        ? "Configure OpenAI-compatible remote (HTTPS) and local loopback endpoints. API keys are stored exclusively in the OS Keyring."
                        : activeCategory === "term_dictionaries"
                          ? "Manage fixed source => target glossary pairs injected into dual translation prompts."
                          : t("engineEnvironment")}
                    </Text>
                  </VStack>
                  {activeCategory === "translation_profiles" && (
                    <Button
                      label="Add Profile"
                      size="sm"
                      variant="primary"
                      icon={<Icon icon={PlusIcon} size="xsm" />}
                      onClick={handleOpenNewProfile}
                    />
                  )}
                  {activeCategory === "term_dictionaries" && (
                    <Button
                      label="Add Dictionary"
                      size="sm"
                      variant="primary"
                      icon={<Icon icon={PlusIcon} size="xsm" />}
                      onClick={handleOpenNewDictionary}
                    />
                  )}
                </HStack>
              )}

              {isEngineCategory && operations.length > 0 && (
                <VStack gap={2}>
                  <Banner status="info" title={t("activeOperations").replace("{count}", String(operations.length))} />
                  {operations.map(op => (
                    <OperationProgress key={op.operation_id} operation={op}
                      name={engines.find(engine => engine.id === op.engine_id)?.display_name ?? op.engine_id ?? undefined}
                      cancelling={cancelling.has(op.operation_id)} onCancelling={onCancelling} />
                  ))}
                </VStack>
              )}

              {!isTauriRuntime() && (
                <Banner
                  status="info"
                  title="Preview mode (non-Tauri runtime)"
                  description="Showing preview catalog, profile, and dictionary data. Launch inside the Hinomo Studio desktop app for OS Keyring storage, SQLite persistence, and uv installation."
                />
              )}

              {activeCategory === "translation_profiles" && (
                <VStack gap={0}>
                  <Divider />
                  {translationProfiles.length === 0 ? (
                    <VStack gap={2} style={rowPadding}>
                      <Text type="supporting" color="secondary">
                        No Translation Profiles configured yet. Add a remote HTTPS profile (e.g. DeepSeek) or a local loopback profile (e.g. Basalt / Ollama).
                      </Text>
                    </VStack>
                  ) : (
                    translationProfiles.map((profile) => (
                      <VStack key={profile.id} gap={0}>
                        <VStack gap={2} style={rowPadding}>
                          <HStack hAlign="between" vAlign="start" gap={4}>
                            <StackItem size="fill">
                              <VStack gap={1}>
                                <HStack gap={2} vAlign="center">
                                  <Text type="body" weight="semibold">
                                    {profile.name}
                                  </Text>
                                  <Badge
                                    label={profile.is_local ? "Local" : "Remote"}
                                    variant={profile.is_local ? "info" : "purple"}
                                  />
                                  <Badge
                                    label={
                                      profile.has_credential
                                        ? "Keyring API Key"
                                        : "No API Key"
                                    }
                                    variant={
                                      profile.has_credential
                                        ? "success"
                                        : "neutral"
                                    }
                                    icon={<Icon icon={KeyIcon} size="xsm" />}
                                  />
                                </HStack>
                                <Text type="supporting" color="secondary">
                                  Model: {profile.model} · Endpoint: {profile.base_url}
                                </Text>
                                <Text type="supporting" color="secondary">
                                  ID: {profile.id}
                                </Text>
                              </VStack>
                            </StackItem>
                            <HStack gap={2} vAlign="center">
                              <Button
                                label="Edit"
                                size="sm"
                                variant="secondary"
                                icon={<Icon icon={PencilSquareIcon} size="xsm" />}
                                onClick={() => handleEditProfile(profile)}
                              />
                              <Button
                                label={t("delete")}
                                size="sm"
                                variant="destructive"
                                icon={<Icon icon={TrashIcon} size="xsm" />}
                                onClick={() => void handleDeleteProfile(profile)}
                              />
                            </HStack>
                          </HStack>
                        </VStack>
                        <Divider />
                      </VStack>
                    ))
                  )}
                </VStack>
              )}

              {activeCategory === "term_dictionaries" && (
                <VStack gap={0}>
                  <Divider />
                  {termDictionaries.length === 0 ? (
                    <VStack gap={2} style={rowPadding}>
                      <Text type="supporting" color="secondary">
                        No Term Dictionaries configured yet. Create a glossary to keep proper nouns and recurring expressions consistent.
                      </Text>
                    </VStack>
                  ) : (
                    termDictionaries.map((dictionary) => (
                      <VStack key={dictionary.name} gap={0}>
                        <VStack gap={2} style={rowPadding}>
                          <HStack hAlign="between" vAlign="start" gap={4}>
                            <StackItem size="fill">
                              <VStack gap={1}>
                                <HStack gap={2} vAlign="center">
                                  <Text type="body" weight="semibold">
                                    {dictionary.name}
                                  </Text>
                                  <Badge
                                    label={`${dictionary.entries.length} ${dictionary.entries.length === 1 ? "term" : "terms"}`}
                                    variant="neutral"
                                  />
                                </HStack>
                                <Text type="supporting" color="secondary">
                                  {dictionary.entries.length === 0
                                    ? "No entries"
                                    : dictionary.entries
                                        .slice(0, 4)
                                        .map((e) => `${e.source} => ${e.target}`)
                                        .join(" · ")}
                                  {dictionary.entries.length > 4
                                    ? ` (+${dictionary.entries.length - 4} more)`
                                    : ""}
                                </Text>
                              </VStack>
                            </StackItem>
                            <HStack gap={2} vAlign="center">
                              <Button
                                label="Edit"
                                size="sm"
                                variant="secondary"
                                icon={<Icon icon={PencilSquareIcon} size="xsm" />}
                                onClick={() => handleEditDictionary(dictionary)}
                              />
                              <Button
                                label={t("delete")}
                                size="sm"
                                variant="destructive"
                                icon={<Icon icon={TrashIcon} size="xsm" />}
                                onClick={() =>
                                  void handleDeleteDictionary(dictionary.name)
                                }
                              />
                            </HStack>
                          </HStack>
                        </VStack>
                        <Divider />
                      </VStack>
                    ))
                  )}
                </VStack>
              )}

              {isEngineCategory && ffmpegStatus && (
                <Banner
                  status={ffmpegStatus.available ? "success" : "warning"}
                  title={
                    ffmpegStatus.available
                      ? `${t("ffmpegReadyLabel")} · ${t(
                          ffmpegStatus.source === "managed"
                            ? "ffmpegManaged"
                            : ffmpegStatus.source === "bundled"
                              ? "ffmpegBundled"
                              : "ffmpegSystem"
                        )}`
                      : t("ffmpegMissingTitle")
                  }
                  description={
                    ffmpegStatus.available
                      ? ffmpegStatus.version ?? ffmpegStatus.ffmpeg_path ?? undefined
                      : ffmpegError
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
                    !ffmpegStatus.available && (
                      <HStack gap={2} vAlign="center">
                        {ffmpegStatus.auto_install_supported && onInstallFfmpeg && (
                          <Button
                            label={isInstallingFfmpeg ? t("ffmpegInstalling") : t("ffmpegInstallBtn")}
                            size="sm"
                            variant="primary"
                            isLoading={isInstallingFfmpeg}
                            onClick={() => void onInstallFfmpeg()}
                          />
                        )}
                        {onRefreshFfmpeg && (
                          <Button
                            label={t("ffmpegCheckBtn")}
                            variant="secondary"
                            size="sm"
                            isDisabled={isInstallingFfmpeg}
                            onClick={() => void onRefreshFfmpeg()}
                          />
                        )}
                      </HStack>
                    )
                  }
                />
              )}

              {isEngineCategory && (
              <VStack gap={0}>
                <Divider />
                <VStack gap={2} style={rowPadding}>
                  {!mac && <HStack gap={4} wrap="wrap" vAlign="center">
                    <Text>Hinomo Studio {currentAppVersionLabel(appUpdate)}</Text>
                    <Text type="supporting">{appStatus}</Text>
                    <Button size="sm" variant="secondary" label={t("checkAppUpdate")}
                      isLoading={appChecking} isDisabled={!isTauriRuntime() || appChecking || checking || portable.running}
                      onClick={onCheckAppUpdate} />
                    {hasNewAppVersion && <PortableUpdate control={portable} />}
                  </HStack>}
                  <HStack gap={4} wrap="wrap" vAlign="center">
                    <Button size="sm" variant="secondary" icon={<Icon icon={ArrowPathIcon} size="xsm" />}
                      label={t("checkUpdates")} isLoading={checking} isDisabled={!isTauriRuntime() || checking}
                      onClick={() => void updateReport(checkEngineUpdates(privateMode, true))} />
                    <Switch label={t("autoCheckUpdates")} value={!privateMode && (appUpdate?.auto_check_updates ?? report?.auto_check_updates ?? true)}
                      isDisabled={privateMode || checking || appChecking || portable.running || !isTauriRuntime()}
                      onChange={enabled => void updateReport(setAutoCheckUpdates(enabled))} />
                    {!mac && <Switch label={t("showPlanned")} value={showPlanned} onChange={setShowPlanned} />}
                  </HStack>
                  {privateMode && <Text type="supporting">{t("privateUpdates")}</Text>}
                  {checkFailed && <Text type="supporting">{t("updateUnavailable")}</Text>}
                </VStack>
                <Divider />
                {filteredEngines.map((engine) => {
                  const engineOps = operations.filter(op => op.engine_id === engine.id);
                  const isBusy = Boolean(busyEngineIds[engine.id]) || engineOps.length > 0;
                  const pathBusy = pathsLocked(engine.id);
                  const isByobExpanded = expandedByobId === engine.id;
                  const extraSetup = !mac && engine.id === "watermark-diffueraser";
                  const hint = macExperimentHint(engine);
                  const blocked = macMemoryWarning(engine);
                  const update = checkFailed ? undefined : report?.engines[engine.id];
                  return (
                    <VStack key={engine.id} gap={0}>
                      <VStack gap={2} style={rowPadding}>
                        <HStack hAlign="between" vAlign="start" gap={4}>
                          <StackItem size="fill">
                            <VStack gap={1}>
                              <HStack gap={2} vAlign="center" wrap="wrap">
                                <Text type="body" weight="semibold">
                                  {engine.id === "upscale-flashvsr-plus" ? "FlashVSR+" : engine.display_name}
                                </Text>
                                {!engine.entrypoint && !engine.byob && <Text>{t("planned")}</Text>}
                                {hint && <Text type="label">{t("macExperimental")}</Text>}
                                {engine.installable && !extraSetup && !hint && (
                                  <Text type="label">{t("oneClickBadge")}</Text>
                                )}
                                {extraSetup && (
                                  <Text type="label">{t("extraSetupBadge")}</Text>
                                )}
                                {engine.non_commercial && <Badge label={t("noncommercial")} variant="warning" />}
                                {engine.byob && <Text type="label">{t("optionalAdvanced")}</Text>}
                              </HStack>
                              {engine.byob ? (
                                <>
                                  <Text type="label">{t(engine.installed ? "installed" : "optionalUnset")}</Text>
                                  <Text type="supporting">{t("byobHint")}</Text>
                                </>
                              ) : (
                              <>
                              <Text type="body">
                                {t("runtime")} · {t(engine.installed ? "installed" : "uninstalled")} · {formatBytes(engine.disk_bytes)}
                              </Text>
                              {extraSetup && (
                                <Text type="supporting" color="secondary">
                                  {t("extraSetupDiffueraser")}
                                </Text>
                              )}
                              {hint && !blocked && <Text type="supporting">{t(hint)}</Text>}
                              {engine.weights_note && <Text type="supporting">{engine.weights_note}</Text>}
                              </>
                              )}
                              {engine.id === "watermark-propainterx" && <Banner status="warning" title={t("license")} />}
                              {isMacDiffu(engine) && <Banner status="warning" title={t("macDiffuLicense")} />}
                              <Text type="supporting" color="secondary">
                                {t(stageNames[engine.stage])} · {mac ? "Apple MPS" : <>
                                  {t("minVram")} {engine.min_vram_mb} MB <HelpHint topic="vramHint" />
                                </>}
                              </Text>
                              <Text type="supporting" color="secondary">
                                {t("engineLicense")} · {engine.license} <HelpHint topic="licenseHint" />
                              </Text>
                              {engine.byob_path && (
                                <Text type="supporting" color="secondary">
                                  SDK Path: {engine.byob_path}
                                </Text>
                              )}
                            </VStack>
                          </StackItem>

                          <HStack gap={2} vAlign="center">
                            {engine.byob ? (
                              <>
                                <Button
                                  label={
                                    engine.installed
                                      ? t("changeSdk")
                                      : t("registerSdk")
                                  }
                                  size="sm"
                                  variant="secondary"
                                  isDisabled={isBusy}
                                  onClick={() => {
                                    setExpandedByobId(
                                      isByobExpanded ? null : engine.id
                                    );
                                    setByobPathInput(engine.byob_path ?? "");
                                    setByobLicenseAccepted(false);
                                  }}
                                />
                                {engine.installed && (
                                  <Button
                                    label="Remove"
                                    size="sm"
                                    variant="destructive"
                                    isLoading={isBusy}
                                    icon={<Icon icon={TrashIcon} size="xsm" />}
                                    onClick={() => handleUninstall(engine)}
                                  />
                                )}
                              </>
                            ) : engine.installed ? (
                              <Button
                                label={t("uninstall")}
                                size="sm"
                                variant="destructive"
                                isLoading={isBusy}
                                icon={<Icon icon={TrashIcon} size="xsm" />}
                                onClick={() => handleUninstall(engine)}
                              />
                            ) : blocked ? (
                              <Button label={t("install")} size="sm" isDisabled tooltip={t(blocked)} />
                            ) : engine.installable ? (
                              <Button
                                label={t("install")}
                                size="sm"
                                variant="primary"
                                isLoading={isBusy}
                                isDisabled={pathBusy}
                                icon={
                                  <Icon icon={ArrowDownTrayIcon} size="xsm" />
                                }
                                onClick={() => handleOpenInstallDialog(engine)}
                              />
                            ) : (
                              <Button
                                label={t("pending")}
                                size="sm"
                                variant="secondary"
                                isDisabled
                                tooltip={t("adapter")}
                              />
                            )}
                          </HStack>
                        </HStack>

                        {blocked && <Banner status="warning" title={t(blocked)} />}
                        {mac && engine.unavailable_reason === "missing_resources" && <Banner status="warning" title={t("macResources")} />}
                        {mac && engine.unavailable_reason === "metal_unavailable" && <Banner status="warning" title={t("macMetalMissing")} />}
                        {mac && engine.stage !== "speech_recognition" && ffmpegStatus?.available && !codecs.length && <Banner status="warning" title={t("macNoEncoder")} />}
                        {mac && codecs.length > 0 && needsMacH264(engine.id) && !codecs.includes("h264") && <Banner status="warning" title={t("macVideoMissing")} />}
                        {engine.paths && <EngineFolders engine={engine} busy={isBusy || pathBusy} changePaths={changePaths} />}
                        {!blocked && engine.installed && engine.paths?.source_missing && (
                          <HStack>
                            <Button label={t("addSource")} size="sm" variant="primary" isLoading={isBusy} isDisabled={pathBusy}
                              onClick={() => handleOpenInstallDialog(engine)} />
                          </HStack>
                        )}
                        {update?.status === "unavailable" && <Text type="supporting" color="secondary">{t("updateUnavailable")}</Text>}
                        {report && !checkFailed && !update && !engine.byob && (
                          <Text type="supporting" color="secondary">{t("notTracked")}</Text>
                        )}
                        {update?.status === "update_available_unverified" && (
                          <Banner status="info" title={t("upstreamNew")}
                            description={
                              <VStack gap={2} style={{ overflowWrap: "anywhere" }}>
                                <Text type="supporting">
                                  {t("pinnedRevision")} {update.pinned_rev.slice(0, 10)} → {t("latestRevision")} {update.latest_label}
                                </Text>
                                <Text type="supporting">{update.summary}</Text>
                                <HStack gap={2} wrap="wrap">
                                  <Button size="sm" variant="secondary" label={t("viewChanges")}
                                    onClick={() => void openEngineChanges(engine.id, update.latest_rev)
                                      .catch(error => showToast({ body: String(error), uniqueID: "changes-error" }))} />
                                  <Button size="sm" variant="ghost" label={t("keepPinned")} isDisabled={checking}
                                    onClick={() => void updateReport(dismissEngineUpdate(engine.id, update.latest_rev))} />
                                </HStack>
                              </VStack>
                            }
                          />
                        )}
                        {engineOps.map(op => (
                          <OperationProgress key={op.operation_id} operation={op}
                            cancelling={cancelling.has(op.operation_id)} onCancelling={onCancelling} />
                        ))}
                        <EngineStorageActions engine={engine} busy={isBusy || pathBusy || hasActiveOperation || hasActiveJob} onRefresh={onRefreshEngines} />

                        {engine.byob && isByobExpanded && (
                          <VStack gap={3}>
                            <HStack gap={2} vAlign="end">
                              <StackItem size="fill">
                                <TextInput
                                  label="Local NVIDIA RTX Video SDK folder"
                                  value={byobPathInput}
                                  onChange={setByobPathInput}
                                  placeholder="Path to your downloaded SDK folder"
                                  size="sm"
                                />
                              </StackItem>
                              <Button
                                label={t("browse")}
                                size="sm"
                                variant="secondary"
                                icon={<Icon icon={FolderOpenIcon} size="xsm" />}
                                onClick={handleBrowseByobFolder}
                              />
                            </HStack>
                            <CheckboxInput
                              label={`I accept the ${engine.license} terms for local BYOB use`}
                              value={byobLicenseAccepted}
                              onChange={setByobLicenseAccepted}
                            />
                            <HStack gap={2}>
                              <Button
                                label="Confirm Registration"
                                size="sm"
                                variant="primary"
                                isLoading={isBusy}
                                isDisabled={
                                  !byobLicenseAccepted || !byobPathInput.trim()
                                }
                                onClick={() => handleRegisterByob(engine)}
                              />
                              <Button
                                label={t("cancel")}
                                size="sm"
                                variant="ghost"
                                onClick={() => setExpandedByobId(null)}
                              />
                            </HStack>
                          </VStack>
                        )}
                      </VStack>
                      <Divider />
                    </VStack>
                  );
                })}
              </VStack>
              )}
            </VStack>
          </LayoutContent>
        }
      />

      <Dialog
        isOpen={profileDialogOpen}
        onOpenChange={(open) => {
          if (!open) {
            setProfileDialogOpen(false);
            resetProfileForm();
          }
        }}
        purpose="form"
        padding={4}
      >
        <VStack gap={4}>
          <DialogHeader
            title={
              editingProfileId
                ? "Edit Translation Profile"
                : "Add Translation Profile"
            }
            subtitle="API keys are stored exclusively in the OS Keyring and never written to SQLite."
            onOpenChange={(open) => {
              if (!open) {
                setProfileDialogOpen(false);
                resetProfileForm();
              }
            }}
          />
          <VStack gap={3}>
            <TextInput
              label="Profile name"
              value={profileName}
              onChange={setProfileName}
              placeholder="e.g. DeepSeek API or Basalt Local"
              isRequired
            />
            <Switch
              label="Local loopback endpoint (no remote data egress)"
              value={profileIsLocal}
              onChange={setProfileIsLocal}
              labelPosition="start"
              labelSpacing="spread"
            />
            <TextInput
              label="Base URL (OpenAI-compatible)"
              value={profileBaseUrl}
              onChange={setProfileBaseUrl}
              placeholder={
                profileIsLocal
                  ? "http://127.0.0.1:11434/v1/chat/completions"
                  : "https://api.deepseek.com/v1/chat/completions"
              }
              type="url"
              isRequired
            />
            <TextInput
              label="Model"
              value={profileModel}
              onChange={setProfileModel}
              placeholder={profileIsLocal ? "qwen2.5:14b" : "deepseek-chat"}
              isRequired
            />
            <TextInput
              label={
                editingHasCredential
                  ? "Replace API Key (leave blank to keep stored key)"
                  : "API Key (optional, stored in OS Keyring)"
              }
              value={profileApiKey}
              onChange={setProfileApiKey}
              type="password"
              autoComplete="new-password"
              placeholder="sk-..."
              isDisabled={profileClearApiKey}
            />
            {editingHasCredential && (
              <CheckboxInput
                label="Remove stored API key from OS Keyring"
                value={profileClearApiKey}
                onChange={setProfileClearApiKey}
              />
            )}
          </VStack>
          <HStack hAlign="end" gap={2}>
            <Button
              label={t("cancel")}
              variant="ghost"
              onClick={() => {
                setProfileDialogOpen(false);
                resetProfileForm();
              }}
            />
            <Button
              label="Save Profile"
              variant="primary"
              isLoading={isSavingProfile}
              onClick={() => void handleSaveProfile()}
            />
          </HStack>
        </VStack>
      </Dialog>

      <Dialog
        isOpen={dictDialogOpen}
        onOpenChange={(open) => {
          if (!open) setDictDialogOpen(false);
        }}
        purpose="form"
        padding={4}
      >
        <VStack gap={4}>
          <DialogHeader
            title={
              dictNameLocked ? "Edit Term Dictionary" : "Add Term Dictionary"
            }
            subtitle="Define fixed source => target translations for proper nouns and recurring terms."
            onOpenChange={(open) => {
              if (!open) setDictDialogOpen(false);
            }}
          />
          <VStack gap={3}>
            <TextInput
              label="Dictionary name"
              value={dictName}
              onChange={setDictName}
              placeholder="e.g. show-glossary"
              isReadOnly={dictNameLocked}
              isRequired
            />
            {dictEntries.map((entry, index) => (
              <HStack key={index} gap={2} vAlign="end">
                <StackItem size="fill">
                  <TextInput
                    label={`Source term ${index + 1}`}
                    value={entry.source}
                    onChange={(value) =>
                      setDictEntries((prev) =>
                        prev.map((item, idx) =>
                          idx === index ? { ...item, source: value } : item
                        )
                      )
                    }
                    placeholder="원문"
                    size="sm"
                  />
                </StackItem>
                <StackItem size="fill">
                  <TextInput
                    label={`Target term ${index + 1}`}
                    value={entry.target}
                    onChange={(value) =>
                      setDictEntries((prev) =>
                        prev.map((item, idx) =>
                          idx === index ? { ...item, target: value } : item
                        )
                      )
                    }
                    placeholder="번역문"
                    size="sm"
                  />
                </StackItem>
                <Button
                  label={`Remove term ${index + 1}`}
                  variant="ghost"
                  size="sm"
                  isIconOnly
                  isDisabled={dictEntries.length <= 1}
                  icon={<Icon icon={TrashIcon} size="xsm" />}
                  onClick={() =>
                    setDictEntries((prev) =>
                      prev.filter((_, idx) => idx !== index)
                    )
                  }
                />
              </HStack>
            ))}
            <Button
              label="Add Term"
              size="sm"
              variant="secondary"
              icon={<Icon icon={PlusIcon} size="xsm" />}
              onClick={() =>
                setDictEntries((prev) => [...prev, { source: "", target: "" }])
              }
            />
          </VStack>
          <HStack hAlign="end" gap={2}>
            <Button
              label={t("cancel")}
              variant="ghost"
              onClick={() => setDictDialogOpen(false)}
            />
            <Button
              label="Save Dictionary"
              variant="primary"
              isLoading={isSavingDict}
              onClick={() => void handleSaveDictionary()}
            />
          </HStack>
        </VStack>
      </Dialog>

      <Dialog
        isOpen={licenseDialogEngine !== null}
        width="min(36rem, 100%)"
        onOpenChange={(open) => {
          if (!open) setLicenseDialogId(null);
        }}
        purpose="form"
        padding={4}
      >
        {licenseDialogEngine && (
          <VStack gap={3} style={installForm}>
            <DialogHeader
              title={t("install") + " · " + licenseDialogEngine.display_name}
              subtitle={`${t("engineIdLabel")} · ${licenseDialogEngine.id}`}
              onOpenChange={(open) => {
                if (!open) setLicenseDialogId(null);
              }}
            />
            <VStack gap={2} style={installBody}>
              <Text type="body">
                {t("engineLicense")} · {licenseDialogEngine.license}
              </Text>
              <Text type="supporting" color="secondary">
                {mac ? t("macTitle") : <>{t("minVram")} · {licenseDialogEngine.min_vram_mb} MB</>}
              </Text>
              <InstallEstimates engine={licenseDialogEngine} />
              {licenseDialogEngine.paths && (
                <>
                  <Divider />
                  <Text type="supporting" color="secondary">{t("savedImmediately")}</Text>
                  <EngineFolders engine={licenseDialogEngine} busy={savingInstallPaths}
                    changePaths={changePaths} />
                  <Divider />
                </>
              )}
              {macDiffuDialog || licenseDialogEngine.id === "watermark-propainterx" ? (
                <Banner status="warning" title={t(macDiffuDialog ? "macDiffuLicense" : "license")} />
              ) : licenseDialogEngine.non_commercial && (
                <Banner
                  status="warning"
                  title="Non-commercial license"
                  description="This Engine carries a non-commercial license restriction. Verify your usage complies before installing."
                />
              )}
            </VStack>
            <VStack gap={2} style={{ flexShrink: 0 }}>
              <Divider />
              <CheckboxInput
                label={macDiffuDialog ? t("macDiffuConsent") : licenseDialogEngine.id === "watermark-propainterx"
                  ? t("accept") : t("installConsent").replace("{license}", licenseDialogEngine.license)}
                value={licenseAccepted}
                isDisabled={savingInstallPaths}
                onChange={accepted => setAcceptedFor(accepted ? selection : null)}
              />
              <HStack hAlign="end" gap={2}>
                <Button
                  label={t("cancel")}
                  variant="ghost"
                  onClick={() => setLicenseDialogId(null)}
                />
                <Button
                  label={t("install")}
                  variant="primary"
                  isDisabled={!licenseAccepted || savingInstallPaths || Boolean(licenseDialogEngine.paths?.error)}
                  onClick={handleConfirmInstall}
                />
              </HStack>
            </VStack>
          </VStack>
        )}
      </Dialog>
    </>
  );
}
