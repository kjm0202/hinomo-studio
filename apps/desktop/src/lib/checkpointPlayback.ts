import { readCheckpointPlayback, startCheckpointPlayback, stopCheckpointPlayback } from "./tauriBridge";
import type { CheckpointFile } from "./types";

const mime = 'video/webm; codecs="vp8"';

// Each seek starts a new timeline at zero. Keep only a small window in the
// WebView and pull more bytes when playback advances, even for long videos.
export function playCheckpoint(
  video: HTMLVideoElement,
  file: CheckpointFile,
  startMs: number,
  onError: (error: unknown) => void,
) {
  if (!window.MediaSource?.isTypeSupported(mime)) {
    onError("WebM / VP8");
    return;
  }
  const media = new MediaSource();
  const url = URL.createObjectURL(media);
  let session: string | undefined;
  let buffer: SourceBuffer | undefined;
  let reading = false;
  let disposed = false;

  const stop = () => {
    if (session) void stopCheckpointPlayback(session).catch(() => {});
    session = undefined;
  };
  const dispose = () => {
    if (disposed) return;
    disposed = true;
    stop();
    media.removeEventListener("sourceopen", open);
    buffer?.removeEventListener("updateend", pump);
    buffer?.removeEventListener("error", decodeError);
    video.removeEventListener("timeupdate", pump);
    video.removeEventListener("error", decodeError);
    video.pause();
    video.removeAttribute("src");
    video.load();
    URL.revokeObjectURL(url);
  };
  function fail(error: unknown) {
    if (disposed) return;
    dispose();
    onError(error);
  }
  function decodeError() {
    fail(video.error?.message || "WebM / VP8");
  }
  async function pump() {
    if (disposed || !session || !buffer || reading || buffer.updating || media.readyState !== "open") return;
    reading = true;
    try {
      const ranges = buffer.buffered;
      const now = video.currentTime;
      if (ranges.length && now - ranges.start(0) > 12) {
        buffer.remove(0, now - 5);
        return;
      }
      if (ranges.length && ranges.end(ranges.length - 1) > now + 5) return;
      const bytes = await readCheckpointPlayback(session);
      if (disposed) return;
      if (bytes.byteLength === 0) {
        stop();
        media.endOfStream();
      } else {
        buffer.appendBuffer(bytes);
      }
    } catch (error) {
      fail(error);
    } finally {
      reading = false;
    }
  }
  async function open() {
    if (disposed) return;
    try {
      buffer = media.addSourceBuffer(mime);
      buffer.addEventListener("updateend", pump);
      buffer.addEventListener("error", decodeError);
      session = await startCheckpointPlayback(file, startMs);
      if (disposed) { stop(); return; }
      void pump();
    } catch (error) {
      fail(error);
    }
  }

  media.addEventListener("sourceopen", open, { once: true });
  video.addEventListener("timeupdate", pump);
  video.addEventListener("error", decodeError);
  video.src = url;
  void video.play().catch(fail);
  return dispose;
}
