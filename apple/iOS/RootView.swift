import SwiftUI

struct RootView: View {
    @Bindable var model: Model

    var body: some View {
        Group {
            if model.hosts.isEmpty {
                WelcomeView(model: model)
            } else {
                NavigationStack(path: $model.path) {
                    HomeView(model: model)
                        .navigationDestination(for: SessionRef.self) { ref in
                            SessionScreen(model: model, ref: ref)
                        }
                }
            }
        }
        .fullScreenCover(isPresented: Binding(get: { model.showPair && !model.showComputers }, set: { model.showPair = $0 })) {
            PairView(model: model)
        }
        .background { Alerts(model: model) }
        .overlay(alignment: .top) {
            if let notice = model.notice {
                NoticeCapsule(notice: notice)
                    .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        .animation(.snappy, value: model.notice)
        .task(id: model.notice) {
            guard model.notice != nil else { return }
            try? await Task.sleep(for: .seconds(3))
            model.notice = nil
        }
        // Tokyo Night, dark (D336): the primary, secondary and tertiary
        // inks are the theme's, so text that names no colour is in them.
        .foregroundStyle(Theme.text, Theme.secondary, Theme.muted)
        .tint(Theme.accent)
        .background(Theme.background.ignoresSafeArea())
        .preferredColorScheme(.dark)
    }
}

struct NoticeCapsule: View {
    let notice: Toast

    var body: some View {
        Label {
            Text(notice.text)
                .foregroundStyle(Theme.text)
        } icon: {
            Image(systemName: "exclamationmark.circle")
                .foregroundStyle(Theme.needsYou)
        }
        .font(.system(size: 14))
        .padding(.vertical, 10)
        .padding(.horizontal, 16)
        .glassEffect(.regular.tint(Theme.raised.opacity(0.6)), in: Capsule())
        .padding(.horizontal, 25)
        .padding(.top, 8)
    }
}

extension View {
    func pairFailureAlert(_ model: Model, shown: Bool) -> some View {
        let failure = model.pairFailure
        return alert(
            failure?.title ?? .pairFailedTitle,
            isPresented: Binding(get: { shown && model.pairFailure != nil }, set: { if !$0 { model.pairFailure = nil } }),
            presenting: failure,
            actions: { _ in },
            message: { Text($0.message) }
        )
    }
}

extension PairFailure {
    var title: LocalizedStringResource {
        switch self {
        case .notALink: .pairNotALinkTitle
        case .unreachable: .pairUnreachableTitle
        case .refused: .pairRefusedTitle
        case .failed: .pairFailedTitle
        }
    }

    var message: LocalizedStringResource {
        switch self {
        case .notALink: .pairNotALinkMessage
        case .unreachable: .pairUnreachableMessage
        case .refused: .pairRefusedMessage
        case .failed: .pairFailedMessage
        }
    }
}
