import AppKit
import CoreImage.CIFilterBuiltins
import SwiftUI

func qr(_ text: String) -> NSImage? {
    let filter = CIFilter.qrCodeGenerator()
    filter.message = Data(text.utf8)
    filter.correctionLevel = "M"
    guard let output = filter.outputImage?.transformed(by: CGAffineTransform(scaleX: 8, y: 8)),
          let image = CIContext().createCGImage(output, from: output.extent)
    else { return nil }
    return NSImage(cgImage: image, size: NSSize(width: output.extent.width / 2, height: output.extent.height / 2))
}

struct PairView: View {
    let model: Model
    @State private var pairing: Pairing?
    @State private var asking = true
    @State private var off = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        if off {
            VStack(alignment: .leading, spacing: 14) {
                Text(.pairRemoteOffTitle).font(.title2).bold()
                Text(.pairRemoteOffBody).fixedSize(horizontal: false, vertical: true)
                HStack {
                    Spacer()
                    Button(.cancel) { dismiss() }
                    Button(.turnOn) { turnOn() }.keyboardShortcut(.defaultAction)
                }
            }
            .padding(24)
            .frame(width: 460)
        } else {
            code
        }
    }

    private var code: some View {
        VStack(alignment: .leading, spacing: 18) {
            Text(.pairPhoneTitle).font(.title2).bold()
            HStack(alignment: .top, spacing: 24) {
                VStack(alignment: .leading, spacing: 14) {
                    step(1, .pairStepOpen)
                    step(2, .pairStepTap)
                    step(3, .pairStepPoint)
                }
                .frame(maxWidth: 260, alignment: .leading)
                Group {
                    if let pairing, let image = qr(pairing.link) {
                        Image(nsImage: image).interpolation(.none).resizable().frame(width: 200, height: 200)
                            .padding(10).background(.white, in: .rect(cornerRadius: 12))
                    } else {
                        ProgressView(.pairOpening).frame(width: 220, height: 220)
                    }
                }
            }
            if let pairing {
                Group {
                    if pairing.addrs.isEmpty {
                        Text(.pairAnyNetwork)
                    } else {
                        Text(.pairReach(addresses: pairing.addrs.joined(separator: ", ")))
                    }
                }
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Button(.copyLink) { if let pairing { model.copy(pairing.link) } }.disabled(pairing == nil)
                Button(.newCode) { ask() }.disabled(asking)
                Spacer()
                Button(.done) { dismiss() }.keyboardShortcut(.defaultAction)
            }
        }
        .padding(24)
        .frame(width: 560)
        .task { ask() }
        .task(id: pairing?.link) {
            guard let seconds = pairing?.expiresInSecs else { return }
            try? await Task.sleep(for: .seconds(seconds))
            if !Task.isCancelled { ask() }
        }
    }

    private func step(_ number: Int, _ text: LocalizedStringResource) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(verbatim: "\(number)").font(.callout.bold()).frame(width: 22, height: 22)
                .background(.quaternary, in: .circle)
            Text(text).fixedSize(horizontal: false, vertical: true)
        }
    }

    private func remoteOn() -> Bool {
        let values = (try? JSONSerialization.jsonObject(with: Data(model.core.settings(file: .daemon).utf8))) as? [String: Any]
        return (values?["remote"] as? [String: Any])?["enabled"] as? Bool == true
    }

    private func ask() {
        guard remoteOn() else {
            off = true
            return
        }
        asking = true
        let core = model.core
        Task {
            var fresh: Pairing?
            for _ in 0..<20 where fresh == nil {
                fresh = await Task.detached { core.openPairing(host: local) }.value
                if fresh == nil { try? await Task.sleep(for: .seconds(1)) }
            }
            asking = false
            if let fresh {
                pairing = fresh
            } else {
                dismiss()
            }
        }
    }

    private func turnOn() {
        _ = model.core.setSetting(file: .daemon, key: ["remote", "enabled"], value: "true")
        off = false
        ask()
    }
}
