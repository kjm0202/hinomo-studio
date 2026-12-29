import type { EngineCatalogItem, EnginePaths, EnginePathView, Stage } from "./types.ts";

export type CategoryKey = "all" | Stage | "translation_profiles" | "term_dictionaries";
export type SettingsTarget = Pick<EngineCatalogItem, "id" | "stage"> | "translation_profiles";
export type SettingsDestination = { category: CategoryKey; engineId?: string };

export function settingsDestination(previous: CategoryKey, target?: SettingsTarget): SettingsDestination {
  if (!target) return { category: previous };
  if (target === "translation_profiles") return { category: target };
  return { category: target.stage, engineId: target.id };
}

export function installCandidates<T extends Pick<EngineCatalogItem, "installed" | "stage">>(
  active: T[], action: "job" | "preview", loaded: boolean, desktop: boolean
): T[] {
  if (!loaded || !desktop) return [];
  return active.filter(engine => !engine.installed &&
    (action === "job" || engine.stage !== "speech_recognition"));
}

export function isTrialStage(stage:
  | { stage: "watermark_removal"; dry_run_inpaint: boolean }
  | { stage: "mosaic_restoration"; dry_run_restore: boolean }
  | { stage: "upscaling"; dry_run_upscale: boolean }
) {
  switch (stage.stage) {
    case "watermark_removal": return stage.dry_run_inpaint;
    case "mosaic_restoration": return stage.dry_run_restore;
    case "upscaling": return stage.dry_run_upscale;
  }
}

export function installationCounts(engines: Pick<EngineCatalogItem, "byob" | "installed">[]) {
  const standard = engines.filter(engine => !engine.byob);
  const optional = engines.filter(engine => engine.byob);
  return {
    installed: standard.filter(engine => engine.installed).length,
    total: standard.length,
    registered: optional.filter(engine => engine.installed).length,
    optional: optional.length,
  };
}

export function withEngineFolder(paths: EnginePaths, field: keyof EnginePaths, folder: string | null): EnginePaths {
  if (field === "custom_model_dir") return { ...paths, custom_model_dir: folder };
  return { ...paths, custom_root: null, external_source_dir: null, [field]: folder };
}

export function sourcePresentation(origin: EnginePathView["source_origin"]) {
  const label = {
    env: "envSource",
    external: "existingSource",
    custom_root: "customSource",
    managed: "recommendedPath",
  } as const;
  return {
    label: label[origin],
    unverified: origin === "external" || origin === "env",
    locked: origin === "env",
  };
}

export function sourceGroup(id: string) {
  return id === "upscale-seedvr2-3b" || id === "upscale-seedvr2-7b" ? "seedvr2" : id;
}

export function createEngineCatalog<T>(
  load: () => Promise<T[]>,
  save: (id: string, paths: EnginePaths) => Promise<void>,
  apply: (items: T[]) => void,
  setLocks: (groups: ReadonlySet<string>) => void,
) {
  const saving = new Set<string>();
  const awaitingRefresh = new Set<string>();
  const publish = () => setLocks(new Set([...saving, ...awaitingRefresh]));
  let revision = 0;

  const refresh = async () => {
    const request = ++revision;
    const items = await load();
    if (request !== revision) return;
    apply(items);
    awaitingRefresh.clear();
    publish();
  };

  const changePaths = async (id: string, paths: EnginePaths) => {
    const group = sourceGroup(id);
    if (saving.has(group) || awaitingRefresh.has(group)) return;
    saving.add(group);
    publish();
    try {
      await save(id, paths);
      // A failed reload leaves the saved path different from the one shown.
      awaitingRefresh.add(group);
      await refresh();
    } finally {
      saving.delete(group);
      publish();
    }
  };
  return { refresh, changePaths };
}
