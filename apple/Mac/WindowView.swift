import AppKit
import SwiftUI

func headline(_ status: Status) -> LocalizedStringResource {
    switch status {
    case .asksToEdit(let file): .asksToEdit(file: file)
    case .asksToRun(let command): .asksToRun(command: command)
    case .finished: .agentFinished
    case .waiting, .working, .folder: .agentWaiting
    }
}

func line(_ status: Status) -> Text {
    switch status {
    case .asksToEdit(let file): Text(.asksToEdit(file: file))
    case .asksToRun(let command): Text(.asksToRun(command: command))
    case .waiting: Text(.agentWaiting)
    case .working: Text(.agentWorking)
    case .finished: Text(.agentFinished)
    case .folder(let path): Text(verbatim: path)
    }
}

struct WindowView: View {
    let model: Model
    @Binding var id: UUID?
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    @State private var window: NSWindow?

    private var tab: Tab? { id.flatMap { model.tabs[$0] } }
    private var focused: SessionRow? { tab.flatMap { model.row($0.focus) } }

    var body: some View {
        Group {
            if let id, let tab {
                PaneView(model: model, tab: id, pane: tab.tree, focus: tab.focus, split: tab.tree.sessions.count > 1)
            } else {
                ProgressView(.startingDaemon).controlSize(.small)
            }
        }
        .frame(minWidth: 320, minHeight: 200)
        .ignoresSafeArea(edges: .bottom)
        .preferredColorScheme(isDark(model.colors.bg) ? .dark : .light)
        .navigationTitle(focused.flatMap { model.title(of: $0.id) } ?? "molf")
        .navigationSubtitle(focused.map { line(status(of: $0)) } ?? Text(verbatim: ""))
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                Button(.splitRight, systemImage: "rectangle.split.2x1") { split(.across) }
                Button(.splitDown, systemImage: "rectangle.split.1x2") { split(.down) }
            }
            if !model.problems.isEmpty {
                ToolbarItem(placement: .primaryAction) { ProblemsButton(problems: model.problems) }
            }
            if model.voice {
                ToolbarItem(placement: .primaryAction) {
                    Button(.dictate, systemImage: "mic") { model.toggleDictation() }
                        .foregroundStyle(model.recording == nil ? Color.primary : .red)
                }
            }
            ToolbarItem(placement: .primaryAction) {
                Button(.newTab, systemImage: "plus") { newTab() }
            }
        }
        .background(WindowReader { attach($0) })
        .task(id: model.state) { adopt() }
        .onAppear {
            model.opener = { openWindow(value: $0) }
            model.settingsOpener = { openSettings() }
        }
        .onChange(of: tab == nil) { _, gone in
            if gone, id != nil, model.state == .connected {
                window?.close()
            }
        }
        .overlay(alignment: .top) {
            if let mode = model.palette, id == model.current {
                ZStack(alignment: .top) {
                    Color.black.opacity(0.001).onTapGesture { model.palette = nil }
                    PaletteView(model: model, mode: mode, commands: model.commands).padding(.top, 80)
                }
            }
        }
        .overlay(alignment: .bottom) {
            if let recording = model.recording, tab?.tree.contains(recording.session) == true {
                RecordingCapsule(model: model, recording: recording).padding(.bottom, 20)
            } else if let notice = model.notice, id == model.current {
                Text(notice.text)
                    .font(.callout)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .glassEffect(in: .capsule)
                    .padding(.bottom, 20)
                    .task(id: notice) {
                        try? await Task.sleep(for: .seconds(4))
                        if model.notice == notice { model.notice = nil }
                    }
            }
        }
        .sheet(isPresented: Binding(get: { model.pairing && id == model.current }, set: { model.pairing = $0 })) {
            PairView(model: model)
        }
        .modifier(Welcome(model: model, shown: id == model.current))
        .modifier(Questions(model: model, tab: id))
    }

    private func split(_ axis: Axis) {
        guard let id else { return }
        Task { await model.split(id, axis) }
    }

    private func newTab() {
        let near = tab?.focus
        Task {
            guard let session = await model.spawn(near: near) else { return }
            openWindow(value: model.open(session, joining: window))
        }
    }

    private func attach(_ window: NSWindow) {
        guard self.window !== window else { return }
        self.window = window
        model.watch(window)
        adopt()
    }

    private func adopt() {
        guard model.state == .connected, let window else { return }
        if let id {
            if let host = model.joins.removeValue(forKey: id)?.value, host.tabGroup?.windows.contains(window) != true {
                host.addTabbedWindow(window, ordered: .above)
                window.makeKeyAndOrderFront(nil)
            }
            if model.tabs[id] != nil {
                model.present(id, in: window)
            }
            return
        }
        if let claimed = model.claim() {
            show(claimed, in: window)
        } else {
            Task {
                if let first = await model.firstTab() {
                    show(first, in: window)
                }
            }
        }
    }

    private func show(_ tab: UUID, in window: NSWindow) {
        id = tab
        model.present(tab, in: window)
        for other in model.claimAll() {
            model.joins[other] = Weak(value: window)
            openWindow(value: other)
        }
    }
}

