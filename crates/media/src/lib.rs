use hinomo_core::domain::{ClipRange, PreviewSample, SourceMedia};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Output, Stdio},
    sync::{mpsc, Arc, OnceLock},
    thread,
    time::{Duration, Instant},
};
use thiserror::Error;

pub mod verify;
pub use verify::{DeepVerifyOptions, DeepVerifyReport, VerificationCheck, VerificationStatus};

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("invalid ffprobe JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("media has no usable video stream")]
    MissingVideo,
    #[error("media duration or frame rate is invalid")]
    InvalidTiming,
    #[error("Source Media and destination must be distinct and nonempty")]
    InvalidDestination,
    #[error("invalid Output Artifact: {0}")]
    InvalidArtifact(&'static str),
    #[error("{0:?} cannot encode {1:?}")]
    UnsupportedCodec(VideoBackend, VideoCodec),
    #[error("media tool failed with exit code {0:?}")]
    ToolFailed(Option<i32>),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameRate {
    pub numerator: u32,
    pub denominator: u32,
}

impl FrameRate {
    fn parse(value: &str) -> Option<Self> {
        let (numerator, denominator) = value.split_once('/')?;
        let rate = Self {
            numerator: numerator.parse().ok()?,
            denominator: denominator.parse().ok()?,
        };
        (rate.numerator > 0 && rate.denominator > 0).then_some(rate)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaInfo {
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    pub duration_seconds: f64,
    pub video_codec: String,
    pub audio_codecs: Vec<String>,
    #[serde(default)]
    pub subtitle_codecs: Vec<String>,
}

impl MediaInfo {
    pub fn require_audio(&self, required: bool) -> Result<(), MediaError> {
        if required && self.audio_codecs.is_empty() {
            return Err(MediaError::InvalidArtifact(
                "expected original audio stream",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct ProbeResponse {
    streams: Vec<ProbeStream>,
    format: Option<ProbeFormat>,
}

#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
}

#[derive(Deserialize)]
struct ProbeStream {
    codec_type: String,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    duration: Option<String>,
}

fn valid_duration(value: Option<&str>) -> Option<f64> {
    value
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
}

pub fn parse_ffprobe(json: &[u8]) -> Result<MediaInfo, MediaError> {
    let response: ProbeResponse = serde_json::from_slice(json)?;
    let video = response
        .streams
        .iter()
        .find(|stream| stream.codec_type == "video")
        .ok_or(MediaError::MissingVideo)?;
    let width = video
        .width
        .filter(|width| *width > 0)
        .ok_or(MediaError::MissingVideo)?;
    let height = video
        .height
        .filter(|height| *height > 0)
        .ok_or(MediaError::MissingVideo)?;
    let frame_rate = video
        .avg_frame_rate
        .as_deref()
        .and_then(FrameRate::parse)
        .or_else(|| video.r_frame_rate.as_deref().and_then(FrameRate::parse))
        .ok_or(MediaError::InvalidTiming)?;
    let duration_seconds = valid_duration(
        response
            .format
            .as_ref()
            .and_then(|format| format.duration.as_deref()),
    )
    .or_else(|| valid_duration(video.duration.as_deref()))
    .ok_or(MediaError::InvalidTiming)?;
    let video_codec = video
        .codec_name
        .clone()
        .filter(|codec| !codec.is_empty())
        .ok_or(MediaError::MissingVideo)?;
    let audio_codecs = response
        .streams
        .iter()
        .filter(|stream| stream.codec_type == "audio")
        .map(|stream| {
            stream
                .codec_name
                .clone()
                .filter(|codec| !codec.is_empty())
                .ok_or(MediaError::InvalidArtifact("audio codec missing"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let subtitle_codecs = response
        .streams
        .into_iter()
        .filter(|stream| stream.codec_type == "subtitle")
        .filter_map(|stream| stream.codec_name.filter(|codec| !codec.is_empty()))
        .collect::<Vec<_>>();
    Ok(MediaInfo {
        width,
        height,
        frame_rate,
        duration_seconds,
        video_codec,
        audio_codecs,
        subtitle_codecs,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl MediaCommand {
    /// VideoToolbox assigns a nominal duration to the last frame. The earlier
    /// samples have a next PTS, but the final sample needs the verified end of
    /// the video-only checkpoint. Both tracks use millisecond ticks here.
    pub fn keep_checkpoint_end(&mut self, end_ms: u64) {
        if end_ms > 0
            && self
                .args
                .windows(2)
                .any(|p| p == ["-video_track_timescale", "1000"])
        {
            let filter = format!(
                r"setts=pts=PTS:dts=DTS:duration=if(lte(NEXT_PTS\,0)\,max(1\,{end_ms}-PTS)\,DURATION)"
            );
            let output = self.args.len() - 1;
            self.args
                .splice(output..output, ["-bsf:v".into(), filter.into()]);
        }
    }

    pub fn output(&self) -> Result<Output, MediaError> {
        let output = hinomo_core::background_command(&self.program)
            .args(&self.args)
            .output()?;
        if !output.status.success() {
            return Err(MediaError::ToolFailed(output.status.code()));
        }
        Ok(output)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    #[default]
    Hevc,
    Av1,
    H264,
}

/// Compatibility name for callers of the original Windows API.
pub type NvencCodec = VideoCodec;

impl VideoCodec {
    pub fn codec_name(self) -> &'static str {
        match self {
            Self::Hevc => "hevc",
            Self::Av1 => "av1",
            Self::H264 => "h264",
        }
    }

    pub fn file_extension(self) -> &'static str {
        match self {
            Self::Hevc | Self::Av1 | Self::H264 => "mp4",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoBackend {
    Nvenc,
    VideoToolbox,
}

impl VideoBackend {
    pub fn native() -> Self {
        if cfg!(target_os = "macos") {
            Self::VideoToolbox
        } else {
            Self::Nvenc
        }
    }

    pub fn encoder(self, codec: VideoCodec) -> Result<&'static str, MediaError> {
        Ok(match (self, codec) {
            (Self::Nvenc, VideoCodec::H264) => "h264_nvenc",
            (Self::Nvenc, VideoCodec::Hevc) => "hevc_nvenc",
            (Self::Nvenc, VideoCodec::Av1) => "av1_nvenc",
            (Self::VideoToolbox, VideoCodec::H264) => "h264_videotoolbox",
            (Self::VideoToolbox, VideoCodec::Hevc) => "hevc_videotoolbox",
            (Self::VideoToolbox, VideoCodec::Av1) => {
                return Err(MediaError::UnsupportedCodec(self, codec))
            }
        })
    }

    fn encoder_options(self, codec: VideoCodec) -> Result<Vec<OsString>, MediaError> {
        let mut options = strings(["-c:v", self.encoder(codec)?]);
        if self == Self::VideoToolbox {
            // Never fall back to software.
            options.extend(strings(["-allow_sw", "0", "-q:v", "80"]));
            // Preserve irregular FFV1 timestamps instead of quantizing them to the nominal FPS.
            options.extend(strings([
                "-fps_mode:v",
                "passthrough",
                "-enc_time_base:v",
                "demux",
            ]));
            if codec == VideoCodec::H264 {
                options.extend(strings(["-profile:v", "high"]));
            } else if codec == VideoCodec::Hevc {
                options.extend(strings(["-tag:v", "hvc1"]));
            }
        }
        Ok(options)
    }

    fn output_options(
        self,
        codec: VideoCodec,
        source: &Path,
        destination: &Path,
    ) -> Result<Vec<OsString>, MediaError> {
        let mut options = self.encoder_options(codec)?;
        // FFV1 checkpoints use a 1 ms Matroska clock. Retain it for the MP4
        // track too so the last packet ends on the same tick (e.g. 24 fps).
        let has_ext = |path: &Path, ext: &str| {
            path.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case(ext))
        };
        if self == Self::VideoToolbox && has_ext(source, "mkv") && has_ext(destination, "mp4") {
            options.extend(strings(["-video_track_timescale", "1000"]));
        }
        Ok(options)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaToolsSource {
    SystemPath,
    Bundled,
    Managed,
    Missing,
}

#[derive(Debug, Clone)]
pub struct MediaTools {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    video_backend: VideoBackend,
    codecs: Arc<OnceLock<Vec<VideoCodec>>>,
}

impl Default for MediaTools {
    fn default() -> Self {
        #[cfg(target_os = "macos")]
        if let Some(dir) = configured_ffmpeg_dir() {
            return Self::new(dir.join("ffmpeg"), dir.join("ffprobe"));
        }
        Self::new("ffmpeg", "ffprobe")
    }
}

#[cfg(target_os = "macos")]
fn configured_ffmpeg_dir() -> Option<PathBuf> {
    std::env::var_os("HINOMO_FFMPEG_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
}

impl MediaTools {
    pub fn new(ffmpeg: impl Into<PathBuf>, ffprobe: impl Into<PathBuf>) -> Self {
        Self {
            ffmpeg: ffmpeg.into(),
            ffprobe: ffprobe.into(),
            video_backend: VideoBackend::native(),
            codecs: Arc::default(),
        }
    }

    pub fn video_backend(&self) -> VideoBackend {
        self.video_backend
    }

    /// Probe actual MP4 output instead of trusting an advertised encoder or decoder.
    /// Clones of the same tool pair share the result. Re-discovery starts a fresh check.
    pub fn supported_codecs(&self) -> &[VideoCodec] {
        self.codecs.get_or_init(|| match self.video_backend {
            VideoBackend::Nvenc => vec![VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1],
            VideoBackend::VideoToolbox => [VideoCodec::H264, VideoCodec::Hevc]
                .into_iter()
                .filter(|codec| self.can_encode(*codec))
                .collect(),
        })
    }

    fn can_encode(&self, codec: VideoCodec) -> bool {
        let Ok(options) = self.video_backend.encoder_options(codec) else {
            return false;
        };
        let mut command = hinomo_core::background_command(&self.ffmpeg);
        command
            .args([
                "-v",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "color=size=256x144:rate=30",
                "-frames:v",
                "2",
                "-pix_fmt",
                "yuv420p",
            ])
            .args(options)
            .args([
                "-movflags",
                "frag_keyframe+empty_moov",
                "-f",
                "mp4",
                "pipe:1",
            ]);
        bounded_output(&mut command).is_some_and(|bytes| {
            bytes.get(4..8) == Some(b"ftyp") && bytes.windows(4).any(|tag| tag == b"mdat")
        })
    }

    pub fn ffmpeg_path(&self) -> &Path {
        &self.ffmpeg
    }

    pub fn ffprobe_path(&self) -> &Path {
        &self.ffprobe
    }

    pub fn bin_dir(&self) -> Option<&Path> {
        let parent = self.ffmpeg.parent()?;
        if parent.as_os_str().is_empty() {
            None
        } else {
            Some(parent)
        }
    }

    pub fn probe_version(&self) -> Option<String> {
        let version = tool_version(&self.ffmpeg, "ffmpeg")?;
        self.has_valid_ffprobe().then_some(version)
    }

    pub fn has_valid_ffprobe(&self) -> bool {
        tool_version(&self.ffprobe, "ffprobe").is_some()
    }

    pub fn discover(
        app_dir: Option<&Path>,
        data_dir: Option<&Path>,
    ) -> Option<(Self, MediaToolsSource)> {
        Self::discover_verified(app_dir, data_dir).map(|(tools, source, _)| (tools, source))
    }

    pub fn discover_verified(
        app_dir: Option<&Path>,
        data_dir: Option<&Path>,
    ) -> Option<(Self, MediaToolsSource, String)> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::env::split_paths(&path);
        #[cfg(target_os = "macos")]
        if let Some(directory) = configured_ffmpeg_dir() {
            // An explicit tool selection must not silently mix unrelated Homebrew versions.
            return Self::discover_in(std::iter::once(directory), None, None);
        }
        #[cfg(target_os = "macos")]
        let dirs = dirs.filter(|dir| dir.is_absolute()).chain([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]);
        Self::discover_in(dirs, app_dir, data_dir)
    }

    /// Resolve a pair from the caller's search paths and managed locations.
    /// Unlike `discover_verified`, this does not add host-specific search paths
    /// or read an explicit FFmpeg override from the current environment.
    pub fn discover_in(
        paths: impl Iterator<Item = PathBuf>,
        app_dir: Option<&Path>,
        data_dir: Option<&Path>,
    ) -> Option<(Self, MediaToolsSource, String)> {
        let paths: Vec<_> = paths.filter(|dir| !dir.as_os_str().is_empty()).collect();
        let mut system = paths
            .iter()
            .cloned()
            .map(|dir| (dir, MediaToolsSource::SystemPath));
        let verify = |(dir, source): (PathBuf, MediaToolsSource)| {
            let (ffmpeg, ffprobe) = pair_in_dir(&dir)?;
            let tools = Self::new(ffmpeg, ffprobe);
            let version = tools.probe_version()?;
            Some((tools, source, version))
        };
        system
            .find_map(verify)
            .or_else(|| split_path_pair(&paths))
            .or_else(|| fallback_directories(app_dir, data_dir).find_map(verify))
    }

    pub fn probe_command(&self, path: &Path) -> MediaCommand {
        let mut args = strings([
            "-v",
            "error",
            "-show_streams",
            "-show_format",
            "-of",
            "json",
        ]);
        args.push(path.as_os_str().into());
        MediaCommand {
            program: self.ffprobe.clone(),
            args,
        }
    }

    pub fn probe(&self, path: &Path) -> Result<MediaInfo, MediaError> {
        if path.as_os_str().is_empty() {
            return Err(MediaError::InvalidDestination);
        }
        let output = self.probe_command(path).output()?;
        parse_ffprobe(&output.stdout)
    }

    pub fn confirms_missing_video(&self, path: &Path, data_dir: Option<&Path>) -> bool {
        let system_path = std::env::var_os("PATH").unwrap_or_default();
        let app = std::env::current_exe().ok();
        let fallback = fallback_directories(app.as_deref().and_then(Path::parent), data_dir);
        let dirs = std::env::split_paths(&system_path)
            .filter(|dir| !dir.as_os_str().is_empty())
            .chain(fallback.map(|(dir, _)| dir));
        let mut seen = HashSet::new();
        if let Ok(selected) = self.ffprobe.canonicalize() {
            seen.insert(selected);
        }
        for dir in dirs {
            let probe = dir.join(tool_binary_names().1);
            if !probe.is_file()
                || !seen.insert(probe.canonicalize().unwrap_or_else(|_| probe.clone()))
            {
                continue;
            }
            let candidate = Self::new(&self.ffmpeg, probe);
            if candidate.has_valid_ffprobe()
                && !matches!(candidate.probe(path), Err(MediaError::MissingVideo))
            {
                return false;
            }
        }
        true
    }

    pub fn extract_frame_command(
        &self,
        source: &Path,
        timestamp_ms: u64,
        destination: &Path,
    ) -> Result<MediaCommand, MediaError> {
        if source == destination
            || source.as_os_str().is_empty()
            || destination.as_os_str().is_empty()
        {
            return Err(MediaError::InvalidDestination);
        }
        let mut args = strings(["-hide_banner", "-loglevel", "error", "-nostdin", "-n"]);
        if timestamp_ms > 0 {
            args.extend(strings(["-ss", &seconds(timestamp_ms)]));
        }
        args.push("-i".into());
        args.push(source.as_os_str().into());
        args.extend(strings(["-frames:v", "1", "-c:v", "png"]));
        args.push(destination.as_os_str().into());
        Ok(MediaCommand {
            program: self.ffmpeg.clone(),
            args,
        })
    }

    pub fn frame_png_command(
        &self,
        source: &Path,
        seek_ms: u64,
    ) -> Result<MediaCommand, MediaError> {
        self.preview_frame_png_command(source, seek_ms, 0)
    }

    pub fn preview_frame_png_command(
        &self,
        source: &Path,
        seek_ms: u64,
        skip_frames: usize,
    ) -> Result<MediaCommand, MediaError> {
        if source.as_os_str().is_empty() {
            return Err(MediaError::InvalidDestination);
        }
        let mut args = strings(["-hide_banner", "-loglevel", "error", "-nostdin"]);
        if seek_ms > 0 {
            args.extend(strings(["-ss", &seconds(seek_ms)]));
        }
        args.push("-i".into());
        args.push(source.as_os_str().into());
        if skip_frames > 0 {
            args.extend(strings(["-vf", &format!("trim=start_frame={skip_frames}")]));
        }
        args.extend(strings([
            "-frames:v",
            "1",
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "-",
        ]));
        Ok(MediaCommand {
            program: self.ffmpeg.clone(),
            args,
        })
    }

    pub fn extract_frame_png(
        &self,
        source: &Path,
        timestamp_ms: u64,
    ) -> Result<Vec<u8>, MediaError> {
        let run = |seek_ms| -> Result<Vec<u8>, MediaError> {
            Ok(self.frame_png_command(source, seek_ms)?.output()?.stdout)
        };
        let bytes = run(timestamp_ms)?;
        let bytes = if bytes.is_empty() && timestamp_ms > 0 {
            run(0)?
        } else {
            bytes
        };
        Self::validate_frame_png(bytes)
    }

    pub fn validate_frame_png(bytes: Vec<u8>) -> Result<Vec<u8>, MediaError> {
        const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
        if !bytes.starts_with(PNG_SIGNATURE) {
            return Err(MediaError::InvalidArtifact("extracted frame is not a PNG"));
        }
        Ok(bytes)
    }

    pub fn extract_preview_clip(
        &self,
        source: &SourceMedia,
        sample: PreviewSample,
        destination: &Path,
    ) -> Result<MediaInfo, MediaError> {
        self.preview_command(source, sample, destination)?
            .output()?;
        self.probe(destination)
    }

    pub fn clip_range_command(
        &self,
        source: &SourceMedia,
        range: ClipRange,
        destination: &Path,
    ) -> Result<MediaCommand, MediaError> {
        self.encode_command(source.path(), destination, Some(range), None)
    }

    pub fn checkpoint_command(
        &self,
        source: &Path,
        destination: &Path,
    ) -> Result<MediaCommand, MediaError> {
        self.encode_command(source, destination, None, None)
    }

    pub fn preview_command(
        &self,
        source: &SourceMedia,
        sample: PreviewSample,
        destination: &Path,
    ) -> Result<MediaCommand, MediaError> {
        self.clip_range_command(source, sample.range(), destination)
    }

    pub fn final_encode_command(
        &self,
        source: &Path,
        destination: &Path,
        codec: VideoCodec,
    ) -> Result<MediaCommand, MediaError> {
        self.encode_command(source, destination, None, Some(codec))
    }

    pub fn extract_audio_for_stt_command(
        &self,
        source: &Path,
        clip_range: Option<ClipRange>,
        destination: &Path,
    ) -> Result<MediaCommand, MediaError> {
        if source == destination
            || source.as_os_str().is_empty()
            || destination.as_os_str().is_empty()
        {
            return Err(MediaError::InvalidDestination);
        }
        let mut args = strings(["-hide_banner", "-loglevel", "error", "-nostdin", "-n"]);
        if let Some(range) = clip_range {
            args.extend(strings([
                "-ss",
                &seconds(range.start_ms()),
                "-t",
                &seconds(range.duration_ms()),
            ]));
        }
        args.push("-i".into());
        args.push(source.as_os_str().into());
        args.extend(strings([
            "-vn",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-c:a",
            "pcm_s16le",
        ]));
        args.push(destination.as_os_str().into());
        Ok(MediaCommand {
            program: self.ffmpeg.clone(),
            args,
        })
    }

    pub fn final_encode_with_audio_command(
        &self,
        video_source: &Path,
        audio_source: &Path,
        clip_range: Option<ClipRange>,
        destination: &Path,
        codec: VideoCodec,
    ) -> Result<MediaCommand, MediaError> {
        self.final_encode_with_audio_and_subtitles_command(
            video_source,
            audio_source,
            clip_range,
            None,
            None,
            destination,
            codec,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn final_encode_with_audio_and_subtitles_command(
        &self,
        video_source: &Path,
        audio_source: &Path,
        clip_range: Option<ClipRange>,
        subtitle_path: Option<&Path>,
        subtitle_language: Option<&str>,
        destination: &Path,
        codec: VideoCodec,
    ) -> Result<MediaCommand, MediaError> {
        if video_source == destination
            || audio_source == destination
            || subtitle_path.is_some_and(|path| path == destination || path.as_os_str().is_empty())
            || video_source.as_os_str().is_empty()
            || audio_source.as_os_str().is_empty()
            || destination.as_os_str().is_empty()
        {
            return Err(MediaError::InvalidDestination);
        }
        let subtitle_codec = if subtitle_path.is_some() {
            let ext = destination
                .extension()
                .and_then(|value| value.to_str())
                .map(str::to_ascii_lowercase);
            match ext.as_deref() {
                Some("mp4") => Some("mov_text"),
                Some("mkv") => Some("srt"),
                _ => return Err(MediaError::InvalidDestination),
            }
        } else {
            None
        };
        let mut args = strings(["-hide_banner", "-loglevel", "error", "-nostdin", "-n", "-i"]);
        args.push(video_source.as_os_str().into());
        if let Some(range) = clip_range {
            args.extend(strings([
                "-ss",
                &seconds(range.start_ms()),
                "-t",
                &seconds(range.duration_ms()),
            ]));
        }
        args.push("-i".into());
        args.push(audio_source.as_os_str().into());
        if let Some(subtitle) = subtitle_path {
            args.push("-i".into());
            args.push(subtitle.as_os_str().into());
        }
        args.extend(strings(["-map", "0:v:0", "-map", "1:a?"]));
        args.extend(
            self.video_backend
                .output_options(codec, video_source, destination)?,
        );
        args.extend(strings(["-pix_fmt", "yuv420p", "-c:a", "copy"]));
        if let Some(sub_codec) = subtitle_codec {
            args.extend(strings(["-map", "2:s:0", "-c:s", sub_codec]));
            if let Some(lang) = subtitle_language
                .map(iso_639_2_language)
                .filter(|value| !value.is_empty())
            {
                args.extend(strings(["-metadata:s:s:0", &format!("language={lang}")]));
            }
        }
        args.push(destination.as_os_str().into());
        Ok(MediaCommand {
            program: self.ffmpeg.clone(),
            args,
        })
    }

    fn encode_command(
        &self,
        source: &Path,
        destination: &Path,
        range: Option<ClipRange>,
        codec: Option<VideoCodec>,
    ) -> Result<MediaCommand, MediaError> {
        if source == destination
            || source.as_os_str().is_empty()
            || destination.as_os_str().is_empty()
        {
            return Err(MediaError::InvalidDestination);
        }
        let mut args = strings(["-hide_banner", "-loglevel", "error", "-nostdin", "-n", "-i"]);
        args.push(source.as_os_str().into());
        if let Some(range) = range {
            args.extend(strings([
                "-ss",
                &seconds(range.start_ms()),
                "-t",
                &seconds(range.duration_ms()),
            ]));
        }
        args.extend(strings(["-map", "0:v:0", "-map", "0:a?"]));
        if let Some(codec) = codec {
            args.extend(
                self.video_backend
                    .output_options(codec, source, destination)?,
            );
            if self.video_backend == VideoBackend::VideoToolbox {
                args.extend(strings(["-pix_fmt", "yuv420p"]));
            }
        } else {
            args.extend(strings(["-c:v", "ffv1"]));
        }
        args.extend(strings(["-c:a", "copy"]));
        if codec.is_none() {
            args.extend(strings(["-level", "3", "-g", "1", "-slicecrc", "1"]));
        }
        args.push(destination.as_os_str().into());
        Ok(MediaCommand {
            program: self.ffmpeg.clone(),
            args,
        })
    }

    pub fn verify_artifact(
        &self,
        path: &Path,
        expected: &ArtifactExpectation,
    ) -> Result<MediaInfo, MediaError> {
        let metadata = fs::metadata(path)?;
        if !metadata.is_file() || metadata.len() == 0 {
            return Err(MediaError::InvalidArtifact("not a nonempty file"));
        }
        let info = parse_ffprobe(&self.probe_command(path).output()?.stdout)?;
        expected.validate(&info)?;
        Ok(info)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ArtifactExpectation {
    pub dimensions: Option<(u32, u32)>,
    pub video_codec: Option<String>,
    pub audio_codecs: Option<Vec<String>>,
    pub duration_ms: Option<(u64, u64)>,
}

impl ArtifactExpectation {
    pub fn validate(&self, info: &MediaInfo) -> Result<(), MediaError> {
        if self
            .dimensions
            .is_some_and(|dimensions| dimensions != (info.width, info.height))
        {
            return Err(MediaError::InvalidArtifact("unexpected dimensions"));
        }
        if self
            .video_codec
            .as_ref()
            .is_some_and(|codec| codec != &info.video_codec)
        {
            return Err(MediaError::InvalidArtifact("unexpected video codec"));
        }
        if self
            .audio_codecs
            .as_ref()
            .is_some_and(|codecs| codecs != &info.audio_codecs)
        {
            return Err(MediaError::InvalidArtifact("unexpected audio codecs"));
        }
        if let Some((duration_ms, tolerance_ms)) = self.duration_ms {
            if (info.duration_seconds * 1000.0 - duration_ms as f64).abs() > tolerance_ms as f64 {
                return Err(MediaError::InvalidArtifact("unexpected duration"));
            }
        }
        Ok(())
    }
}

fn seconds(ms: u64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

fn iso_639_2_language(code: &str) -> String {
    let trimmed = code.trim().to_ascii_lowercase();
    let base = trimmed.split(['-', '_']).next().unwrap_or("");
    match base {
        "ja" | "jpn" => "jpn".into(),
        "ko" | "kor" => "kor".into(),
        "en" | "eng" => "eng".into(),
        "zh" | "zho" | "chi" => "zho".into(),
        "fr" | "fra" | "fre" => "fra".into(),
        "de" | "deu" | "ger" => "deu".into(),
        "es" | "spa" => "spa".into(),
        other if !other.is_empty() && other.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            other.to_owned()
        }
        _ => String::new(),
    }
}

fn strings<const N: usize>(values: [&str; N]) -> Vec<OsString> {
    values.into_iter().map(OsString::from).collect()
}

fn fallback_directories<'a>(
    app_dir: Option<&'a Path>,
    data_dir: Option<&Path>,
) -> impl Iterator<Item = (PathBuf, MediaToolsSource)> + 'a {
    let bundled = app_dir.into_iter().flat_map(|dir| {
        ["tools/ffmpeg/bin", "tools/ffmpeg", "ffmpeg/bin", "ffmpeg"]
            .map(|rel| (dir.join(rel), MediaToolsSource::Bundled))
    });
    let managed = data_dir.map(|dir| (dir.join("tools/ffmpeg/bin"), MediaToolsSource::Managed));
    bundled.chain(managed)
}

fn bounded_output(command: &mut std::process::Command) -> Option<Vec<u8>> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (sender, receiver) = mpsc::channel();
    let reader = thread::Builder::new().spawn(move || {
        let mut bytes = Vec::new();
        if stdout.take(64 * 1024).read_to_end(&mut bytes).is_ok() {
            let _ = sender.send(bytes);
        }
    });
    let status = loop {
        if reader.is_err() || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    receiver
        .recv_timeout(deadline.checked_duration_since(Instant::now())?)
        .ok()
}

fn tool_version(program: &Path, tool: &str) -> Option<String> {
    let bytes = bounded_output(hinomo_core::background_command(program).arg("-version"))?;
    let output = String::from_utf8_lossy(&bytes);
    let line = output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let mut tokens = line.split_whitespace();
    (tokens.next()?.eq_ignore_ascii_case(tool) && tokens.next()?.eq_ignore_ascii_case("version"))
        .then(|| line.to_owned())
}

fn tool_binary_names() -> (&'static str, &'static str) {
    if cfg!(windows) {
        ("ffmpeg.exe", "ffprobe.exe")
    } else {
        ("ffmpeg", "ffprobe")
    }
}

fn pair_in_dir(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let (ffmpeg_name, ffprobe_name) = tool_binary_names();
    let ffmpeg = dir.join(ffmpeg_name);
    let ffprobe = dir.join(ffprobe_name);
    (ffmpeg.is_file() && ffprobe.is_file()).then_some((ffmpeg, ffprobe))
}

fn split_path_pair(paths: &[PathBuf]) -> Option<(MediaTools, MediaToolsSource, String)> {
    let (ff, fp) = tool_binary_names();
    for dir in paths {
        let ffmpeg = dir.join(ff);
        if !ffmpeg.is_file() {
            continue;
        }
        for other in paths.iter().filter(|other| *other != dir) {
            let ffprobe = other.join(fp);
            if ffprobe.is_file() {
                let tools = MediaTools::new(&ffmpeg, ffprobe);
                if let Some(version) = tools.probe_version() {
                    return Some((tools, MediaToolsSource::SystemPath, version));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROBE: &[u8] = br#"{"streams":[{"codec_type":"video","codec_name":"h264","width":1920,"height":1080,"avg_frame_rate":"30000/1001"},{"codec_type":"audio","codec_name":"aac"}],"format":{"duration":"2.002"}}"#;

    #[test]
    fn ffprobe_parser_preserves_fractional_fps_and_audio() {
        let info = parse_ffprobe(PROBE).unwrap();
        assert_eq!((info.width, info.height), (1920, 1080));
        assert_eq!(
            info.frame_rate,
            FrameRate {
                numerator: 30000,
                denominator: 1001
            }
        );
        assert_eq!(info.duration_seconds, 2.002);
        assert_eq!(info.audio_codecs, ["aac"]);
        assert!(parse_ffprobe(br#"{"streams":[],"format":{}}"#).is_err());
    }

    #[test]
    fn videotoolbox_never_allows_software_encoding_and_uses_mp4_tags() {
        let backend = VideoBackend::VideoToolbox;
        assert_eq!(serde_json::to_value(backend).unwrap(), "video_toolbox");
        for (codec, encoder, extra) in [
            (
                VideoCodec::H264,
                "h264_videotoolbox",
                ["-profile:v", "high"],
            ),
            (VideoCodec::Hevc, "hevc_videotoolbox", ["-tag:v", "hvc1"]),
        ] {
            let args = backend.encoder_options(codec).unwrap();
            assert!(args.windows(2).any(|pair| pair == ["-c:v", encoder]));
            assert!(args.windows(2).any(|pair| pair == ["-allow_sw", "0"]));
            assert!(args
                .windows(2)
                .any(|pair| pair == ["-fps_mode:v", "passthrough"]));
            assert!(args
                .windows(2)
                .any(|pair| pair == ["-enc_time_base:v", "demux"]));
            assert!(args.windows(2).any(|pair| pair == extra));
            assert_eq!(args.iter().filter(|arg| *arg == "-c:v").count(), 1);
        }
    }

    #[test]
    fn videotoolbox_muxes_japanese_text_without_changing_video_or_audio_encoders() {
        let tools = MediaTools {
            video_backend: VideoBackend::VideoToolbox,
            ..MediaTools::default()
        };
        // A serialized Windows job must fail before FFmpeg gets a chance to pick a default.
        assert!(matches!(
            tools.final_encode_command(
                Path::new("restored.mkv"),
                Path::new("output.mp4"),
                VideoCodec::Av1,
            ),
            Err(MediaError::UnsupportedCodec(
                VideoBackend::VideoToolbox,
                VideoCodec::Av1
            ))
        ));
        for codec in [VideoCodec::H264, VideoCodec::Hevc] {
            let args = tools
                .final_encode_with_audio_and_subtitles_command(
                    Path::new("restored.mkv"),
                    Path::new("source.mp4"),
                    None,
                    Some(Path::new("일본어 자막.ja.srt")),
                    Some("ja"),
                    Path::new("output.mp4"),
                    codec,
                )
                .unwrap()
                .args;
            for pair in [
                ["-i", "일본어 자막.ja.srt"],
                ["-map", "2:s:0"],
                ["-c:s", "mov_text"],
                ["-metadata:s:s:0", "language=jpn"],
                ["-c:a", "copy"],
                ["-c:v", VideoBackend::VideoToolbox.encoder(codec).unwrap()],
                ["-allow_sw", "0"],
                ["-video_track_timescale", "1000"],
            ] {
                assert!(args.windows(2).any(|chunk| chunk == pair), "{pair:?}");
            }
            assert_eq!(args.iter().filter(|a| *a == "-c:v").count(), 1);
        }
    }

    #[test]
    fn only_videotoolbox_checkpoint_exports_set_the_mp4_clock() {
        for (backend, source, destination, set_clock) in [
            (VideoBackend::VideoToolbox, "a.MKV", "b.MP4", true),
            (VideoBackend::VideoToolbox, "a.mp4", "b.mp4", false),
            (VideoBackend::VideoToolbox, "a.mkv", "b.mkv", false),
            (VideoBackend::Nvenc, "a.mkv", "b.mp4", false),
        ] {
            let args = backend
                .output_options(VideoCodec::H264, Path::new(source), Path::new(destination))
                .unwrap();
            assert_eq!(
                args.iter().any(|arg| arg == "-video_track_timescale"),
                set_clock
            );
        }
    }

    #[test]
    fn clip_checkpoint_and_preview_use_lossless_encoding_without_overwriting() {
        let tools = MediaTools::default();
        let source = SourceMedia::new("source media.mp4").unwrap();
        let range = ClipRange::new(1500, 3500).unwrap();
        let clip = tools
            .clip_range_command(&source, range, Path::new("checkpoint.mkv"))
            .unwrap();
        let args: Vec<_> = clip.args.iter().map(|arg| arg.to_str().unwrap()).collect();
        assert!(args.windows(2).any(|pair| pair == ["-ss", "1.500"]));
        assert!(args.windows(2).any(|pair| pair == ["-t", "2.000"]));
        assert!(args.windows(2).any(|pair| pair == ["-c:v", "ffv1"]));
        assert!(args.windows(2).any(|pair| pair == ["-c:a", "copy"]));
        assert!(args.contains(&"-n"));
        assert!(args.contains(&"source media.mp4"));
        assert!(tools
            .checkpoint_command(source.path(), source.path())
            .is_err());
        let checkpoint = tools
            .checkpoint_command(source.path(), Path::new("checkpoint.mkv"))
            .unwrap();
        assert!(!checkpoint.args.contains(&OsString::from("-ss")));
        assert_eq!(
            tools
                .preview_command(
                    &source,
                    PreviewSample::new(range).unwrap(),
                    Path::new("checkpoint.mkv")
                )
                .unwrap(),
            clip
        );
    }

    #[test]
    fn final_encode_uses_the_selected_nvenc_codec_and_audio_passthrough() {
        for codec in [NvencCodec::Hevc, NvencCodec::Av1, NvencCodec::H264] {
            let command = MediaTools {
                video_backend: VideoBackend::Nvenc,
                ..MediaTools::default()
            }
            .final_encode_command(Path::new("checkpoint.mkv"), Path::new("output.mp4"), codec)
            .unwrap();
            let args: Vec<_> = command
                .args
                .iter()
                .map(|arg| arg.to_str().unwrap())
                .collect();
            assert!(args
                .windows(2)
                .any(|pair| pair == ["-c:v", VideoBackend::Nvenc.encoder(codec).unwrap()]));
            assert!(args.windows(2).any(|pair| pair == ["-c:a", "copy"]));
        }
        assert_eq!(NvencCodec::default(), NvencCodec::Hevc);
    }

    #[test]
    fn final_encode_with_audio_and_frame_extract_commands_protect_sources() {
        let tools = MediaTools::default();
        let video = Path::new("processed.mkv");
        let audio = Path::new("source.mp4");
        let dest = Path::new("final.mp4");
        let range = ClipRange::new(1000, 3500).unwrap();

        assert!(tools
            .final_encode_with_audio_command(video, audio, Some(range), audio, NvencCodec::Hevc)
            .is_err());
        assert!(tools
            .final_encode_with_audio_command(video, audio, Some(range), video, NvencCodec::Hevc)
            .is_err());

        let cmd = tools
            .final_encode_with_audio_command(video, audio, Some(range), dest, NvencCodec::Hevc)
            .unwrap();
        let args: Vec<_> = cmd.args.iter().map(|arg| arg.to_str().unwrap()).collect();
        assert!(args.windows(2).any(|pair| pair == ["-ss", "1.000"]));
        assert!(args.windows(2).any(|pair| pair == ["-t", "2.500"]));
        assert!(args.windows(2).any(|pair| pair == ["-map", "0:v:0"]));
        assert!(args.windows(2).any(|pair| pair == ["-map", "1:a?"]));
        assert!(args.windows(2).any(|pair| pair
            == [
                "-c:v",
                tools.video_backend().encoder(VideoCodec::Hevc).unwrap()
            ]));
        assert!(args.windows(2).any(|pair| pair == ["-pix_fmt", "yuv420p"]));
        assert!(args.windows(2).any(|pair| pair == ["-c:a", "copy"]));

        let frame = tools
            .extract_frame_command(audio, 1250, Path::new("frame.png"))
            .unwrap();
        let frame_args: Vec<_> = frame.args.iter().map(|arg| arg.to_str().unwrap()).collect();
        assert!(frame_args.windows(2).any(|pair| pair == ["-ss", "1.250"]));
        assert!(frame_args.windows(2).any(|pair| pair == ["-frames:v", "1"]));
        assert!(tools.extract_frame_command(audio, 0, audio).is_err());

        let wav = Path::new("stt.wav");
        let stt_cmd = tools
            .extract_audio_for_stt_command(audio, Some(range), wav)
            .unwrap();
        let stt_args: Vec<_> = stt_cmd
            .args
            .iter()
            .map(|arg| arg.to_str().unwrap())
            .collect();
        assert!(stt_args.windows(2).any(|pair| pair == ["-ss", "1.000"]));
        assert!(stt_args.windows(2).any(|pair| pair == ["-t", "2.500"]));
        assert!(stt_args.windows(2).any(|pair| pair == ["-ac", "1"]));
        assert!(stt_args.windows(2).any(|pair| pair == ["-ar", "16000"]));
        assert!(stt_args
            .windows(2)
            .any(|pair| pair == ["-c:a", "pcm_s16le"]));
        assert!(tools
            .extract_audio_for_stt_command(audio, None, audio)
            .is_err());

        let srt = Path::new("subs.srt");
        let mp4_sub = tools
            .final_encode_with_audio_and_subtitles_command(
                video,
                audio,
                Some(range),
                Some(srt),
                Some("ko"),
                Path::new("out.mp4"),
                NvencCodec::Hevc,
            )
            .unwrap();
        let mp4_args: Vec<_> = mp4_sub
            .args
            .iter()
            .map(|arg| arg.to_str().unwrap())
            .collect();
        assert!(mp4_args.windows(2).any(|pair| pair == ["-map", "2:s:0"]));
        assert!(mp4_args.windows(2).any(|pair| pair == ["-c:s", "mov_text"]));
        assert!(mp4_args
            .windows(2)
            .any(|pair| pair == ["-metadata:s:s:0", "language=kor"]));

        let mkv_sub = tools
            .final_encode_with_audio_and_subtitles_command(
                video,
                audio,
                None,
                Some(srt),
                Some("ja"),
                Path::new("out.mkv"),
                NvencCodec::Hevc,
            )
            .unwrap();
        let mkv_args: Vec<_> = mkv_sub
            .args
            .iter()
            .map(|arg| arg.to_str().unwrap())
            .collect();
        assert!(mkv_args.windows(2).any(|pair| pair == ["-c:s", "srt"]));
        assert!(mkv_args
            .windows(2)
            .any(|pair| pair == ["-metadata:s:s:0", "language=jpn"]));
        assert!(tools
            .final_encode_with_audio_and_subtitles_command(
                video,
                audio,
                None,
                Some(srt),
                Some("ko"),
                Path::new("out.avi"),
                NvencCodec::Hevc,
            )
            .is_err());
        assert!(tools
            .final_encode_with_audio_and_subtitles_command(
                video,
                audio,
                None,
                Some(srt),
                Some("ko"),
                srt,
                NvencCodec::Hevc,
            )
            .is_err());
    }

    fn version_fixture(name: &str, cases: &[&str]) -> (PathBuf, Vec<PathBuf>) {
        let root =
            std::env::temp_dir().join(format!("hinomo-versions-{name}-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let stub = root.join("stub.rs");
        fs::write(
            &stub,
            r#"
fn main() {
    let path = std::env::current_exe().unwrap();
    let tool = path.file_stem().unwrap().to_str().unwrap();
    match path.parent().unwrap().file_name().unwrap().to_str().unwrap() {
        "wrong" => println!("ffmpeg version wrong"),
        "empty" => {},
        "bad-ffmpeg" if tool == "ffmpeg" => println!("ffmpeg versionless 7.0"),
        "bad-ffprobe" if tool == "ffprobe" => println!("ffprobe versionless 7.0"),
        "hang" => {
            println!("{} version hanging", tool);
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
        _ => println!("\n  {} VERSION valid", tool.to_uppercase()),
    }
}
"#,
        )
        .unwrap();
        let result = hinomo_core::background_command("rustc")
            .arg(stub)
            .arg("--out-dir")
            .arg(&root)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let exe = root.join(format!("stub{}", std::env::consts::EXE_SUFFIX));
        let (ff, fp) = tool_binary_names();
        let paths = cases
            .iter()
            .map(|name| {
                let dir = root.join(name);
                fs::create_dir_all(&dir).unwrap();
                for binary in [ff, fp] {
                    fs::copy(&exe, dir.join(binary)).unwrap();
                }
                dir
            })
            .collect();
        (root, paths)
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn explicit_ffmpeg_folder_never_falls_through_to_a_managed_pair() {
        const CHILD: &str = "HINOMO_FFMPEG_TEST_DATA";
        if let Some(data) = std::env::var_os(CHILD) {
            let data = PathBuf::from(data);
            assert!(MediaTools::discover_verified(None, Some(&data)).is_none());
            assert!(MediaTools::discover_in(std::iter::empty(), None, Some(&data)).is_some());
            return;
        }
        let (root, paths) = version_fixture("explicit", &["empty", "valid"]);
        fs::create_dir_all(root.join("tools/ffmpeg")).unwrap();
        fs::rename(&paths[1], root.join("tools/ffmpeg/bin")).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("explicit_ffmpeg_folder_never_falls_through_to_a_managed_pair")
            .env(CHILD, &root)
            .env("HINOMO_FFMPEG_DIR", &paths[0])
            .status()
            .unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(status.success());
    }

    #[test]
    fn discovery_rejects_wrong_empty_and_hanging_versions() {
        let (root, paths) = version_fixture("invalid", &["wrong", "empty", "hang", "valid"]);
        let (ff, fp) = tool_binary_names();
        let start = Instant::now();
        let (tools, source, version) =
            MediaTools::discover_in(paths.clone().into_iter(), None, None).unwrap();
        assert_eq!(source, MediaToolsSource::SystemPath);
        assert_eq!(tools.bin_dir(), Some(paths[3].as_path()));
        assert_eq!(version, "FFMPEG VERSION valid");
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(MediaTools::new(paths[3].join(ff), paths[1].join(fp))
            .probe_version()
            .is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn discovery_rejects_versionless_for_both_tools() {
        let (root, paths) = version_fixture(
            "versionless",
            &["bad-ffmpeg", "bad-ffprobe", "valid", "probe-only"],
        );
        for invalid in &paths[..2] {
            let candidates = [invalid.clone(), paths[2].clone()];
            let (tools, _, _) =
                MediaTools::discover_in(candidates.into_iter(), None, None).unwrap();
            assert_eq!(tools.bin_dir(), Some(paths[2].as_path()));
        }
        let (ff, fp) = tool_binary_names();
        fs::remove_file(paths[2].join(fp)).unwrap();
        fs::remove_file(paths[3].join(ff)).unwrap();
        let (tools, _, _) =
            MediaTools::discover_in(paths[2..].iter().cloned(), None, None).unwrap();
        assert_eq!(tools.ffmpeg_path(), paths[2].join(ff));
        assert_eq!(tools.ffprobe_path(), paths[3].join(fp));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn discovery_skips_broken_path_and_bundled_pairs() {
        let (system, _) = MediaTools::discover(None, None).unwrap();
        let dir = std::env::temp_dir().join(format!("hinomo-fallback-{}", std::process::id()));
        let broken = dir.join("tools/ffmpeg/bin");
        let data = dir.join("data");
        let managed = data.join("tools/ffmpeg/bin");
        fs::create_dir_all(&broken).unwrap();
        fs::create_dir_all(&managed).unwrap();
        let (ff, fp) = tool_binary_names();
        fs::write(broken.join(ff), b"broken").unwrap();
        fs::write(broken.join(fp), b"broken").unwrap();
        let paths = [
            broken.clone(),
            system.ffmpeg_path().parent().unwrap().to_path_buf(),
            system.ffprobe_path().parent().unwrap().to_path_buf(),
        ];
        let (tools, source, _) =
            MediaTools::discover_in(paths.into_iter(), Some(&dir), Some(&data)).unwrap();
        assert_eq!(source, MediaToolsSource::SystemPath);
        assert_eq!(tools.ffmpeg_path(), system.ffmpeg_path());
        assert_eq!(tools.ffprobe_path(), system.ffprobe_path());
        for (source, name) in [(system.ffmpeg_path(), ff), (system.ffprobe_path(), fp)] {
            let source = source.canonicalize().unwrap();
            let target = managed.join(name);
            if fs::hard_link(&source, &target).is_err() {
                fs::copy(source, target).unwrap();
            }
        }
        let (tools, source, _) =
            MediaTools::discover_in([broken].into_iter(), Some(&dir), Some(&data)).unwrap();
        assert_eq!(source, MediaToolsSource::Managed);
        assert_eq!(tools.bin_dir(), Some(managed.as_path()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pair_in_dir_and_bin_dir_detect_local_tools() {
        let dir =
            std::env::temp_dir().join(format!("hinomo-media-discover-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let bin = dir.join("tools").join("ffmpeg").join("bin");
        fs::create_dir_all(&bin).unwrap();
        let (ff_name, fp_name) = tool_binary_names();
        fs::write(bin.join(ff_name), b"").unwrap();
        assert!(pair_in_dir(&bin).is_none());
        fs::write(bin.join(fp_name), b"").unwrap();
        let (ff, fp) = pair_in_dir(&bin).unwrap();
        let tools = MediaTools::new(ff, fp);
        assert_eq!(tools.bin_dir(), Some(bin.as_path()));
        assert_eq!(MediaTools::default().bin_dir(), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
