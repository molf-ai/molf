import Foundation

enum Notice: Equatable {
    case sessionGone
    case failed
    case inputRejected
    case selectionMoved
    case nothingHeard
    case dictationTargetGone
    case noApiKey
    case voiceOff
    case tooLong
    case speechRefused
    case speechFailed
    case paired
    case remoteDisabled
    case noAddress

    init?(code: String) {
        switch code {
        case "": return nil
        case "no_such_session": self = .sessionGone
        case "failed": self = .failed
        case "stale": self = .selectionMoved
        case "voice_nothing_heard": self = .nothingHeard
        case "voice_terminal_gone": self = .dictationTargetGone
        case "voice_no_api_key": self = .noApiKey
        case "voice_disabled": self = .voiceOff
        case "voice_too_long": self = .tooLong
        case "voice_refused": self = .speechRefused
        case "voice_failed": self = .speechFailed
        case "device_paired": self = .paired
        case "remote_disabled": self = .remoteDisabled
        case "no_address": self = .noAddress
        default: self = .inputRejected
        }
    }

    var text: LocalizedStringResource {
        switch self {
        case .sessionGone: .noticeSessionGone
        case .failed: .noticeFailed
        case .inputRejected: .noticeInputRejected
        case .selectionMoved: .noticeSelectionMoved
        case .nothingHeard: .noticeNothingHeard
        case .dictationTargetGone: .noticeDictationTargetGone
        case .noApiKey: .noticeNoApiKey
        case .voiceOff: .noticeVoiceOff
        case .tooLong: .noticeTooLong
        case .speechRefused: .noticeSpeechRefused
        case .speechFailed: .noticeSpeechFailed
        case .paired: .noticePaired
        case .remoteDisabled: .noticeRemoteDisabled
        case .noAddress: .noticeNoAddress
        }
    }
}
