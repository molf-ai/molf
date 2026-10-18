import Foundation

/// What the capsule at the top of the screen says: something the core
/// reports did not happen (its `Notice`, D91), or something the app itself
/// found. The core decides what happened; the words are the app's.
enum Toast: Equatable {
    case core(Notice)
    case failed
    case speechFailed

    var text: LocalizedStringResource {
        switch self {
        case .failed: .noticeFailed
        case .speechFailed: .noticeSpeechFailed
        case .core(let notice):
            switch notice {
            case .inputRejected: .noticeInputRejected
            case .noSuchSession: .noticeSessionGone
            case .selectionMoved: .noticeSelectionMoved
            case .copyFailed: .noticeCopyFailed
            case .renameRefused: .noticeRenameRefused
            case .pinRefused: .noticePinRefused
            case .spawnFailed: .noticeSpawnFailed
            case .voiceNothingHeard: .noticeNothingHeard
            case .voiceTerminalGone: .noticeDictationTargetGone
            case .voiceNoApiKey: .noticeNoApiKey
            case .voiceDisabled: .noticeVoiceOff
            case .voiceTooLong: .noticeTooLong
            case .voiceRefused: .noticeSpeechRefused
            case .voiceFailed: .noticeSpeechFailed
            case .accountRefused: .noticeAccountRefused
            }
        }
    }
}
