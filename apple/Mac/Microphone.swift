import Accelerate
import AVFoundation

func microphone(level: (@Sendable (Float) -> Void)? = nil, feed: @escaping @Sendable (Data) -> Void) -> (() -> Void)? {
    let engine = AVAudioEngine()
    let input = engine.inputNode
    if var device = Microphone.device, let unit = input.audioUnit {
        AudioUnitSetProperty(unit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0, &device, UInt32(MemoryLayout<AudioDeviceID>.size))
    }
    let format = input.outputFormat(forBus: 0)
    guard format.sampleRate > 0,
          let target = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000, channels: 1, interleaved: true),
          let converter = AVAudioConverter(from: format, to: target)
    else { return nil }
    let chunks = Chunks()
    input.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in
        if let level, let samples = buffer.floatChannelData?[0] {
            var rms: Float = 0
            vDSP_rmsqv(samples, 1, &rms, vDSP_Length(buffer.frameLength))
            level(rms)
        }
        let capacity = AVAudioFrameCount(Double(buffer.frameLength) * target.sampleRate / format.sampleRate) + 32
        guard let converted = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity) else { return }
        var given = false
        converter.convert(to: converted, error: nil) { _, status in
            if given {
                status.pointee = .noDataNow
                return nil
            }
            given = true
            status.pointee = .haveData
            return buffer
        }
        guard let samples = converted.int16ChannelData?[0] else { return }
        for chunk in chunks.add(Data(bytes: samples, count: Int(converted.frameLength) * 2)) {
            feed(chunk)
        }
    }
    guard (try? engine.start()) != nil else {
        input.removeTap(onBus: 0)
        return nil
    }
    return {
        input.removeTap(onBus: 0)
        engine.stop()
        if let rest = chunks.rest() {
            feed(rest)
        }
    }
}
