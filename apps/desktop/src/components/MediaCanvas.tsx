import { useTranslation } from "../lib/language";
import {
  useRef,
  useState,
  type CSSProperties,
  type PointerEvent,
} from "react";
import { Card } from "@astryxdesign/core/Card";
import { Center } from "@astryxdesign/core/Center";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { Icon } from "@astryxdesign/core/Icon";
import { HStack, Stack, VStack } from "@astryxdesign/core/Layout";
import { Slider } from "@astryxdesign/core/Slider";
import { Text } from "@astryxdesign/core/Text";
import { FilmIcon } from "@heroicons/react/24/outline";
import type { NormalizedMaskRegion, PreviewFramePair } from "../lib/types";
import { formatDurationMs } from "../lib/tauriBridge";

const MIN_REGION_SIZE = 0.01;

const canvasStyles: Record<string, CSSProperties> = {
  viewportCard: {
    position: "relative",
    overflow: "hidden",
    backgroundColor: "var(--color-background-surface)",
  },
  mediaStage: {
    position: "relative",
    width: "100%",
    userSelect: "none",
  },
  frameImage: {
    display: "block",
    width: "100%",
    height: "auto",
    pointerEvents: "none",
    userSelect: "none",
  },
  afterLayer: {
    position: "absolute",
    inset: 0,
    width: "100%",
    height: "100%",
    objectFit: "contain",
    pointerEvents: "none",
    userSelect: "none",
  },
  overlaySvg: {
    position: "absolute",
    inset: 0,
    width: "100%",
    height: "100%",
    cursor: "crosshair",
    touchAction: "none",
  },
  splitGuideSvg: {
    position: "absolute",
    inset: 0,
    width: "100%",
    height: "100%",
    pointerEvents: "none",
  },
  emptyCenter: {
    minHeight: "var(--spacing-10)",
    paddingBlock: "var(--spacing-10)",
  },
};

function clamp01(value: number): number {
  return Math.min(1, Math.max(0, value));
}

function round4(value: number): number {
  return Math.round(value * 10000) / 10000;
}

export function buildNormalizedMaskRegion(
  origin: [number, number],
  current: [number, number]
): NormalizedMaskRegion {
  const x = round4(clamp01(Math.min(origin[0], current[0])));
  const y = round4(clamp01(Math.min(origin[1], current[1])));
  const rawW = clamp01(Math.abs(current[0] - origin[0]));
  const rawH = clamp01(Math.abs(current[1] - origin[1]));
  const maxW = Math.max(0, Math.round((1 - x) * 10000) / 10000);
  const maxH = Math.max(0, Math.round((1 - y) * 10000) / 10000);
  let w = round4(Math.min(rawW, maxW));
  let h = round4(Math.min(rawH, maxH));
  if (x + w > 1) {
    w = Math.max(0, Math.floor((1 - x) * 10000) / 10000);
  }
  if (y + h > 1) {
    h = Math.max(0, Math.floor((1 - y) * 10000) / 10000);
  }
  return [x, y, w, h];
}

interface MaskEditorCanvasProps {
  readOnly?: boolean;
  frameDataUrl: string | null;
  maskRegions: NormalizedMaskRegion[];
  keepZones: NormalizedMaskRegion[];
  keepMode: boolean;
  selectedRegionIndex: number | null;
  onAddRegion: (region: NormalizedMaskRegion) => void;
  onSelectRegion: (index: number | null) => void;
}

