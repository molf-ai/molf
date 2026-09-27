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
                        .foregroundStyle(Palette.secondary)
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
                        .frame(maxWidth: .infinity, minHeight: 52)
                }
                .buttonStyle(.borderedProminent)
                .buttonBorderShape(.capsule)
                .tint(Palette.action)
                Button { pasteLink(model) } label: {
                    Text(.pastePairingLink)
                        .font(.system(size: 17))
                        .frame(maxWidth: .infinity, minHeight: 48)
                }
                .foregroundStyle(Palette.link)
            }
            .padding(.horizontal, 24)
            .padding(.bottom, 8)
        }
    }

    private func step(_ symbol: String, _ title: LocalizedStringResource, _ detail: LocalizedStringResource) -> some View {
        HStack(alignment: .top, spacing: 18) {
            Image(systemName: symbol)
                .font(.system(size: 30, weight: .light))
                .foregroundStyle(Palette.link)
                .frame(width: 38, height: 38)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.system(size: 17, weight: .semibold))
                Text(withCode(detail))
                    .font(.system(size: 15))
                    .foregroundStyle(Palette.secondary)
            }
        }
    }
}

@MainActor
func pasteLink(_ model: Model) {
    model.pair(link: UIPasteboard.general.string ?? "")
}

func withCode(_ resource: LocalizedStringResource) -> AttributedString {
    var text = AttributedString(localized: resource)
    for run in text.runs where run.inlinePresentationIntent?.contains(.code) == true {
        text[run.range].font = .system(size: 14, design: .monospaced)
        text[run.range].foregroundColor = .primary
    }
    return text
}
