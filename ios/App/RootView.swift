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
                            TerminalScreen(model: model, ref: ref)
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
        .background(Palette.ground)
        .tint(Palette.link)
    }
}

struct NoticeCapsule: View {
    let notice: Notice

    var body: some View {
        Label {
            Text(notice.text)
        } icon: {
            Image(systemName: "exclamationmark.circle")
                .foregroundStyle(Palette.waiting)
        }
        .font(.system(size: 14))
        .padding(.vertical, 10)
        .padding(.horizontal, 16)
        .background(Palette.raised, in: Capsule())
        .shadow(color: .black.opacity(0.45), radius: 10, y: 6)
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
