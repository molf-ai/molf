import SwiftUI

struct SessionView: View {
    let host: String
    let session: UInt64

    @EnvironmentObject private var model: MolfModel
    @State private var input = ""

    var body: some View {
        VStack(spacing: 0) {
            screen
            HStack(spacing: 8) {
                TextField("type here", text: $input, onCommit: send)
                    .textFieldStyle(.roundedBorder)
                    .autocorrectionDisabled()
                    .textInputAutocapitalization(.never)
                Button("↵") {
                    model.core.key(host: host, session: session, key: "enter", mods: 0, text: nil)
                    input = ""
                }
            }
            .padding(8)
        }
        .navigationTitle(title)
        .onAppear {
            model.core.markSeen(host: host, session: session)
            model.core.attach(host: host, session: session, cols: 50, rows: 30)
        }
        .onDisappear {
            model.core.detach(host: host, session: session)
        }
    }

    private var title: String {
        if let row = model.sessionsByHost[host]?.first(where: { $0.id == session }) {
            return row.name.isEmpty ? "session \(row.id)" : row.name
        }
        return "session \(session)"
    }

    private var screen: some View {
        ScrollViewReader { proxy in
            ScrollView(.vertical) {
                Text(text)
                    .font(.system(size: 11, design: .monospaced))
                    .frame(maxWidth: .infinity, alignment: .topLeading)
                    .textSelection(.enabled)
                    .id("screen")
            }
            .onChange(of: generation) { _ in
                withAnimation(.linear(duration: 0.1)) {
                    proxy.scrollTo("screen", anchor: .bottom)
                }
            }
        }
    }

    private var generation: UInt64 {
        model.screens[session]?.generation ?? 0
    }

    private var text: String {
        guard let snapshot = model.screens[session] else { return "" }
        return snapshot.rows.map { row in
            let line = row.spans.map(\.text).joined()
            guard let last = line.lastIndex(where: { $0 != " " }) else { return "" }
            return String(line[...last])
        }
        .joined(separator: "\n")
    }

    private func send() {
        let typed = input
        input = ""
        model.core.text(host: host, session: session, text: typed + "\n")
    }
}