struct TabBadge: View {
    let model: Model
    let tab: UUID?
    let number: Int?

    var body: some View {
        HStack(spacing: 4) {
            if let tab, model.urgency(of: tab) != .quiet {
                AgentBadge(signal: model.urgency(of: tab), size: 11)
            }
            if let number {
                Text(verbatim: "⌘\(number)").font(.caption.monospacedDigit()).foregroundStyle(.tertiary)
            }
        }
        .fixedSize()
    }
}

struct WindowReader: NSViewRepresentable {
    let found: (NSWindow) -> Void

    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        DispatchQueue.main.async { [weak view] in
            if let window = view?.window { found(window) }
        }
        return view
    }

    func updateNSView(_ view: NSView, context: Context) {
        if let window = view.window {
            DispatchQueue.main.async { found(window) }
        }
    }
}

struct PaneView: View {
    let model: Model
    let tab: UUID
    let pane: Pane
    let focus: UInt64
    let split: Bool

    var body: some View {
        switch pane {
        case .session(let session):
            VStack(spacing: 0) {
                if split {
                    PaneHeader(row: model.row(session), focused: session == focus)
                }
                Group {
                    if let row = model.row(session), !row.running {
                        Stopped(model: model, row: row)
                    } else {
                        if model.ghostty(session) {
                            GhosttyPane(model: model, session: session, focused: session == focus && model.finding != session) {
                                model.focus(session, in: tab)
                            }
                        } else {
                            TerminalPane(model: model, session: session, focused: session == focus && model.finding != session) {
                                model.focus(session, in: tab)
                            }
                        }
                    }
                }
                .overlay(alignment: .topTrailing) {
                    if model.finding == session {
                        FindBar(model: model, session: session).padding(8)
                    }
                }
                .overlay(alignment: .top) {
                    if let progress = model.row(session)?.progress {
                        ProgressStrip(progress: progress)
                    }
                }
                .overlay(alignment: .bottom) {
                    if let row = model.row(session), row.running, let command = row.resume {
                        ResumeBar(command: command) { model.resume(session, command) }.padding(12)
                    }
                }
            }
        case .split(let axis, let parts):
            Split(axis: axis, parts: parts) { PaneView(model: model, tab: tab, pane: $0, focus: focus, split: split) }
        }
    }
}

struct Split<Content: View>: View {
    let axis: Axis
    let parts: [Pane]
    @ViewBuilder let content: (Pane) -> Content
    @State private var shares: [CGFloat] = []
    @State private var base: [CGFloat]?

