import type { Language } from "./i18n.ts";
import type { CheckpointMode, NormalizedMaskRegion, PowerAction } from "./types.ts";

export interface MaskPreset {
  name: string;
  maskRegions: NormalizedMaskRegion[];
  keepZones: NormalizedMaskRegion[];
}

export interface Preferences {
  language: Language;
  outputDirectory: string;
  sameAsSource: boolean;
  checkpointMode: CheckpointMode;
  powerAction: PowerAction;
  onlyIfAllSucceeded: boolean;
  skipHistoryConfirmation: boolean;
  maskPresets: MaskPreset[];
}

const key = "hinomo.preferences";
const defaults: Preferences = {
  language: "en",
  outputDirectory: "",
  sameAsSource: false,
  checkpointMode: "lossless_ffv1",
  powerAction: "none",
  onlyIfAllSucceeded: true,
  skipHistoryConfirmation: false,
  maskPresets: [],
};

function validRegions(value: unknown): boolean {
  return (
    Array.isArray(value) &&
    value.every((region) => {
      if (!Array.isArray(region) || region.length !== 4 || !region.every(Number.isFinite))
        return false;
      const [x, y, w, h] = region;
      return x >= 0 && y >= 0 && w > 0 && h > 0 && x + w <= 1 && y + h <= 1;
    })
  );
}

export function readPreferences(): Preferences {
  try {
    const saved = JSON.parse(localStorage.getItem(key) ?? "{}");
    return {
      language: ["ko", "zh-CN"].includes(saved.language) ? saved.language : "en",
      outputDirectory: typeof saved.outputDirectory === "string" ? saved.outputDirectory : "",
      sameAsSource: saved.sameAsSource === true,
      checkpointMode:
        saved.checkpointMode === "near_lossless_nvenc" ? saved.checkpointMode : "lossless_ffv1",
      powerAction: ["sleep", "shutdown"].includes(saved.powerAction) ? saved.powerAction : "none",
      onlyIfAllSucceeded: saved.onlyIfAllSucceeded !== false,
      skipHistoryConfirmation: saved.skipHistoryConfirmation === true,
      maskPresets: Array.isArray(saved.maskPresets)
        ? saved.maskPresets.filter(
            (p: MaskPreset) =>
              typeof p?.name === "string" &&
              p.name.trim() &&
              validRegions(p.maskRegions) &&
              validRegions(p.keepZones),
          )
        : [],
    };
  } catch {
    return { ...defaults };
  }
}

export function outputDirectoryBinding(
  privateMode: boolean,
  savedDirectory: string,
  privateDirectory: string,
  setPrivateDirectory: (value: string) => void,
  persist: (changes: Pick<Preferences, "outputDirectory">) => void,
) {
  return privateMode
    ? { value: privateDirectory, onChange: setPrivateDirectory }
    : { value: savedDirectory, onChange: (outputDirectory: string) => persist({ outputDirectory }) };
}

export function updatePreferences(changes: Partial<Preferences>): Preferences {
  const next = { ...readPreferences(), ...changes };
  localStorage.setItem(key, JSON.stringify(next));
  return next;
}

export function saveMaskPreset(preset: MaskPreset): MaskPreset[] {
  const name = preset.name.trim();
  if (!name || !validRegions(preset.maskRegions) || !validRegions(preset.keepZones)) {
    throw new Error("Invalid mask preset");
  }
  const others = readPreferences().maskPresets.filter((item) => item.name !== name);
  return updatePreferences({ maskPresets: [...others, { ...preset, name }] }).maskPresets;
}

export function loadMaskPreset(name: string): MaskPreset | undefined {
  return readPreferences().maskPresets.find((item) => item.name === name);
}

export function deleteMaskPreset(name: string): MaskPreset[] {
  const maskPresets = readPreferences().maskPresets.filter((item) => item.name !== name);
  return updatePreferences({ maskPresets }).maskPresets;
}

export function sourceDirectory(path: string): string {
  const index = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  if (index < 0) return "";
  return path.slice(0, index === 0 || (index === 2 && path[1] === ":") ? index + 1 : index);
}
