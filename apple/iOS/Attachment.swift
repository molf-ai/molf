import UIKit

func attachable(_ image: UIImage, longest: CGFloat = 2000) -> Data? {
    let pixels = CGSize(width: image.size.width * image.scale, height: image.size.height * image.scale)
    guard pixels.width > 0, pixels.height > 0 else { return nil }
    let factor = min(1, longest / max(pixels.width, pixels.height))
    let size = CGSize(width: (pixels.width * factor).rounded(), height: (pixels.height * factor).rounded())
    let format = UIGraphicsImageRendererFormat()
    format.scale = 1
    format.opaque = true
    let drawn = UIGraphicsImageRenderer(size: size, format: format).image { _ in
        image.draw(in: CGRect(origin: .zero, size: size))
    }
    return drawn.jpegData(compressionQuality: 0.85)
}

func pixels(_ image: UIImage) -> String {
    "\(Int(image.size.width * image.scale))x\(Int(image.size.height * image.scale))"
}

extension Duration {
    var milliseconds: Int64 {
        components.seconds * 1000 + components.attoseconds / 1_000_000_000_000_000
    }
}