    var body: some View {
        GeometryReader { geometry in
            let across = axis == .across
            let length = (across ? geometry.size.width : geometry.size.height) - CGFloat(parts.count - 1)
            let current = shares.count == parts.count ? shares : Array(repeating: 1 / CGFloat(parts.count), count: parts.count)
            let layout = across ? AnyLayout(HStackLayout(spacing: 0)) : AnyLayout(VStackLayout(spacing: 0))
            layout {
                ForEach(Array(parts.enumerated()), id: \.element.sessions.first) { index, part in
                    content(part)
                        .frame(
                            width: across ? current[index] * length : geometry.size.width,
                            height: across ? geometry.size.height : current[index] * length
                        )
                    if index < parts.count - 1 {
                        Divider()
                            .overlay {
                                Color.clear
                                    .frame(width: across ? 7 : nil, height: across ? nil : 7)
                                    .contentShape(Rectangle())
                                    .onHover { inside in
                                        let cursor: NSCursor = across ? .resizeLeftRight : .resizeUpDown
                                        inside ? cursor.push() : NSCursor.pop()
                                    }
                                    .gesture(DragGesture(minimumDistance: 1, coordinateSpace: .named("split")).onChanged { drag in
                                        let from = base ?? current
                                        base = from
                                        let moved = (across ? drag.translation.width : drag.translation.height) / max(length, 1)
                                        let pair = from[index] + from[index + 1]
                                        var next = from
                                        next[index] = min(max(from[index] + moved, 0.1), pair - 0.1)
                                        next[index + 1] = pair - next[index]
                                        shares = next
                                    }.onEnded { _ in base = nil })
                            }
                    }
                }
            }
        }
        .coordinateSpace(.named("split"))
        .onChange(of: parts.count) { shares = [] }
    }

}

struct FindBar: View {
    @Bindable var model: Model
    let session: UInt64
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
            TextField(.findField, text: $model.query)
                .textFieldStyle(.plain)
                .frame(width: 180)
                .focused($focused)
                .onSubmit { model.findAgain(backward: true) }
                .onChange(of: model.query) { model.findAgain(backward: true) }
                .onKeyPress(.escape) {
                    model.endFind()
                    return .handled
                }
            if model.found == false, !model.query.isEmpty {
                Text(.noMatches).font(.caption).foregroundStyle(.secondary)
            } else if let finds = model.finds, let selected = finds.selected, model.finding == session {
                Text(.findCount(selected + 1, finds.total)).font(.caption).foregroundStyle(.secondary).monospacedDigit()
            }
            Button(.findPrevious, systemImage: "chevron.up") { model.findAgain(backward: true) }
                .labelStyle(.iconOnly).buttonStyle(.borderless)
            Button(.findNext, systemImage: "chevron.down") { model.findAgain(backward: false) }
                .labelStyle(.iconOnly).buttonStyle(.borderless)
            Button(.done) { model.endFind() }.buttonStyle(.borderless)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .glassEffect(in: .capsule)
        .onAppear {
            focused = true
            if !model.query.isEmpty { model.findAgain(backward: true) }
        }
    }
}

struct RecordingCapsule: View {
    let model: Model
    let recording: Recording

    var body: some View {
        HStack(spacing: 10) {
            if recording.transcribing {
                ProgressView().controlSize(.small)
                Text(.transcribing)
            } else {
                Circle().fill(.red).frame(width: 8, height: 8)
                Text(verbatim: String(format: "%d:%02d", Int(recording.seconds) / 60, Int(recording.seconds) % 60))
                    .monospacedDigit()
                HStack(spacing: 2) {
                    ForEach(Array(recording.levels.suffix(12).enumerated()), id: \.offset) { _, level in
                        Capsule().fill(.red).frame(width: 2, height: 3 + CGFloat(min(level, 1)) * 14)
                    }
                }
                .frame(height: 18)
                Text(.voiceToInsert).foregroundStyle(.secondary)
            }
            Button(.discardRecording, systemImage: "xmark") { model.discardDictation() }
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
        }
        .font(.callout)
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .glassEffect(in: .capsule)
    }
}

struct ProblemsButton: View {
    let problems: [DaemonIssue]
    @State private var shown = false

    var body: some View {
        Button(.problems, systemImage: "exclamationmark.triangle.fill") { shown.toggle() }
            .foregroundStyle(.orange)
            .popover(isPresented: $shown, arrowEdge: .bottom) {
                VStack(alignment: .leading, spacing: 12) {
                    ForEach(Array(problems.enumerated()), id: \.offset) { _, problem in
                        VStack(alignment: .leading, spacing: 4) {
                            Text(words(problem.kind))
                            Text(verbatim: problem.place).font(.caption.monospaced()).foregroundStyle(.secondary)
                            Text(verbatim: problem.detail).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
                .padding(16)
                .frame(width: 380, alignment: .leading)
            }
    }

    private func words(_ kind: String) -> LocalizedStringResource {
        switch kind {
        case "state_set_aside": .problemStateSetAside
        case "state_unreadable": .problemStateUnreadable
        case "state_not_written": .problemStateNotWritten
        case "remote_listen": .problemRemoteListen
        case "rolled_back": .problemRolledBack
        default: .problemRemoteIdentity
        }
    }
}

struct ResumeBar: View {
    let command: String
    let resume: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(.resumeNote)
                Text(verbatim: command).font(.caption.monospaced()).foregroundStyle(.secondary)
            }
            Button(.resume, action: resume).keyboardShortcut(.defaultAction)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .glassEffect(in: .rect(cornerRadius: 14))
    }
}

struct Stopped: View {
    let model: Model
    let row: SessionRow

