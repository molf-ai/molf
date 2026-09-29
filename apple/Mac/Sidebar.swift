import SwiftUI

struct Sidebar: View {
    let model: Model
    let tab: UUID?
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        let pinned = model.sessions.filter(\.pinned)
        let rest = model.sessions.filter { !$0.pinned }
        List(selection: selection) {
            if !pinned.isEmpty {
                Section(.pinned) {
                    ForEach(pinned, id: \.id, content: row)
                        .onMove { model.move($0, to: $1, pinned: true) }
                }
            }
            Section(.sessions) {
                ForEach(rest, id: \.id, content: row)
                    .onMove { model.move($0, to: $1, pinned: false) }
            }
        }
        .listStyle(.sidebar)
    }

    private var selection: Binding<UInt64?> {
        Binding(get: { tab.flatMap { model.tabs[$0]?.focus } }, set: { session in
            guard let session else { return }
            open(session)
        })
    }

    private func open(_ session: UInt64) {
        guard !model.reveal(session) else { return }
        openWindow(value: model.open(session, joining: tab.flatMap(model.window)))
    }

    private func row(_ row: SessionRow) -> some View {
        let open = model.tab(showing: row.id) != nil
        return HStack(spacing: 8) {
            NeedsYouDot(shown: needsYou(row.agent)).scaleEffect(0.8)
            VStack(alignment: .leading, spacing: 1) {
                Text(verbatim: row.name).lineLimit(1)
                StatusText(status: status(of: row)).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer(minLength: 0)
            if !open {
                Text(.notOpen).font(.caption).foregroundStyle(.tertiary)
            }
        }
        .opacity(open ? 1 : 0.7)
        .padding(.vertical, 2)
        .contextMenu { actions(row, open: open) }
    }

    @ViewBuilder
    private func actions(_ row: SessionRow, open: Bool) -> some View {
        Button(.rename) { ask { model.renaming = row.id } }
        Button(row.pinned ? .unpin : .pin) { model.setPinned(row.id, !row.pinned) }
        Button(.resetName) { model.rename(row.id, to: nil) }
        Divider()
        if let tab, open, model.tab(showing: row.id) != tab {
            Button(.bringHere) { model.bring(row.id, to: tab) }
        }
        if !open {
            Button(.openInNewTab) { self.open(row.id) }
        }
        Divider()
        Button(.stopSession, role: .destructive) { ask { model.askStop(row.id) } }
    }

    private func ask(_ action: () -> Void) {
        model.asking = tab
        action()
    }
}
