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
                    TimelineView(.animation) { context in
                        let phase = context.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1.6) / 1.6
                        Rectangle().fill(tint)
                            .frame(width: space.size.width * 0.3)
                            .offset(x: (space.size.width * 1.3) * phase - space.size.width * 0.3)
                    }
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
