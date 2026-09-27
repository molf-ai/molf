import SwiftUI

struct TerminalScreen: View {
    let model: Model
    let ref: SessionRef
    @State private var line = ""

    private let font = Font.custom("LilexNFM-Regular", size: 11)

    var body: some View {
        VStack(spacing: 0) {
            GeometryReader { geometry in
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(Array((model.screen?.rows ?? []).enumerated()), id: \.offset) { _, row in
                            HStack(spacing: 0) {
                                ForEach(Array(row.spans.enumerated()), id: \.offset) { _, span in
                                    Text(verbatim: span.text)
                                        .foregroundStyle(Color(rgb: span.fg ?? Palette.text))
                                        .background(span.bg.map { Color(rgb: $0) } ?? .clear)
                                }
                                Text(verbatim: " ")
                            }
                        }
                    }
                    .font(font)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .defaultScrollAnchor(.bottom)
                .onAppear { settle(geometry.size) }
                .onChange(of: geometry.size) { _, size in settle(size) }
            }
            .background(Color(rgb: Palette.terminal))
            HStack(spacing: 8) {
                TextField(.lineToSend, text: $line)
                    .textInputAutocapitalization(.never)
                    .onSubmit(submit)
                Button(.send, systemImage: "arrow.up", action: submit)
                    .labelStyle(.iconOnly)
            }
            .padding(8)
        }
        .navigationTitle(Text(verbatim: model.row(ref)?.name ?? ""))
        .navigationBarTitleDisplayMode(.inline)
    }

    private func settle(_ size: CGSize) {
        guard size.width > 0, size.height > 0 else { return }
        model.resize(cols: UInt16(max(20, size.width / 6.65)), rows: UInt16(max(6, size.height / 13.2)))
    }

    private func submit() {
        model.submit(line)
        line = ""
    }
}
