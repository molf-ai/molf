import AVFoundation
import SwiftUI
import UIKit

struct Scanner: UIViewRepresentable {
    let enabled: Bool
    let found: (String) -> Void

    func makeUIView(context: Context) -> ScannerView {
        ScannerView()
    }

    func updateUIView(_ view: ScannerView, context: Context) {
        view.enabled = enabled
        view.found = found
    }

    static func dismantleUIView(_ view: ScannerView, coordinator: ()) {
        view.stop()
    }
}

final class ScannerView: UIView, AVCaptureMetadataOutputObjectsDelegate {
    private let session = AVCaptureSession()
    var enabled = true
    var found: (String) -> Void = { _ in }

    override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }

    init() {
        super.init(frame: .zero)
        let preview = layer as? AVCaptureVideoPreviewLayer
        preview?.session = session
        preview?.videoGravity = .resizeAspectFill
        guard let camera = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: camera),
              session.canAddInput(input)
        else { return }
        session.addInput(input)
        let output = AVCaptureMetadataOutput()
        guard session.canAddOutput(output) else { return }
        session.addOutput(output)
        output.setMetadataObjectsDelegate(self, queue: .main)
        output.metadataObjectTypes = [.qr]
        let session = session
        DispatchQueue.global(qos: .userInitiated).async { session.startRunning() }
    }

    required init?(coder: NSCoder) { nil }

    func stop() {
        let session = session
        DispatchQueue.global(qos: .userInitiated).async { session.stopRunning() }
    }

    func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from connection: AVCaptureConnection) {
        let codes = objects.compactMap { ($0 as? AVMetadataMachineReadableCodeObject)?.stringValue }
        guard enabled, let link = codes.first(where: { $0.hasPrefix("molf://pair") }) else { return }
        enabled = false
        found(link)
    }
}
