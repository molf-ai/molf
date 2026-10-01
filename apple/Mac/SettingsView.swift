import AppKit
import AVFoundation
import SwiftUI

func monospacedFamilies() -> [String] {
    let fixed = NSFontManager.shared.availableFontFamilies.filter { family in
        !family.hasPrefix(".") && !family.hasPrefix("Lilex")
            && NSFontManager.shared.font(withFamily: family, traits: [], weight: 5, size: 13)?.isFixedPitch == true
    }
    return ["Lilex"] + fixed.sorted()
}

@Observable @MainActor
final class Preferences {
    private let core: any CoreProtocol
    var window: [String: Any] = [:]
    var daemon: [String: Any] = [:]
    var failure: String?

    init(core: any CoreProtocol) {
        self.core = core
        reload()
    }

    func reload() {
        window = parse(core.settings(file: .window))
        daemon = parse(core.settings(file: .daemon))
    }

    private func parse(_ json: String) -> [String: Any] {
        (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any] ?? [:]
    }

    func value(_ file: SettingsFile, _ path: [String]) -> Any? {
        path.reduce(Optional(file == .window ? window : daemon) as Any?) { ($0 as? [String: Any])?[$1] }
    }

    func set(_ file: SettingsFile, _ path: [String], _ value: Any) {
        guard let data = try? JSONSerialization.data(withJSONObject: value, options: .fragmentsAllowed),
              let json = String(data: data, encoding: .utf8)
        else { return }
        failure = core.setSetting(file: file, key: path, value: json)
        reload()
    }

    func customTheme(_ text: String) -> CustomTheme? {
        core.customTheme(text: text)
    }

    func binding<T>(_ file: SettingsFile, _ path: String, _ fallback: T) -> Binding<T> {
        let keys = path.split(separator: ".").map(String.init)
        return Binding(
            get: { self.value(file, keys) as? T ?? fallback },
            set: { self.set(file, keys, $0) }
        )
    }
}

struct SettingsView: View {
    @State var preferences: Preferences

    var body: some View {
        TabView {
            SwiftUI.Tab(.settingsAppearance, systemImage: "paintpalette") { AppearancePane(preferences: preferences) }
            SwiftUI.Tab(.settingsTerminal, systemImage: "terminal") { TerminalSettings(preferences: preferences) }
            SwiftUI.Tab(.settingsNotifications, systemImage: "bell.badge") { NotificationsPane(preferences: preferences) }
            SwiftUI.Tab(.settingsSessions, systemImage: "rectangle.stack") { SessionsPane(preferences: preferences) }
            SwiftUI.Tab(.settingsAgents, systemImage: "sparkles") { AgentsPane(preferences: preferences) }
            SwiftUI.Tab(.settingsDictation, systemImage: "mic") { DictationPane(preferences: preferences) }
            SwiftUI.Tab(.settingsRemote, systemImage: "iphone.radiowaves.left.and.right") { RemotePane(preferences: preferences) }
        }
        .frame(width: 560)
        .onAppear { preferences.reload() }
    }
}

private struct AppearancePane: View {
    let preferences: Preferences
    @State private var draft = ""

    private func themes(dark: Bool) -> [String] {
        Look.themes.filter { Look.darkThemes.contains($0.key) == dark }.map(\.key).sorted()
    }

    private var saved: String { preferences.value(.window, ["appearance", "custom"]) as? String ?? "" }

