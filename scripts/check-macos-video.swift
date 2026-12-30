// Run with xcrun swift scripts/check-macos-video.swift [movie.mp4 ...].
// This checks the device separately from Hinomo's FFmpeg hardware encode probe.
import AVFoundation
import Foundation
import VideoToolbox

let codecs = [
    ("H.264", kCMVideoCodecType_H264),
    ("HEVC", kCMVideoCodecType_HEVC)
]
let required = [kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder: true] as CFDictionary
for (label, codec) in codecs {
    var session: VTCompressionSession?
    let status = VTCompressionSessionCreate(
        allocator: nil, width: 1280, height: 720, codecType: codec,
        encoderSpecification: required, imageBufferAttributes: nil,
        compressedDataAllocator: nil, outputCallback: nil, refcon: nil,
        compressionSessionOut: &session
    )
    print(label, "hardware decode", VTIsHardwareDecodeSupported(codec),
          "hardware encode session", status == noErr && session != nil, "OSStatus", status)
    if let session { VTCompressionSessionInvalidate(session) }
}

for filename in CommandLine.arguments.dropFirst() {
    do {
        let movie = AVURLAsset(url: URL(fileURLWithPath: filename))
        guard try await movie.load(.isPlayable),
              let video = try await movie.loadTracks(withMediaType: .video).first else {
            print("AVFoundation could not play the input")
            exit(1)
        }
        let range = try await video.load(.timeRange)
        let interval = try await video.load(.minFrameDuration)
        let end = interval.isNumeric && interval.seconds > 0 ? range.end - interval : range.start
        let generator = AVAssetImageGenerator(asset: movie)
        generator.appliesPreferredTrackTransform = true
        let first = try await generator.image(at: range.start)
        let last = try await generator.image(at: max(range.start, end))
        print("AVFoundation playable", first.image.width, "x", first.image.height,
              "duration", range.duration.seconds, "sample times", first.actualTime.seconds, last.actualTime.seconds)
    } catch {
        print("AVFoundation failed to decode a sample", error.localizedDescription)
        exit(1)
    }
}
