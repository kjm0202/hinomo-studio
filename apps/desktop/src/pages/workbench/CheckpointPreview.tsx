import { useEffect, useRef, useState, type CSSProperties } from "react";
import { Button } from "@astryxdesign/core/Button";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { Icon } from "@astryxdesign/core/Icon";
import { HStack, StackItem, VStack } from "@astryxdesign/core/Layout";
import { Slider } from "@astryxdesign/core/Slider";
import { Text } from "@astryxdesign/core/Text";
import { ArrowPathIcon, PauseIcon, PlayIcon } from "@heroicons/react/24/outline";
import { playCheckpoint } from "../../lib/checkpointPlayback";
import { stageNames, useTranslation } from "../../lib/language";
import { extractPreviewFrame, formatDurationMs, probeMedia } from "../../lib/tauriBridge";
import type { CheckpointFile, MediaInfo } from "../../lib/types";

const mediaStyle: CSSProperties = {
  position: "absolute", inset: 0, width: "100%", height: "100%", objectFit: "contain",
};

type View = { mode: "still" | "play"; at: number };

export function CheckpointPreview({ file, onClose, openFolder }: {
  file: CheckpointFile;
  onClose: () => void;
  openFolder: (file: CheckpointFile) => void;
}) {
  const t = useTranslation();
  const video = useRef<HTMLVideoElement>(null);
  const snapshot = useRef<HTMLCanvasElement>(null);
  const displayedMs = useRef<number | null>(null);
  const scrubbing = useRef(false);
  const [info, setInfo] = useState<MediaInfo>();
  const [frame, setFrame] = useState("");
  const [position, setPosition] = useState(0);
  const [view, setView] = useState<View>();
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [showLoading, setShowLoading] = useState(false);
  const [ready, setReady] = useState(false);
  const playing = view?.mode === "play";
  const duration = Math.round((info?.duration_seconds ?? 0) * 1000);
  const frameMs = info?.frame_rate.numerator
    ? Math.max(1, 1000 * info.frame_rate.denominator / info.frame_rate.numerator) : 1;
  // Round once, after computing the frame index, so fractional rates don't drift.
  const frameTime = (ms: number) => Math.round(Math.round(ms / frameMs) * frameMs);
  const last = Math.max(0, frameTime(duration - frameMs));
  const atEnd = position >= last && last > 0;
  const totalTime = formatDurationMs(duration);
  const elapsedTime = formatDurationMs(position).padStart(totalTime.length, "\u2007");

  // Most seeks complete fast enough that a loading message would just flash.
  useEffect(() => {
    if (!loading) {
      setShowLoading(false);
      return;
    }
    const timer = window.setTimeout(() => setShowLoading(true), 160);
    return () => window.clearTimeout(timer);
  }, [loading]);

  useEffect(() => {
    let active = true;
    if (view?.mode === "play" && video.current) {
      const player = video.current;
      displayedMs.current = null;
      // currentTime can be between frames. FFmpeg would seek forward to the next one.
      const track = (_now: number, frame: VideoFrameCallbackMetadata) => {
        if (player !== video.current) return;
        displayedMs.current = frame.mediaTime * 1000;
        callback = player.requestVideoFrameCallback(track);
      };
      let callback = player.requestVideoFrameCallback?.(track);
      const stop = playCheckpoint(player, file, view.at, reason => {
        setLoading(false);
        setError(String(reason));
        setReady(false);
        setView({ mode: "still", at: view.at });
        setPosition(view.at);
      });
      return () => {
        player.cancelVideoFrameCallback?.(callback);
        stop?.();
      };
    }
    const load = async () => {
      if (!view) {
        const sample = await probeMedia(file.path, true);
        if (!active) return;
        setInfo(sample.media_info);
        setFrame(sample.preview_frame_data_url);
      } else {
        const sample = await extractPreviewFrame(file.path, view.at);
        if (active) setFrame(sample.data_url);
      }
    };
    void load().catch(e => { if (active) setError(String(e)); })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [file, view]);

  function show(mode: View["mode"], at: number) {
    const next = Math.min(last, Math.max(0, frameTime(at)));
    // Keep the last visible frame while the new stream or full-size still loads.
    const player = video.current;
    const canvas = snapshot.current;
    if (canvas && player && player.readyState >= 2 && player.videoWidth) {
      canvas.width = player.videoWidth;
      canvas.height = player.videoHeight;
      canvas.getContext("2d")?.drawImage(player, 0, 0);
    }
    scrubbing.current = false;
    setError("");
    setReady(false);
    setLoading(true);
    setPosition(next);
    setView({ mode, at: next });
  }

  function toggle() {
    if (!info) return;
    if (playing) {
      show("still", view.at + (displayedMs.current ?? (video.current?.currentTime ?? 0) * 1000));
    } else {
      show("play", atEnd ? 0 : position);
    }
  }

  return (
    <Dialog isOpen onOpenChange={open => { if (!open) onClose(); }} width="min(48rem, 92vw)" maxHeight="92dvh" padding={4}>
      <VStack gap={3} style={{ overflowWrap: "anywhere" }}>
        <DialogHeader title={t(stageNames[file.stage]) + " · " + t("browseFrame")} onOpenChange={onClose} />
        <Text type="supporting" color="secondary">{file.path.split(/[\\/]/).pop()}</Text>
        <Text type="supporting" hasTabularNumbers>
          {info ? `${info.width} × ${info.height} · ${info.video_codec.toUpperCase()} · ${formatDurationMs(duration)}` : "\u00a0"}
        </Text>
        <VStack style={{
          position: "relative", height: "min(48dvh, 26rem)", flexShrink: 0, overflow: "hidden",
          backgroundColor: "var(--color-background-surface)", borderRadius: "var(--radius-md)",
        }}>
          <canvas ref={snapshot} aria-hidden style={mediaStyle} />
          {frame && !ready && <img src={frame} alt={t("browseFrame")} style={mediaStyle} />}
          {playing && (
            <video key={view.at} ref={video} muted playsInline disablePictureInPicture aria-label={t("browseFrame")}
              style={{ ...mediaStyle, visibility: ready ? "visible" : "hidden" }}
              onPlaying={() => { setReady(true); setFrame(""); setLoading(false); }}
              onWaiting={() => setLoading(true)}
              onTimeUpdate={event => {
                const player = event.currentTarget;
                if (!scrubbing.current && player.readyState >= 2)
                  setPosition(Math.min(last, view.at + Math.round(player.currentTime * 1000)));
              }}
              onEnded={() => { if (!scrubbing.current) show("still", last); }}
            />
          )}
          {((loading && showLoading) || error) && (
            <HStack hAlign="center" vAlign="center" style={{ position: "absolute", inset: 0, pointerEvents: "none" }}>
              <VStack padding={3} style={{
                backgroundColor: "var(--color-background-surface)", borderRadius: "var(--radius-md)",
                maxWidth: "90%", maxHeight: "90%", overflow: "hidden",
              }}>
                <Text type="supporting">{error ? (info ? t("playbackFailed") + " " : "") + error : t("frameLoading")}</Text>
              </VStack>
            </HStack>
          )}
        </VStack>
        <HStack gap={3} vAlign="center">
          <Button label={t(playing ? "pauseVideo" : atEnd ? "replayVideo" : "playVideo")}
            isDisabled={!info} variant="primary" isIconOnly
            tooltip={t(playing ? "pauseVideo" : atEnd ? "replayVideo" : "playVideo")}
            icon={<Icon icon={playing ? PauseIcon : atEnd ? ArrowPathIcon : PlayIcon} size="sm" />}
            onClick={toggle} />
          <StackItem size="fill">
            <Slider label={t("frame")} isLabelHidden isDisabled={!info || !last}
              value={position} min={0} max={Math.max(1, last)} step={1} valueDisplay="none"
              onChange={(v: number | [number, number]) => {
                if (typeof v !== "number") return;
                scrubbing.current = true;
                video.current?.pause();
                setPosition(v);
              }}
              onChangeEnd={(v: number | [number, number]) => {
                if (typeof v === "number") show(playing && v < last ? "play" : "still", v);
              }} />
          </StackItem>
          <Text type="supporting" hasTabularNumbers style={{ whiteSpace: "nowrap" }}>{elapsedTime} / {totalTime}</Text>
        </HStack>
        <HStack gap={2} hAlign="end" wrap="wrap">
          <Button label={t("openEngineFolder")} onClick={() => openFolder(file)} />
          <Button label={t("checkpointClose")} variant="secondary" onClick={onClose} />
        </HStack>
      </VStack>
    </Dialog>
  );
}
