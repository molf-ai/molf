import SwiftUI

struct SessionView: View {
    let host: String
    let session: UInt64

    @EnvironmentObject private var model: MolfModel
    @State private var input = ""

    private let font = Font.custom("Lilex Nerd Font Mono", size: 11)
    private let charWidth: CGFloat = 6.65
    private let lineHeight: CGFloat = 13.2

    private struct ScreenSize: Equatable {
        let cols: UInt16
        let rows: UInt16
    }

    var body: some View {
        VStack(spacing: 0) {
            screen
            keyRows
            inputLine
        }
        .navigationTitle(title)
        .onAppear {
            model.core.markSeen(host: host, session: session)
            model.loadExtraKeys(host: host)
            model.attach(host: host, session: session, cols: dims.cols, rows: dims.rows)
        }
        .onDisappear {
            model.core.detach(host: host, session: session)
        }
        .simultaneousGesture(DragGesture().onEnded { value in
            atBottom = value.translation.height < 0
        })
    }

    @State private var dims = ScreenSize(cols: 60, rows: 40)
    @State private var ctrl = false

    private var title: String {
        if let row = model.sessionsByHost[host]?.first(where: { $0.id == session }) {
            return row.name.isEmpty ? "session \(row.id)" : row.name
        }
        return "session \(session)"
    }

    private var screen: some View {
        GeometryReader { geo in
            ScrollViewReader { proxy in
                ScrollView(.vertical) {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(rows, id: \.index) { line in
                            lineView(line)
                                .id(line.index)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .topLeading)
                }
                .onAppear { settle(geometry: geo.size, proxy: proxy) }
                .onChange(of: geo.size) { _ in settle(geometry: geo.size, proxy: proxy) }
                .onChange(of: generation) { _ in
                    if atBottom, let target = scrollTarget {
                        proxy.scrollTo(target, anchor: .bottom)
                    }
                }
            }
        }
    }

    /// The pty takes the screen's real estate: computed from what the
    /// geometry settled on, and the view pinned to the prompt. Runs on the
    /// geometry's changes, not once: the push animation and the keyboard
    /// both move it.
    private func settle(geometry: CGSize, proxy: ScrollViewProxy) {
        if geometry.width > 0, geometry.height > 0 {
            let cols = UInt16(max(20, min(200, Int(geometry.width / charWidth))))
            let rows = UInt16(max(6, min(100, Int(geometry.height / lineHeight))))
            if (cols, rows) != (dims.cols, dims.rows) {
                dims = ScreenSize(cols: cols, rows: rows)
                model.core.resize(host: host, session: session, cols: cols, rows: rows)
            }
        }
        if let target = scrollTarget {
            proxy.scrollTo(target, anchor: .bottom)
        }
    }

    private struct Line: Identifiable {
        var id: Int { index }
        let index: Int
        let spans: [SpanSnapshot]
        let bg: UInt32
    }

    private var rows: [Line] {
        guard let snapshot = model.screens[session] else { return [] }
        return snapshot.rows.enumerated().map { offset, row in
            Line(index: offset, spans: row.spans, bg: snapshot.bg)
        }
    }

    private var bottomRow: Int {
        (model.screens[session]?.rows.count ?? 1) - 1
    }

    /// Where the view pins itself: the cursor's row when the screen knows
    /// it (the prompt lives there), the last row otherwise.
    private var scrollTarget: Int? {
        guard let snapshot = model.screens[session] else { return nil }
        if let cursor = snapshot.cursor {
            let index = Int(cursor.row) - Int(snapshot.firstRow)
            if index >= 0, index < snapshot.rows.count {
                return index
            }
        }
        return bottomRow
    }

    private var generation: UInt64 {
        model.screens[session]?.generation ?? 0
    }

    @State private var atBottom = true

    private func lineView(_ line: Line) -> some View {
        HStack(spacing: 0) {
            if line.spans.isEmpty {
                Text(" ").font(font)
            }
            ForEach(line.spans.indices, id: \.self) { index in
                let span = line.spans[index]
                Text(span.text)
                    .font(span.attrs & 1 != 0 ? font.bold() : font)
                    .foregroundColor(color(span.fg) ?? color(model.screens[session]?.fg))
                    .background(color(span.bg) ?? color(line.bg) ?? Color.black.opacity(0.001))
                    .strikethrough(span.attrs & 8 != 0)
                    .underline(span.attrs & 4 != 0)
            }
        }
        .font(font)
    }

    private func color(_ value: UInt32?) -> Color? {
        guard let value = value else { return nil }
        return Color(
            red: Double((value >> 16) & 255) / 255.0,
            green: Double((value >> 8) & 255) / 255.0,
            blue: Double(value & 255) / 255.0
        )
    }

    private var keyRows: some View {
        VStack(spacing: 2) {
            ForEach(model.extraRows.indices, id: \.self) { rowIndex in
                HStack(spacing: 4) {
                    ForEach(model.extraRows[rowIndex].keys.indices, id: \.self) { keyIndex in
                        let key = model.extraRows[rowIndex].keys[keyIndex]
                        Button(key.key) {
                            model.core.extraKey(
                                host: host,
                                session: session,
                                name: key.key,
                                mods: ctrl ? 2 : 0
                            )
                            ctrl = false
                        }
                        .font(.system(size: 12, design: .monospaced))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 5)
                        .background(Color(.secondarySystemFill), in: Capsule())
                    }
                    Spacer(minLength: 0)
                    if rowIndex == model.extraRows.indices.first {
                        Button("CTRL") { ctrl.toggle() }
                            .font(.system(size: 12, design: .monospaced))
                            .padding(.horizontal, 8)
                            .padding(.vertical, 5)
                            .background(ctrl ? Color.orange : Color(.secondarySystemFill), in: Capsule())
                    }
                }
            }
        }
        .padding(.horizontal, 6)
        .padding(.vertical, 2)
    }

    private var inputLine: some View {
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

    private func send() {
        let typed = input
        input = ""
        model.core.text(host: host, session: session, text: typed + "\n")
    }
}