export function MaskEditorCanvas({
  readOnly = false,
  frameDataUrl,
  maskRegions,
  keepZones,
  keepMode,
  selectedRegionIndex,
  onAddRegion,
  onSelectRegion,
}: MaskEditorCanvasProps) {
  const t = useTranslation();
  const svgRef = useRef<SVGSVGElement | null>(null);
  const [dragOrigin, setDragOrigin] = useState<[number, number] | null>(null);
  const [dragCurrent, setDragCurrent] = useState<[number, number] | null>(null);

  const normalizedPoint = (
    event: PointerEvent<SVGSVGElement>
  ): [number, number] | null => {
    const svg = svgRef.current;
    if (!svg) return null;
    const rect = svg.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return null;
    return [
      clamp01((event.clientX - rect.left) / rect.width),
      clamp01((event.clientY - rect.top) / rect.height),
    ];
  };

  const handlePointerDown = (event: PointerEvent<SVGSVGElement>) => {
    if (event.button !== 0) return;
    const point = normalizedPoint(event);
    if (!point) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    setDragOrigin(point);
    setDragCurrent(point);
  };

  const handlePointerMove = (event: PointerEvent<SVGSVGElement>) => {
    if (!dragOrigin) return;
    const point = normalizedPoint(event);
    if (point) {
      setDragCurrent(point);
    }
  };

  const handlePointerUp = (event: PointerEvent<SVGSVGElement>) => {
    if (!dragOrigin || !dragCurrent) {
      setDragOrigin(null);
      setDragCurrent(null);
      return;
    }
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    const [x, y, w, h] = buildNormalizedMaskRegion(dragOrigin, normalizedPoint(event) ?? dragCurrent);
    setDragOrigin(null);
    setDragCurrent(null);
    if (w >= MIN_REGION_SIZE && h >= MIN_REGION_SIZE && x + w <= 1 && y + h <= 1) {
      onAddRegion([x, y, w, h]);
    }
  };

  const draftRect: NormalizedMaskRegion | null =
    dragOrigin && dragCurrent
      ? [
          Math.min(dragOrigin[0], dragCurrent[0]),
          Math.min(dragOrigin[1], dragCurrent[1]),
          Math.abs(dragCurrent[0] - dragOrigin[0]),
          Math.abs(dragCurrent[1] - dragOrigin[1]),
        ]
      : null;

  if (!frameDataUrl) {
    return (
      <Card variant="muted" padding={6}>
        <Center style={canvasStyles.emptyCenter}>
          <EmptyState
            title={t("noVideo")}
            description={t("loadVideo")}
            icon={<Icon icon={FilmIcon} size="lg" color="secondary" />}
          />
        </Center>
      </Card>
    );
  }

  return (
    <VStack gap={2}>
      <Card padding={0} style={canvasStyles.viewportCard}>
        <Stack direction="vertical" style={canvasStyles.mediaStage}>
          <img
            src={frameDataUrl}
            alt={t("frameImage")}
            style={canvasStyles.frameImage}
          />
          {!readOnly && <svg
            ref={svgRef}
            viewBox="0 0 1 1"
            preserveAspectRatio="none"
            style={canvasStyles.overlaySvg}
            onPointerDown={handlePointerDown}
            onPointerMove={handlePointerMove}
            onPointerUp={handlePointerUp}
            onPointerCancel={() => {
              setDragOrigin(null);
              setDragCurrent(null);
            }}
          >
            {[maskRegions, keepZones].map((regions, group) => {
              const isKeep = group === 1;
              const active = keepMode === isKeep;
              const color = isKeep ? "var(--color-success)" : "var(--color-error)";
              return regions.map(([x, y, w, h], index) => {
                const selected = active && selectedRegionIndex === index;
                return (
                  <rect
                    key={group + "-" + index}
                    x={x}
                    y={y}
                    width={w}
                    height={h}
                    vectorEffect="non-scaling-stroke"
                    fill={color}
                    fillOpacity={selected ? 0.32 : 0.16}
                    stroke={color}
                    strokeDasharray={isKeep ? "5 3" : undefined}
                    strokeWidth={selected ? 3 : 2}
                    pointerEvents={active ? "auto" : "none"}
                    onClick={() => onSelectRegion(index)}
                  />
                );
              });
            })}
            {draftRect && (
              <rect
                x={draftRect[0]}
                y={draftRect[1]}
                width={draftRect[2]}
                height={draftRect[3]}
                vectorEffect="non-scaling-stroke"
                fill="var(--color-warning)"
                fillOpacity={0.2}
                stroke="var(--color-warning)"
                strokeDasharray="4 2"
                strokeWidth={2}
              />
            )}
          </svg>}
        </Stack>
      </Card>
      {!readOnly && <Text type="supporting" color="secondary">
        {t(keepMode ? "keep" : "mask")} · {t("draw")}
      </Text>}
    </VStack>
  );
}

interface SplitCompareCanvasProps {
  frames: PreviewFramePair[];
  frameIndex: number;
  splitPercent: number;
  onFrameIndexChange: (index: number) => void;
  onSplitPercentChange: (percent: number) => void;
}

export function SplitCompareCanvas({
  frames,
  frameIndex,
  splitPercent,
  onFrameIndexChange,
  onSplitPercentChange,
}: SplitCompareCanvasProps) {
  const t = useTranslation();
  const current = frames[Math.min(frameIndex, Math.max(0, frames.length - 1))];

  if (!current) {
    return (
      <Card variant="muted" padding={6}>
        <Center style={canvasStyles.emptyCenter}>
          <EmptyState
            title={t("noPreview")}
            description={t("preview")}
            icon={<Icon icon={FilmIcon} size="lg" color="secondary" />}
          />
        </Center>
      </Card>
    );
  }

  const afterClipStyle: CSSProperties = {
    ...canvasStyles.afterLayer,
    clipPath: `inset(0 ${100 - splitPercent}% 0 0)`,
  };
  const dividerX = splitPercent / 100;

  return (
    <VStack gap={3}>
      <HStack hAlign="between" vAlign="center">
        <HStack gap={2} vAlign="center">
          <Text>{t("after")}</Text>
          <Text>{t("before")}</Text>
        </HStack>
        <Text type="supporting" color="secondary">
          {t("frame")} {formatDurationMs(current.timestamp_ms)} ({frameIndex + 1} /{" "}
          {frames.length})
        </Text>
      </HStack>

      <Card padding={0} style={canvasStyles.viewportCard}>
        <Stack direction="vertical" style={canvasStyles.mediaStage}>
          <img
            src={current.before_data_url}
            alt={t("before")}
            style={canvasStyles.frameImage}
          />
          <img
            src={current.after_data_url}
            alt={t("after")}
            style={afterClipStyle}
          />
          <svg
            viewBox="0 0 1 1"
            preserveAspectRatio="none"
            style={canvasStyles.splitGuideSvg}
          >
            <line
              x1={dividerX}
              y1={0}
              x2={dividerX}
              y2={1}
              vectorEffect="non-scaling-stroke"
              stroke="var(--color-accent)"
              strokeWidth={2}
            />
          </svg>
        </Stack>
      </Card>

      <Slider
        label={t("split")}
        value={splitPercent}
        min={0}
        max={100}
        step={1}
        valueDisplay="text"
        formatValue={(val) => val + "% " + t("after")}
        onChange={(val: number | [number, number]) => {
          if (typeof val === "number") {
            onSplitPercentChange(val);
          }
        }}
      />

      {frames.length > 1 && (
        <Slider
          label={t("previewFrame")}
          value={frameIndex}
          min={0}
          max={frames.length - 1}
          step={1}
          valueDisplay="text"
          formatValue={(idx) =>
            frames[idx] ? formatDurationMs(frames[idx].timestamp_ms) : `${idx}`
          }
          onChange={(val: number | [number, number]) => {
            if (typeof val === "number") {
              onFrameIndexChange(val);
            }
          }}
        />
      )}
    </VStack>
  );
}
