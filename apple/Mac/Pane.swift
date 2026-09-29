import Foundation

enum Axis: String, Codable, Hashable {
    case across
    case down
}

indirect enum Pane: Codable, Hashable {
    case session(UInt64)
    case split(Axis, [Pane])

    var sessions: [UInt64] {
        switch self {
        case .session(let id): [id]
        case .split(_, let parts): parts.flatMap(\.sessions)
        }
    }

    func contains(_ session: UInt64) -> Bool {
        sessions.contains(session)
    }

    func splitting(_ target: UInt64, with added: UInt64, _ axis: Axis) -> Pane {
        switch self {
        case .session(target): .split(axis, [self, .session(added)])
        case .session: self
        case .split(let along, let parts) where along == axis && parts.contains(.session(target)):
            .split(along, parts.flatMap { $0 == .session(target) ? [$0, .session(added)] : [$0] })
        case .split(let along, let parts): .split(along, parts.map { $0.splitting(target, with: added, axis) })
        }
    }

    func removing(_ session: UInt64) -> Pane? {
        guard case .split(let axis, let parts) = self else { return self == .session(session) ? nil : self }
        let rest = parts.compactMap { $0.removing(session) }
        return switch rest.count {
        case 0: nil
        case 1: rest[0]
        default: .split(axis, rest.flatMap { part in
            if case .split(axis, let inner) = part { inner } else { [part] }
        })
        }
    }

    func replacing(_ old: UInt64, with new: UInt64) -> Pane {
        switch self {
        case .session(old): .session(new)
        case .session: self
        case .split(let axis, let parts): .split(axis, parts.map { $0.replacing(old, with: new) })
        }
    }
}