    var body: some View {
        Form {
            Picker(.settingsMode, selection: preferences.binding(.window, "appearance.mode", "system")) {
                Text(.settingsModeSystem).tag("system")
                Text(.settingsModeLight).tag("light")
                Text(.settingsModeDark).tag("dark")
            }
            .pickerStyle(.segmented)
            Picker(.settingsLightTheme, selection: preferences.binding(.window, "appearance.light", "Aurora Light")) {
                Text(.settingsThemeCustom).tag(Look.customName)
                ForEach(themes(dark: false), id: \.self) { Text(verbatim: $0).tag($0) }
            }
            Picker(.settingsDarkTheme, selection: preferences.binding(.window, "appearance.dark", "Ayu Dark")) {
                Text(.settingsThemeCustom).tag(Look.customName)
                ForEach(themes(dark: true), id: \.self) { Text(verbatim: $0).tag($0) }
            }
            Text(.settingsAppearanceNote).font(.caption).foregroundStyle(.secondary)
            Section(.settingsCustomTheme) {
                TextEditor(text: $draft)
                    .font(.system(size: 11, design: .monospaced))
                    .frame(minHeight: 140)
                Text(draft.isEmpty || preferences.customTheme(draft) != nil ? .settingsCustomThemeNote : .settingsCustomThemeInvalid)
                    .font(.caption).foregroundStyle(.secondary)
                Button(.settingsApply) {
                    preferences.set(.window, ["appearance", "custom"], draft.isEmpty ? NSNull() : draft)
                }
                .disabled(draft == saved || (!draft.isEmpty && preferences.customTheme(draft) == nil))
            }
        }
        .formStyle(.grouped)
        .onAppear { draft = saved }
    }
}

private struct TerminalSettings: View {
    let preferences: Preferences

