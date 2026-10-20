import SwiftUI

/// The host's Claude Code account in the header of its sessions (D341) —
/// Codex's on a host with no Claude Code account (D374): which account its
/// sessions run on and how much of its two limits is used; a tap opens
/// every account, a page per provider. Everything here is what the host's
/// daemon said, read by the core; a choice is one call, and the daemon
/// moves Claude Code's sessions (D295).
struct AccountHeader: View {
    @Bindable var model: Model
    let accounts: HostAccounts
    let host: HostInfo
    @State private var asking: SwitchTarget?

    var body: some View {
        if let active = accounts.list.first(where: \.active) {
            let connected = host.status.kind == .connected
            VStack(alignment: .leading, spacing: 8) {
                AccountPill(account: active, provider: accounts.provider) { model.openAccounts() }
                    .opacity(connected ? 1 : 0.45)
                // Offered, never taken: the person taps, and says yes.
                if let suggestion = accounts.suggestion, connected {
                    Button {
                        asking = SwitchTarget(dir: suggestion.dir, label: suggestion.label, provider: accounts.provider)
                    } label: {
                        unlinked(.accountsSwitchTo(account: suggestion.label, percent: Int(suggestion.percent)))
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .font(.system(size: 14, weight: .semibold))
                            // Dark on a light fill, as on the accent (D337).
                            .foregroundStyle(Theme.background)
                            .padding(.horizontal, 14)
                            .frame(maxWidth: .infinity, minHeight: 36)
                            .background(Theme.needsYou, in: Capsule())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("account-suggest")
                }
            }
            .switchAccountAlert(model: model, host: host, asking: $asking)
        }
    }
}

/// The pill: the account's name and two thin bars, the five hours and the
/// week, coloured as the window colours them.
struct AccountPill: View {
    let account: AccountInfo
    let provider: AccountProvider
    let open: () -> Void

    var body: some View {
        Button(action: open) {
            HStack(spacing: 8) {
                Image(systemName: "person.crop.circle")
                    .font(.system(size: 15))
                    .foregroundStyle(Theme.secondary)
                Text(verbatim: account.label)
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(Theme.text)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer(minLength: 8)
                limits
                Image(systemName: "chevron.up.chevron.down")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Theme.muted)
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 46)
            .background(Theme.surface, in: Capsule())
            .overlay(Capsule().strokeBorder(Theme.edge))
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(
            Text(provider == .codex ? .codexAccountsPill(account: account.label) : .accountsPill(account: account.label))
        )
        .accessibilityIdentifier("account-pill")
    }

    @ViewBuilder
    private var limits: some View {
        if account.fiveHour != nil || account.week != nil {
            VStack(alignment: .trailing, spacing: 5) {
                if let five = account.fiveHour {
                    PillLimit(name: .accountsFiveHourShort, limit: five)
                }
                if let week = account.week {
                    PillLimit(name: .accountsWeekShort, limit: week)
                }
            }
            // An answer that is old, or a service that said no: the bars
            // are what was, not what is.
            .opacity(account.usage == .fresh ? 1 : 0.5)
        } else if account.usage == .checking {
            ProgressView().controlSize(.mini)
        } else {
            Text(.accountsUsageUnknown)
                .font(.system(size: 12))
                .foregroundStyle(Theme.muted)
        }
    }
}

private struct PillLimit: View {
    let name: LocalizedStringResource
    let limit: UsageLimit

    var body: some View {
        HStack(spacing: 5) {
            Text(name)
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(Theme.muted)
            UsageBar(limit: limit)
                .frame(width: 44, height: 4)
            Text(Int(limit.rounded), format: .percent)
                .font(.system(size: 11, weight: .medium).monospacedDigit())
                .foregroundStyle(limit.level == .fine ? Theme.secondary : limit.level.colour)
                .frame(width: 30, alignment: .trailing)
        }
    }
}

/// A limit as a thin bar: the accent, amber from 70 %, red from 90 %.
struct UsageBar: View {
    let limit: UsageLimit

    var body: some View {
        GeometryReader { size in
            ZStack(alignment: .leading) {
                Capsule().fill(Theme.edge)
                Capsule()
                    .fill(limit.level.colour)
                    .frame(width: size.size.width * CGFloat(min(max(limit.percent, 0), 100) / 100))
            }
        }
    }
}

extension UsageLevel {
    var colour: Color {
        switch self {
        case .fine: Theme.accent
        case .warn: Theme.needsYou
        case .full: Theme.error
        }
    }
}

/// Every account of the host with its usage and when each limit starts
/// over; a tap on another one switches, once the person says yes. With
/// accounts of both providers, a segment above chooses whose (D374).
struct AccountsSheet: View {
    @Bindable var model: Model
    @State private var asking: SwitchTarget?

