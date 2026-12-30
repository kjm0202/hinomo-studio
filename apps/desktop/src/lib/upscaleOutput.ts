import type { OutputSize, UpscaleFactor } from "./types";

type CustomSize = { width: string; height: string; lockAspect: boolean };
export type UpscaleOutput = UpscaleFactor | CustomSize;

// Match the engine's 4:2:0 rounding, including half-way cases such as 854 × 1.5.
const even = (value: number) => Math.max(2, 2 * Math.round(value / 2));

export function fitsUpscale(size: OutputSize, source: OutputSize, factor: 2 | 4) {
  return size.width <= source.width * factor && size.height <= source.height * factor;
}

export function editSize(
  draft: CustomSize, source: OutputSize | null, axis: keyof OutputSize, value: string
): CustomSize {
  const next = { ...draft, [axis]: value };
  if (draft.lockAspect && source && /^\d+$/.test(value) && Number(value) > 0) {
    const other = axis === "width" ? "height" : "width";
    next[other] = String(even(Number(value) * source[other] / source[axis]));
  }
  return next;
}

export function resolveUpscaleOutput(draft: UpscaleOutput, source: OutputSize | null) {
  if (typeof draft === "number") {
    const size = source && {
      width: even(source.width * draft),
      height: even(source.height * draft),
    };
    // Send the multiplier so each file in a batch uses its own dimensions.
    return {
      params: { scale: draft }, size, error: null, changesAspect: false,
      nativeScale: draft <= 2 ? 2 : 4, usesLanczos: draft === 1.5 || draft === 3,
    };
  }
  const size = { width: Number(draft.width), height: Number(draft.height) };
  const invalid = [draft.width, draft.height].some(value =>
    !/^\d+$/.test(value) || Number(value) <= 0 || Number(value) > 0xffffffff || Number(value) % 2 !== 0
  );
  const nativeScale = source && (fitsUpscale(size, source, 2) ? 2 : 4);
  const error = invalid ? "invalidOutputSize" as const
    : source && !fitsUpscale(size, source, 4) ? "outputTooLarge" as const : null;
  return {
    params: { output_size: size }, size, error, nativeScale,
    usesLanczos: source && nativeScale &&
      (size.width !== source.width * nativeScale || size.height !== source.height * nativeScale),
    changesAspect: source &&
      Math.abs(size.width * source.height - size.height * source.width) > Math.max(source.width, source.height),
  };
}
