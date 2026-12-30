// Check a short subtitle export against Hinomo's sidecar, without opening a window.
// xcrun swift scripts/check-macos-subtitles.swift video.mp4 video.ja.srt
import AVFoundation
import CoreVideo
import Foundation

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data(("Subtitle check failed: " + message + "\n").utf8))
    exit(1)
}

struct Cue {
    let start: Int
    let end: Int
    let text: String
}

func milliseconds(_ timestamp: String) -> Int {
    let parts = timestamp.split(whereSeparator: { $0 == ":" || $0 == "," })
    let fields = parts.compactMap { Int($0) }
    guard fields.count == 4, parts.count == 4, parts[0].count <= 3,
          fields[0] >= 0, (0..<60).contains(fields[1]), (0..<60).contains(fields[2]),
          (0..<1000).contains(fields[3]) else { fail("invalid SRT timestamp") }
    return ((fields[0] * 60 + fields[1]) * 60 + fields[2]) * 1000 + fields[3]
}

func readCues(_ path: String) throws -> [Cue] {
    let content = try String(contentsOfFile: path, encoding: .utf8)
        .replacingOccurrences(of: "\r\n", with: "\n")
        .trimmingCharacters(in: .whitespacesAndNewlines)
    guard !content.isEmpty else { fail("empty sidecar") }
    return content.components(separatedBy: "\n\n").map { block in
        let lines = block.components(separatedBy: "\n")
        guard lines.count >= 3 else { fail("invalid SRT block") }
        let times = lines[1].components(separatedBy: " --> ")
        guard times.count == 2 else { fail("invalid SRT interval") }
        let cue = Cue(start: milliseconds(times[0]), end: milliseconds(times[1]),
                      text: lines.dropFirst(2).joined(separator: "\n"))
        guard cue.start < cue.end, !cue.text.isEmpty else { fail("invalid cue") }
        return cue
    }
}

// Both delegates use the main queue. Store the actual presentation time rather than
// wall-clock delivery time, which can be earlier on a fast decoder.
final class Receiver: NSObject, AVPlayerItemLegibleOutputPushDelegate,
                      AVPlayerItemRenderedLegibleOutputPushDelegate {
    var texts: [Int: String] = [:]
    var rendered = Set<Int>()

    func legibleOutput(_ output: AVPlayerItemLegibleOutput,
                       didOutputAttributedStrings strings: [NSAttributedString],
                       nativeSampleBuffers nativeSamples: [Any], forItemTime time: CMTime) {
        guard time.isNumeric else { return }
        texts[Int((time.seconds * 1000).rounded())] = strings.map(\.string).joined(separator: "\n")
    }

    func renderedLegibleOutput(_ output: AVPlayerItemRenderedLegibleOutput,
                               didOutputRenderedCaptionImages images: [AVRenderedCaptionImage],
                               forItemTime time: CMTime) {
        guard time.isNumeric else { return }
        for image in images {
            let nonempty: Bool
            if #available(macOS 27.0, *) {
                let size = image.readOnlyPixelBuffer.size
                nonempty = size.width > 0 && size.height > 0
            } else {
                nonempty = CVPixelBufferGetWidth(image.pixelBuffer) > 0
                    && CVPixelBufferGetHeight(image.pixelBuffer) > 0
            }
            if nonempty { rendered.insert(Int((time.seconds * 1000).rounded())) }
        }
    }
}

guard (3...4).contains(CommandLine.arguments.count) else {
    fail("pass an MP4, its SRT and optionally a language code (default ja)")
}
let language = CommandLine.arguments.count == 4 ? CommandLine.arguments[3] : "ja"
let cues = try readCues(CommandLine.arguments[2])
let asset = AVURLAsset(url: URL(fileURLWithPath: CommandLine.arguments[1]))
guard let group = try await asset.loadMediaSelectionGroup(for: .legible),
      let option = group.options.first(where: { $0.extendedLanguageTag?.split(separator: "-").first.map(String.init) == language }),
      let video = try await asset.loadTracks(withMediaType: .video).first else {
    fail("missing selectable \(language) subtitles or video")
}
let duration = try await asset.load(.duration).seconds
let size = try await video.load(.naturalSize)
guard duration.isFinite, duration > 0, size.width > 0, size.height > 0 else {
    fail("invalid movie")
}
let receiver = Receiver()
let textOutput = AVPlayerItemLegibleOutput()
let imageOutput = AVPlayerItemRenderedLegibleOutput(videoDisplay: size)
let item = AVPlayerItem(asset: asset)
textOutput.setDelegate(receiver, queue: .main)
imageOutput.setDelegate(receiver, queue: .main)
item.add(textOutput)
item.add(imageOutput)
let player = AVPlayer()
player.isMuted = true
player.appliesMediaSelectionCriteriaAutomatically = false
player.replaceCurrentItem(with: item)
item.select(option, in: group)
player.play()
let deadline = ProcessInfo.processInfo.systemUptime + duration + 15
while ProcessInfo.processInfo.systemUptime < deadline {
    if item.status == .failed { fail("AVPlayer failed during playback") }
    if item.currentTime().seconds >= duration - 0.005 { break }
    try await Task.sleep(nanoseconds: 50_000_000)
}
player.pause()
guard item.currentTime().seconds >= duration - 0.005,
      item.currentMediaSelection.selectedMediaOption(in: group) == option else {
    fail("playback did not finish with the requested language")
}

let events = receiver.texts.keys.sorted()
let starts = events.filter { receiver.texts[$0]?.isEmpty == false }
guard starts == cues.map(\.start) else { fail("cue count or start times differ") }
let ends = Dictionary(uniqueKeysWithValues: zip(events, events.dropFirst()))
for (index, cue) in cues.enumerated() {
    guard receiver.texts[cue.start] == cue.text, receiver.rendered.contains(cue.start),
          (ends[cue.start] ?? Int((duration * 1000).rounded())) == cue.end else {
        fail("cue \(index + 1) text, end time or rendered image differs")
    }
}
print("AVPlayer rendered \(cues.count) \(language) cues matching the SRT text and timings.")