    var body: some View {
        NavigationStack {
            if let host = model.host {
                let connected = host.status.kind == .connected
                let accounts = model.sheetAccounts
                TimelineView(.everyMinute) { time in
                    List {
                        if model.accountPages.count > 1 {
                            Picker(selection: $model.accountsPage) {
                                Text(.accountsPageClaude).tag(AccountProvider.claude)
                                Text(.accountsPageCodex).tag(AccountProvider.codex)
                            } label: {
                                EmptyView()
                            }
                            .pickerStyle(.segmented)
                            .accessibilityIdentifier("accounts-page")
                            .listRowBackground(Color.clear)
                            .listRowInsets(EdgeInsets())
                        }
                        if let accounts {
                            Section {
                                ForEach(Array(accounts.list.enumerated()), id: \.element.dir) { index, account in
                                    row(account, provider: accounts.provider, now: time.date, connected: connected)
                                        .accessibilityIdentifier("account-\(index)")
                                        .themedRow()
                                }
                            } footer: {
                                // What a switch does, as the core says it.
                                Text(accounts.movesSessions ? .accountsHint : .codexAccountsHint)
                                    .foregroundStyle(Theme.muted)
                            }
                            let lines = moveLines(accounts.moves)
                            if !lines.isEmpty {
                                Section {
                                    ForEach(lines.indices, id: \.self) { index in
                                        lines[index]
                                            .font(.system(size: 14))
                                    }
                                    .themedRow()
                                }
                            }
                        }
                    }
                }
                .themedList()
                .navigationTitle(
                    Text(
                        accounts?.provider == .codex
                            ? .codexAccountsTitle(host: hostTitle(host)) : .accountsTitle(host: hostTitle(host))
                    )
                )
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .topBarLeading) {
                        Button(role: .close) { model.showAccounts = false }
                            .tint(Theme.text)
                    }
                }
                .switchAccountAlert(model: model, host: host, asking: $asking)
            }
        }
        .presentationDetents([.medium, .large])
        .presentationBackground(Theme.background)
        .foregroundStyle(Theme.text, Theme.secondary, Theme.muted)
        .tint(Theme.accent)
    }

    private func row(_ account: AccountInfo, provider: AccountProvider, now: Date, connected: Bool) -> some View {
        Button {
            if !account.active {
                asking = SwitchTarget(dir: account.dir, label: account.label, provider: provider)
            }
        } label: {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Text(verbatim: account.label)
                        .font(.system(size: 17, weight: account.active ? .semibold : .regular))
                        .foregroundStyle(Theme.text)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    // The plan as the service names it: data.
                    if let plan = account.plan {
                        Text(verbatim: plan)
                            .font(.system(size: 13))
                            .foregroundStyle(Theme.muted)
                    }
                    Spacer(minLength: 8)
                    if account.active {
                        Label(.accountsActive, systemImage: "checkmark")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(Theme.done)
                    }
                }
                if let five = account.fiveHour {
                    LimitDetail(name: Text(.accountsFiveHour), limit: five, now: now)
                }
                if let week = account.week {
                    LimitDetail(name: Text(.accountsWeek), limit: week, now: now)
                }
                ForEach(account.models, id: \.model) { model in
                    LimitDetail(name: Text(.accountsModelWeek(model: model.model)), limit: model.limit, now: now)
                }
                if let status = usageStatus(account.usage, provider: provider) {
                    status.text
                        .font(.system(size: 13))
                        .foregroundStyle(status.warn ? Theme.needsYou : Theme.muted)
                }
            }
            .padding(.vertical, 6)
            .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!connected && !account.active)
    }

    private func moveLines(_ moves: AccountMoves) -> [Text] {
        var lines: [Text] = []
        if moves.afterTurn > 0 {
            lines.append(Text(.accountsMovesAfterTurn(count: Int(moves.afterTurn))).foregroundStyle(Theme.secondary))
        }
        if moves.moving > 0 {
            lines.append(Text(.accountsMovesMoving(count: Int(moves.moving))).foregroundStyle(Theme.secondary))
        }
        for failed in moves.failed {
            lines.append(Text(failure(failed)).foregroundStyle(Theme.needsYou))
        }
        return lines
    }

    private func failure(_ failed: MoveFailed) -> LocalizedStringResource {
        switch failed.why {
        case .startup: .accountsFailedStartup(session: failed.name)
        case .noShell: .accountsFailedNoShell(session: failed.name)
        case .notInteractive: .accountsFailedPrint(session: failed.name)
        case .noTranscript: .accountsFailedNoTranscript(session: failed.name)
        case .didNotStop: .accountsFailedDidNotStop(session: failed.name)
        case .copy: .accountsFailedCopy(session: failed.name)
        }
    }
}