    var body: some View {
        Form {
            Section {
                Picker(.settingsFont, selection: preferences.binding(.window, "terminal.font_family", "Lilex")) {
                    ForEach(monospacedFamilies(), id: \.self) { family in
                        Text(verbatim: family).font(.custom(family == "Lilex" ? "LilexNFM-Regular" : family, size: 13)).tag(family)
                    }
                }
                Stepper(value: preferences.binding(.window, "terminal.font_size", 13.0), in: 8...32) {
                    LabeledContent(.settingsSize) { Text(verbatim: "\(Int(preferences.value(.window, ["terminal", "font_size"]) as? Double ?? 13))") }
                }
            }
            Section {
                Picker(.settingsCursor, selection: preferences.binding(.window, "terminal.cursor", "block")) {
                    Text(.settingsCursorBlock).tag("block")
                    Text(.settingsCursorBar).tag("bar")
                    Text(.settingsCursorUnderline).tag("underline")
                }
                Text(.settingsCursorNote).font(.caption).foregroundStyle(.secondary)
                Picker(.settingsBell, selection: preferences.binding(.window, "terminal.bell", "visual")) {
                    Text(.settingsBellFlash).tag("visual")
                    Text(.settingsBellNothing).tag("none")
                }
            }
            Section {
                Toggle(.settingsPaste, isOn: preferences.binding(.window, "terminal.confirm_multiline_paste", true))
                Text(.settingsPasteNote).font(.caption).foregroundStyle(.secondary)
                Toggle(.settingsOptionAsAlt, isOn: preferences.binding(.daemon, "terminal.option_as_alt", false))
                Text(.settingsOptionAsAltNote).font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }
}

private struct NotificationsPane: View {
    let preferences: Preferences

    var body: some View {
        Form {
            Picker(selection: preferences.binding(.window, "agent.notify", "done")) {
                Text(.settingsNotifyDone).tag("done")
                Text(.settingsNotifyWaiting).tag("waiting")
                Text(.settingsNotifyNever).tag("never")
            } label: {
                Text(.notifyMe)
            }
            .pickerStyle(.radioGroup)
            Text(.settingsNotifyNote).font(.caption).foregroundStyle(.secondary)
        }
        .formStyle(.grouped)
    }
}

private struct AgentsPane: View {
    let preferences: Preferences

    private func mode(_ agent: String) -> Binding<String> {
        Binding(
            get: { preferences.value(.window, ["agent", "per_agent", agent]) as? String ?? "" },
            set: { preferences.set(.window, ["agent", "per_agent", agent], $0.isEmpty ? NSNull() : $0) }
        )
    }

    var body: some View {
        Form {
            Section(.settingsPerAgent) {
                ForEach([("claude", LocalizedStringResource.settingsAgentClaude), ("codex", .settingsAgentCodex)], id: \.0) { agent, title in
                    Picker(selection: mode(agent)) {
                        Text(.settingsSameAsAbove).tag("")
                        Text(.settingsNotifyDone).tag("done")
                        Text(.settingsNotifyWaiting).tag("waiting")
                        Text(.settingsNotifyNever).tag("never")
                    } label: {
                        Text(title)
                    }
                }
            }
            Text(.settingsAgentsNote).font(.caption).foregroundStyle(.secondary)
        }
        .formStyle(.grouped)
    }
}

private struct SessionsPane: View {
    let preferences: Preferences

    var body: some View {
        Form {
            Section {
                TextField(.settingsScrollback, value: preferences.binding(.daemon, "terminal.scrollback", 10000), format: .number)
                Text(.settingsScrollbackNote).font(.caption).foregroundStyle(.secondary)
            }
            Section {
                Toggle(.settingsNamesFromPrompt, isOn: preferences.binding(.daemon, "sessions.names_from_prompt", true))
                Toggle(.settingsNamesFromAgent, isOn: preferences.binding(.daemon, "sessions.names_from_agent", true))
            } footer: {
                Text(.settingsScopeDaemon).font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }
}

private struct MicrophoneSection: View {
    @State private var devices = inputDevices()
    @State private var chosen = Microphone.chosen ?? ""
    @State private var level: Float = 0
    @State private var stop: (() -> Void)?

    var body: some View {
        Section(.settingsMicrophone) {
            Picker(.settingsInput, selection: $chosen) {
                Text(.settingsInputDefault).tag("")
                ForEach(devices) { Text(verbatim: $0.name).tag($0.uid) }
            }
            LabeledContent(.settingsLevel) {
                LevelMeter(fraction: loudness(level)).frame(width: 200, height: 6)
            }
            Text(.settingsMicrophoneNote).font(.caption).foregroundStyle(.secondary)
        }
        .onChange(of: chosen) { _, uid in
            Microphone.chosen = uid.isEmpty ? nil : uid
            listen()
        }
        .onAppear {
            devices = inputDevices()
            listen()
        }
        .onDisappear {
            stop?()
            stop = nil
        }
    }

    private func listen() {
        stop?()
        stop = nil
        Task {
            guard await AVCaptureDevice.requestAccess(for: .audio) else { return }
            stop = microphone(level: { rms in
                Task { @MainActor in level = rms }
            }, feed: { _ in })
        }
    }
}

func loudness(_ rms: Float) -> Double {
    guard rms > 0 else { return 0 }
    return min(max(1 + Double(log10(rms)) * 20 / 50, 0), 1)
}

private struct LevelMeter: View {
    let fraction: Double

    var body: some View {
        Capsule()
            .fill(.quaternary)
            .overlay(alignment: .leading) {
                GeometryReader { space in
                    Capsule().fill(.tint).frame(width: space.size.width * fraction)
                }
            }
            .transaction { $0.animation = nil }
    }
}

private struct DictationPane: View {
    let preferences: Preferences

    var body: some View {
        Form {
            Section {
                Toggle(.settingsDictationOn, isOn: preferences.binding(.daemon, "voice.enabled", false))
                Text(.settingsDictationNote).font(.caption).foregroundStyle(.secondary)
            }
            MicrophoneSection()
            Section {
                Picker(.settingsVoiceMode, selection: preferences.binding(.daemon, "voice.mode", "smart")) {
                    Text(.settingsSmart).tag("smart")
                    Text(.settingsVerbatim).tag("verbatim")
                }
                SecureField(.settingsApiKey, text: preferences.binding(.daemon, "voice.gemini.api_key", ""), prompt: Text(.settingsApiKeyPlaceholder))
            } footer: {
                Text(.settingsScopeDaemon).font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }
}

private struct RemotePane: View {
    let preferences: Preferences

    private var listen: Binding<String> {
        Binding(
            get: { (preferences.value(.daemon, ["remote", "listen"]) as? [String] ?? []).joined(separator: ", ") },
            set: { text in
                let entries = text.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
                preferences.set(.daemon, ["remote", "listen"], entries)
            }
        )
    }

    var body: some View {
        Form {
            Section {
                Toggle(.settingsRemoteOn, isOn: preferences.binding(.daemon, "remote.enabled", false))
                Toggle(.settingsIroh, isOn: preferences.binding(.daemon, "remote.iroh", true))
                Text(.settingsIrohNote).font(.caption).foregroundStyle(.secondary)
            }
            Section {
                TextField(.settingsRemoteListen, text: listen)
                Text(.settingsRemoteListenNote).font(.caption).foregroundStyle(.secondary)
            } footer: {
                Text(.settingsScopeDaemon).font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }
}
