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