/// One limit in the sheet: its name, when it starts over, how much is
/// used, and its bar.
private struct LimitDetail: View {
    let name: Text
    let limit: UsageLimit
    let now: Date

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 8) {
                name.foregroundStyle(Theme.secondary)
                Spacer(minLength: 8)
                if let at = limit.resetsAt {
                    resetsIn(at, now: now).foregroundStyle(Theme.muted)
                }
                Text(.accountsUsed(percent: Int(limit.rounded)))
                    .monospacedDigit()
                    .foregroundStyle(limit.level == .fine ? Theme.text : limit.level.colour)
            }
            .font(.system(size: 13))
            .lineLimit(1)
            UsageBar(limit: limit)
                .frame(height: 5)
        }
    }
}

/// When a limit starts over, from `now`, in the largest units that say it
/// — the window's way.
func resetsIn(_ at: UInt64, now: Date) -> Text {
    let left = max(0, Int(at) - Int(now.timeIntervalSince1970))
    let (days, hours, minutes) = (left / 86_400, left % 86_400 / 3600, left % 3600 / 60)
    switch (days, hours) {
    case (0, 0): return Text(.accountsResetsMinutes(minutes: max(minutes, 1)))
    case (0, _): return Text(.accountsResetsHours(hours: hours, minutes: minutes))
    default: return Text(.accountsResetsDays(days: days, hours: hours))
    }
}

/// What is wrong with an account's usage, or how old it is; `true` when it
/// is worth the warning colour.
func usageStatus(_ usage: UsageState, provider: AccountProvider) -> (text: Text, warn: Bool)? {
    switch (usage, provider) {
    case (.fresh, _): nil
    case (.checking, _): (Text(.accountsChecking), false)
    case (.stale(let minutes), _): (Text(.accountsStale(minutes: Int(minutes))), false)
    case (.noCredentials, _): (Text(.accountsNoCredentials), false)
    case (.expired, .claude): (Text(.accountsExpired), false)
    case (.expired, .codex): (Text(.codexAccountsExpired), false)
    case (.apiKey, _): (Text(.accountsApiKey), false)
    // A login Codex's own refresh did not keep, or signed out elsewhere.
    case (.refused(401), .codex): (Text(.codexAccountsRefusedLogin), true)
    case (.refused(let status), _): (Text(.accountsRefused(status: Int(status))), true)
    case (.unreachable, _): (Text(.accountsUnreachable), true)
    }
}

/// A string of the catalogue with an address in it, as plain text: the
/// localized string's parsing makes an address a link, drawn in the tint
/// and taken by a tap meant for the button around it.
func unlinked(_ resource: LocalizedStringResource) -> Text {
    var text = AttributedString(localized: resource)
    text.link = nil
    return Text(text)
}

/// The account a tap would switch to, until the person says yes.
struct SwitchTarget: Equatable {
    let dir: String
    let label: String
    let provider: AccountProvider
}

extension View {
    /// "Switch to X?" — Claude Code sessions without a project account move (S14);
    /// for Codex, every new run starts there (D371): a tap alone never does
    /// either.
    func switchAccountAlert(model: Model, host: HostInfo, asking: Binding<SwitchTarget?>) -> some View {
        let target = asking.wrappedValue
        return alert(
            Text(.accountsSwitchTitle(account: target?.label ?? "")),
            isPresented: Binding(get: { asking.wrappedValue != nil }, set: { if !$0 { asking.wrappedValue = nil } }),
            presenting: target
        ) { target in
            Button(role: .cancel) {}
            Button(.accountsSwitch) { model.switchAccount(to: target.dir, provider: target.provider) }
        } message: { target in
            switch target.provider {
            case .claude: Text(.accountsSwitchMessage(host: hostTitle(host), account: target.label))
            case .codex: Text(.codexAccountsSwitchMessage(host: hostTitle(host), account: target.label))
            }
        }
    }
}
