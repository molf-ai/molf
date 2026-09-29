import AVFoundation
import Foundation

final class Chunks: @unchecked Sendable {
    static let size = 3200
    private var pending = Data()

    func add(_ data: Data) -> [Data] {
        pending.append(data)
        var ready: [Data] = []
        while pending.count >= Chunks.size {
            ready.append(pending.prefix(Chunks.size))
            pending.removeFirst(Chunks.size)
        }
        return ready
    }

    func rest() -> Data? {
        defer { pending = Data() }
        return pending.isEmpty ? nil : pending
    }
}

typealias Record = (@escaping @Sendable (Data) -> Void) -> (() -> Void)?

func microphone(feed: @escaping @Sendable (Data) -> Void) -> (() -> Void)? {
    let engine = AVAudioEngine()
    let audio = AVAudioSession.sharedInstance()
    guard (try? audio.setCategory(.record, mode: .measurement)) != nil, (try? audio.setActive(true)) != nil else { return nil }
    let input = engine.inputNode
    let format = input.outputFormat(forBus: 0)
    guard format.sampleRate > 0,
          let target = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000, channels: 1, interleaved: true),
          let converter = AVAudioConverter(from: format, to: target)
    else { return nil }
    let chunks = Chunks()
    input.installTap(onBus: 0, bufferSize: 4096, format: format) { buffer, _ in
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
        try? audio.setActive(false, options: .notifyOthersOnDeactivation)
    }
}

func recording(_ file: URL) -> Record {
    { feed in
        guard let pcm = try? Data(contentsOf: file) else { return nil }
        let timer = DispatchSource.makeTimerSource(queue: DispatchQueue(label: "molf.dictation"))
        var offset = 0
        timer.schedule(deadline: .now(), repeating: .milliseconds(100))
        timer.setEventHandler {
            guard offset < pcm.count else { return }
            let end = min(offset + Chunks.size, pcm.count)
            feed(pcm.subdata(in: offset..<end))
            offset = end
        }
        timer.resume()
        return { timer.cancel() }
    }
}
