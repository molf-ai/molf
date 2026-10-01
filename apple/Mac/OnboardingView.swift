import AppKit
import SwiftUI

enum OnboardingStep: Int, CaseIterable {
    case welcome
    case look
    case phone
    case dictation
}

struct OnboardingView: View {
    let preferences: Preferences
    @Binding var step: OnboardingStep
    let finish: (_ pair: Bool) -> Void

    var body: some View {
        VStack(spacing: 0) {
            Group {
                switch step {
                case .welcome: welcome
                case .look: look
                case .phone: phone
                case .dictation: dictation
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            .padding(.horizontal, 36)
            .padding(.top, 32)
            footer
        }
        .frame(width: 560, height: 450)
    }

    private var footer: some View {
        HStack {
            if step == .welcome {
                Button(.onboardingSkip) { finish(false) }
            } else {
                Button(.onboardingBack) { move(-1) }
            }
            Spacer()
            HStack(spacing: 6) {
                ForEach(OnboardingStep.allCases, id: \.self) { each in
                    Circle().fill(each == step ? AnyShapeStyle(.tint) : AnyShapeStyle(.quaternary)).frame(width: 7, height: 7)
                }
            }
            Spacer()
            if step == OnboardingStep.allCases.last {
                Button(.onboardingStart) { finish(false) }.keyboardShortcut(.defaultAction).buttonStyle(.borderedProminent)
            } else {
                Button(.onboardingContinue) { move(1) }.keyboardShortcut(.defaultAction).buttonStyle(.borderedProminent)
            }
        }
        .padding(20)
    }

    private func move(_ by: Int) {
        step = OnboardingStep(rawValue: step.rawValue + by) ?? step
    }

    private var welcome: some View {
        VStack(spacing: 24) {
            VStack(spacing: 8) {
                Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: 72, height: 72)
                Text(.onboardingWelcomeTitle).font(.largeTitle.bold())
                Text(.onboardingWelcomeSubtitle).foregroundStyle(.secondary)
            }
            .multilineTextAlignment(.center)
            VStack(alignment: .leading, spacing: 18) {
                point("rectangle.stack", .onboardingSessionsTitle, .onboardingSessionsDetail)
                point("sparkles", .onboardingAgentsTitle, .onboardingAgentsDetail)
                point("iphone", .onboardingPhoneTitle, .onboardingPhoneDetail)
            }
        }
    }

    private var look: some View {
        page("paintpalette", .onboardingLookTitle, .onboardingLookDetail) {
            Form {
                Picker(.settingsMode, selection: preferences.binding(.window, "appearance.mode", "system")) {
                    Text(.settingsModeSystem).tag("system")
                    Text(.settingsModeLight).tag("light")
                    Text(.settingsModeDark).tag("dark")
                }
                .pickerStyle(.segmented)
                Picker(.settingsLightTheme, selection: preferences.binding(.window, "appearance.light", "Aurora Light")) {
                    ForEach(themes(dark: false), id: \.self) { Text(verbatim: $0).tag($0) }
                }
                Picker(.settingsDarkTheme, selection: preferences.binding(.window, "appearance.dark", "Ayu Dark")) {
                    ForEach(themes(dark: true), id: \.self) { Text(verbatim: $0).tag($0) }
                }
            }
            .formStyle(.grouped)
        }
    }

    private var phone: some View {
        page("iphone.radiowaves.left.and.right", .onboardingPairTitle, .onboardingPairDetail) {
            VStack(spacing: 12) {
                Button(.onboardingPairNow) { finish(true) }.controlSize(.large)
                Text(.onboardingPairLater).font(.callout).foregroundStyle(.secondary)
            }
            .multilineTextAlignment(.center)
        }
    }

    private var dictation: some View {
        page("mic", .onboardingDictationTitle, .onboardingDictationDetail) {
            Form {
                Toggle(.settingsDictationOn, isOn: preferences.binding(.daemon, "voice.enabled", false))
                SecureField(.settingsApiKey, text: preferences.binding(.daemon, "voice.gemini.api_key", ""), prompt: Text(.settingsApiKeyPlaceholder))
            }
            .formStyle(.grouped)
        }
    }

    private func themes(dark: Bool) -> [String] {
        let chosen = preferences.value(.window, ["appearance", dark ? "dark" : "light"]) as? String
        let builtIn = Look.themes.filter { Look.darkThemes.contains($0.key) == dark }.map(\.key).sorted()
        return chosen.map { builtIn.contains($0) ? builtIn : [$0] + builtIn } ?? builtIn
    }

    private func page(_ symbol: String, _ title: LocalizedStringResource, _ detail: LocalizedStringResource, @ViewBuilder content: () -> some View) -> some View {
        VStack(spacing: 18) {
            VStack(spacing: 8) {
                Image(systemName: symbol).font(.system(size: 40, weight: .light)).foregroundStyle(.tint)
                Text(title).font(.title.bold())
                Text(detail).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            .multilineTextAlignment(.center)
            content()
        }
    }

    private func point(_ symbol: String, _ title: LocalizedStringResource, _ detail: LocalizedStringResource) -> some View {
        HStack(alignment: .top, spacing: 16) {
            Image(systemName: symbol).font(.system(size: 26, weight: .light)).foregroundStyle(.tint).frame(width: 34)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.headline)
                Text(detail).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

struct Welcome: ViewModifier {
    let model: Model
    let shown: Bool
    @State private var pairAfter = false

    func body(content: Content) -> some View {
        content.sheet(isPresented: Binding(get: { model.welcome != nil && shown }, set: { if !$0 { model.welcomed() } }), onDismiss: {
            if pairAfter {
                pairAfter = false
                model.pairing = true
            }
        }) {
            OnboardingView(preferences: Preferences(core: model.core), step: Binding(get: { model.welcome ?? .welcome }, set: { model.welcome = $0 })) { pair in
                pairAfter = pair
                model.welcomed()
            }
            .interactiveDismissDisabled()
        }
    }
}