    var body: some View {
        ContentUnavailableView {
            Label {
                row.folderMissing ? Text(.folderUnavailable(path: row.cwd)) : Text(.processFailed)
            } icon: {
                Image(systemName: row.folderMissing ? "folder.badge.questionmark" : "exclamationmark.triangle")
            }
        } description: {
            if let failed = row.failed { Text(verbatim: failed) }
        } actions: {
            Button(.retry) { model.core.restartSession(host: local, session: row.id, folder: nil) }
            if row.folderMissing {
                Button(.chooseFolder) { choose() }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.begin { answer in
            guard answer == .OK, let url = panel.url else { return }
            MainActor.assumeIsolated { model.core.restartSession(host: local, session: row.id, folder: url.path) }
        }
    }
}

struct PaneHeader: View {
    let row: SessionRow?
    let focused: Bool

    var body: some View {
        HStack(spacing: 6) {
            AgentBadge(signal: signal(row?.agent), size: 11)
            Text(verbatim: row?.name ?? "").fontWeight(.semibold)
            if let row {
                line(status(of: row)).foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
        .font(.caption)
        .lineLimit(1)
        .padding(.horizontal, 8)
        .frame(height: 24)
        .opacity(focused ? 1 : 0.6)
        .background(.bar)
    }
}

struct Questions: ViewModifier {
    let model: Model
    let tab: UUID?
    @State private var draft = ""

    func body(content: Content) -> some View {
        content
            .alert(Text(.renameSession), isPresented: shown(\.renaming), presenting: model.renaming) { session in
                TextField(.sessionName, text: $draft)
                Button(role: .cancel) {}
                Button(.save) { model.rename(session, to: draft) }
            }
            .alert(Text(.stopTitle(session: name(model.stopping))), isPresented: shown(\.stopping), presenting: model.stopping) { session in
                Button(role: .cancel) {}
                Button(.stop, role: .destructive) { model.stop(session) }
            } message: { _ in
                Text(.stopMessage)
            }
            .alert(Text(.closeTitle(session: name(model.closing?.session))), isPresented: shownClosing, presenting: model.closing) { closing in
                Button(.stop, role: .destructive) { model.stop(closing.session) }.keyboardShortcut(.defaultAction)
                Button(role: .cancel) {}
            } message: { closing in
                Text(.closeMessage(program: closing.program))
            }
            .alert(Text(model.leaving.map { $0.tabs.count > 1 } == true ? .closeTabsTitle : .closeTabTitle), isPresented: shownLeaving, presenting: model.leaving) { leaving in
                Button(.stop, role: .destructive) { model.leave(leaving) }.keyboardShortcut(.defaultAction)
                Button(role: .cancel) {}
            } message: { leaving in
                let programs = leaving.programs.joined(separator: ", ")
                Text(leaving.tabs.count > 1 ? .closeTabsMessage(programs: programs) : .closeTabMessage(programs: programs))
            }
            .onChange(of: model.renaming) { _, session in
                draft = session.flatMap(model.row)?.name ?? ""
            }
    }

    private func name(_ session: UInt64?) -> String {
        session.flatMap(model.row)?.name ?? ""
    }

    private func shown(_ key: ReferenceWritableKeyPath<Model, UInt64?>) -> Binding<Bool> {
        Binding(get: { model.asking == tab && model[keyPath: key] != nil }, set: { if !$0 { model[keyPath: key] = nil } })
    }

    private var shownLeaving: Binding<Bool> {
        Binding(get: { model.asking == tab && model.leaving != nil }, set: { if !$0 { model.leaving = nil } })
    }

    private var shownClosing: Binding<Bool> {
        Binding(get: { model.asking == tab && model.closing != nil }, set: { if !$0 { model.closing = nil } })
    }
}
