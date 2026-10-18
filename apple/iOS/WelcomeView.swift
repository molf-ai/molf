import SwiftUI
import UIKit

struct WelcomeView: View {
    let model: Model

    var body: some View {
        VStack(spacing: 0) {
            VStack(spacing: 40) {
                VStack(spacing: 12) {
                    Image(.logo)
                        .resizable()
                        .frame(width: 72, height: 72)
                        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                        .padding(.bottom, 8)
                        .accessibilityHidden(true)
                    Text(.welcomeTitle)
                        .font(.system(size: 34, weight: .bold))
                        .tracking(0.37)
                    Text(.welcomeSubtitle)
                        .font(.system(size: 17))
                        .foregroundStyle(Theme.secondary)
                }
                .multilineTextAlignment(.center)
                VStack(alignment: .leading, spacing: 24) {
                    step("desktopcomputer", .welcomeOpenTitle, .welcomeOpenDetail)
                    step("qrcode", .welcomeScanTitle, .welcomeScanDetail)
                }
            }
            .padding(.horizontal, 32)
            .padding(.top, 85)
            Spacer()
            VStack(spacing: 6) {
                Button { model.showPair = true } label: {
                    Text(.scanCode)
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(Theme.background)
                        .frame(maxWidth: .infinity, minHeight: 52)
                }
                .buttonStyle(.glassProminent)
                .buttonBorderShape(.capsule)
                .tint(Theme.accent)
                Button { pasteLink(model) } label: {
                    Text(.pastePairingLink)
                        .font(.system(size: 17))
                        .frame(maxWidth: .infinity, minHeight: 48)
                }
                .foregroundStyle(Theme.accent)
            }
            .padding(.horizontal, 24)
            .padding(.bottom, 8)
        }
    }

    private func step(_ symbol: String, _ title: LocalizedStringResource, _ detail: LocalizedStringResource) -> some View {
        HStack(alignment: .top, spacing: 18) {
            Image(systemName: symbol)
                .font(.system(size: 30, weight: .light))
                .foregroundStyle(Theme.accent)
                .frame(width: 38, height: 38)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.system(size: 17, weight: .semibold))
                Text(withCode(detail, size: 14, color: Theme.text))
                    .font(.system(size: 15))
                    .foregroundStyle(Theme.secondary)
            }
        }
    }
}

@MainActor
func pasteLink(_ model: Model) {
    model.pair(link: UIPasteboard.general.string ?? "")
}
