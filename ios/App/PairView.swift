import SwiftUI

struct PairView: View {
    let model: Model

    var body: some View {
        NavigationStack {
            ZStack {
                Palette.ground.ignoresSafeArea()
                Viewfinder()
                    .stroke(.white, style: StrokeStyle(lineWidth: 4, lineCap: .round))
                    .frame(width: 240, height: 240)
                    .offset(y: -60)
                VStack {
                    Spacer()
                    card
                }
            }
            .navigationTitle(.pairTitle)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button(role: .close) { model.sheet = nil }
                }
            }
        }
        .pairFailureAlert(model, shown: true)
    }

    private var card: some View {
        VStack(spacing: 6) {
            Text(.pairHint)
                .font(.system(size: 17, weight: .semibold))
            Text(withCode(.pairHowTo))
                .font(.system(size: 15))
                .foregroundStyle(Palette.secondary)
            if model.pairing {
                Label {
                    Text(.pairing)
                } icon: {
                    ProgressView().controlSize(.small)
                }
                .font(.system(size: 15))
                .foregroundStyle(Palette.secondary)
                .padding(.top, 6)
            }
            Button { pasteLink(model) } label: {
                Label(.pastePairingLink, systemImage: "doc.on.clipboard")
                    .font(.system(size: 17, weight: .semibold))
                    .frame(maxWidth: .infinity, minHeight: 50)
            }
            .buttonStyle(.bordered)
            .buttonBorderShape(.capsule)
            .tint(.white)
            .padding(.top, 14)
            .disabled(model.pairing)
        }
        .multilineTextAlignment(.center)
        .padding(EdgeInsets(top: 22, leading: 20, bottom: 20, trailing: 20))
        .background(Palette.card, in: RoundedRectangle(cornerRadius: 34, style: .continuous))
        .padding(.horizontal, 12)
        .padding(.bottom, 8)
    }
}

struct Viewfinder: Shape {
    func path(in rect: CGRect) -> Path {
        let arm: CGFloat = 42
        let radius: CGFloat = 24
        var path = Path()
        for (corner, dx, dy) in [
            (CGPoint(x: rect.minX, y: rect.minY), 1.0, 1.0),
            (CGPoint(x: rect.maxX, y: rect.minY), -1.0, 1.0),
            (CGPoint(x: rect.minX, y: rect.maxY), 1.0, -1.0),
            (CGPoint(x: rect.maxX, y: rect.maxY), -1.0, -1.0),
        ] {
            path.move(to: CGPoint(x: corner.x, y: corner.y + dy * arm))
            path.addLine(to: CGPoint(x: corner.x, y: corner.y + dy * radius))
            path.addQuadCurve(to: CGPoint(x: corner.x + dx * radius, y: corner.y), control: corner)
            path.addLine(to: CGPoint(x: corner.x + dx * arm, y: corner.y))
        }
        return path
    }
}
