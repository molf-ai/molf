import SwiftUI

struct ProgressStrip: View {
    let progress: ProgressRow

    private var tint: Color {
        switch progress.state {
        case .error: .red
        case .paused: .yellow
        case .normal, .indeterminate: .accentColor
        }
    }

    var body: some View {
        GeometryReader { space in
            ZStack(alignment: .leading) {
                Rectangle().fill(tint.opacity(0.18))
                if progress.state == .indeterminate {
                    Sweep(tint: tint, width: space.size.width)
                } else {
                    Rectangle().fill(tint)
                        .frame(width: space.size.width * Double(progress.percent ?? 100) / 100)
                        .animation(.easeOut(duration: 0.25), value: progress.percent)
                }
            }
            .clipped()
        }
        .frame(height: 3)
        .accessibilityElement()
        .accessibilityValue(Text(verbatim: progress.percent.map { "\($0)%" } ?? ""))
    }
}

private struct Sweep: View {
    let tint: Color
    let width: CGFloat
    @State private var across = false

    var body: some View {
        Rectangle().fill(tint)
            .frame(width: width * 0.3)
            .offset(x: across ? width : -width * 0.3)
            .animation(.linear(duration: 1.6).repeatForever(autoreverses: false), value: across)
            .onAppear { across = true }
    }
}
