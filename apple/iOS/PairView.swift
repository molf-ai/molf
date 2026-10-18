import AVFoundation
import SwiftUI
import UIKit

struct PairView: View {
    let model: Model
    @Environment(\.scenePhase) private var phase
    @State private var camera = AVCaptureDevice.authorizationStatus(for: .video)

    var body: some View {
        NavigationStack {
            ZStack {
                Theme.background.ignoresSafeArea()
                if camera == .authorized {
                    Scanner(enabled: !model.pairing && model.pairFailure == nil) { model.pair(link: $0) }
                        .ignoresSafeArea()
                }
                if camera == .denied || camera == .restricted {
                    cameraOff
                } else {
                    Viewfinder()
                        .stroke(Theme.text, style: StrokeStyle(lineWidth: 4, lineCap: .round))
                        .frame(width: 240, height: 240)
                        .offset(y: -60)
                }
                VStack {
                    Spacer()
                    card
                }
            }
            .navigationTitle(.pairTitle)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button(role: .close) { model.showPair = false }
                        .tint(.white)
                }
            }
        }
        .environment(\.colorScheme, .dark)
        .foregroundStyle(Theme.text, Theme.secondary, Theme.muted)
        .tint(Theme.accent)
        .pairFailureAlert(model, shown: true)
        .task {
            if camera == .notDetermined {
                camera = await AVCaptureDevice.requestAccess(for: .video) ? .authorized : .denied
            }
        }
        .onChange(of: phase) { _, phase in
            if phase == .active {
                camera = AVCaptureDevice.authorizationStatus(for: .video)
            }
        }
    }

    private var cameraOff: some View {
        VStack(spacing: 8) {
            Image(systemName: "video.slash")
                .font(.system(size: 44, weight: .light))
                .foregroundStyle(Theme.secondary)
            Text(.cameraOffTitle)
                .font(.system(size: 20, weight: .semibold))
                .padding(.top, 8)
            Text(.cameraOffMessage)
                .font(.system(size: 15))
                .foregroundStyle(Theme.secondary)
            Button {
                if let settings = URL(string: UIApplication.openSettingsURLString) {
                    UIApplication.shared.open(settings)
                }
            } label: {
                Text(.openSettings)
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(Theme.background)
                    .padding(.horizontal, 8)
                    .frame(minHeight: 44)
            }
            .buttonStyle(.glassProminent)
            .buttonBorderShape(.capsule)
            .tint(Theme.accent)
            .padding(.top, 12)
        }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 40)
        .offset(y: -80)
    }

    private var card: some View {
        VStack(spacing: 6) {
            Text(.pairHint)
                .font(.system(size: 17, weight: .semibold))
            Text(withCode(.pairHowTo, size: 14, color: Theme.text))
                .font(.system(size: 15))
                .foregroundStyle(Theme.secondary)
            if model.pairing {
                Label {
                    Text(.pairing)
                } icon: {
                    ProgressView().controlSize(.small)
                }
                .font(.system(size: 15))
                .foregroundStyle(Theme.secondary)
                .padding(.top, 6)
            }
            Button { pasteLink(model) } label: {
                Label(.pastePairingLink, systemImage: "doc.on.clipboard")
                    .font(.system(size: 17, weight: .semibold))
                    .frame(maxWidth: .infinity, minHeight: 50)
            }
            .buttonStyle(.glass)
            .buttonBorderShape(.capsule)
            .tint(Theme.text)
            .accessibilityIdentifier("pair-paste")
            .padding(.top, 14)
            .disabled(model.pairing)
        }
        .multilineTextAlignment(.center)
        .padding(EdgeInsets(top: 22, leading: 20, bottom: 20, trailing: 20))
        .background(Theme.surface, in: RoundedRectangle(cornerRadius: 34, style: .continuous))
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
