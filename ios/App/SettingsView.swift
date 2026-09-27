import SwiftUI

struct SettingsView: View {
    @Bindable var model: Model

    var body: some View {
        List {
            Section {
                ForEach(NotifyMode.allCases, id: \.self) { mode in
                    Button { model.notify = mode } label: {
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(mode.title)
                                    .font(.system(size: 17))
                                Text(mode.detail)
                                    .font(.system(size: 13))
                                    .foregroundStyle(Palette.secondary)
                            }
                            Spacer(minLength: 8)
                            Image(systemName: "checkmark")
                                .font(.system(size: 17, weight: .semibold))
                                .foregroundStyle(Palette.link)
                                .opacity(model.notify == mode ? 1 : 0)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(model.notify == mode ? .isSelected : [])
                    .accessibilityIdentifier("notify-\(mode.rawValue)")
                }
            } header: {
                Text(.notifyMe)
            } footer: {
                Text(.notifyFooter)
            }
            Section {
                LabeledContent {
                    Text(verbatim: appVersion)
                } label: {
                    Text(.version)
                }
            } footer: {
                Text(.versionFooter)
            }
        }
        .navigationTitle(Text(.settings))
        .navigationBarTitleDisplayMode(.large)
    }
}

extension NotifyMode {
    var title: LocalizedStringResource {
        switch self {
        case .done: .notifyModeDone
        case .waiting: .notifyModeWaiting
        case .never: .notifyModeNever
        }
    }

    var detail: LocalizedStringResource {
        switch self {
        case .done: .notifyModeDoneDetail
        case .waiting: .notifyModeWaitingDetail
        case .never: .notifyModeNeverDetail
        }
    }
}

var appVersion: String {
    Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""
}
