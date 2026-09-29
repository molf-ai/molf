import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: CommandLine.arguments[1]) as CFURL, nil)!
let image = CGImageSourceCreateImageAtIndex(source, 0, nil)!
let side = image.width
let space = CGColorSpace(name: CGColorSpace.sRGB)!
let probe = CGContext(data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: side * 4, space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
probe.draw(image, in: CGRect(x: 0, y: 0, width: side, height: side))
let pixels = probe.data!.assumingMemoryBound(to: UInt8.self)
let at = (side / 2) * side * 4 + (side / 16) * 4
let fill = CGColor(srgbRed: CGFloat(pixels[at]) / 255, green: CGFloat(pixels[at + 1]) / 255, blue: CGFloat(pixels[at + 2]) / 255, alpha: 1)
print(String(format: "background #%02X%02X%02X", pixels[at], pixels[at + 1], pixels[at + 2]))
let flat = CGContext(data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: side * 4, space: space, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
flat.setFillColor(fill)
flat.fill(CGRect(x: 0, y: 0, width: side, height: side))
flat.draw(image, in: CGRect(x: 0, y: 0, width: side, height: side))
let destination = CGImageDestinationCreateWithURL(URL(fileURLWithPath: CommandLine.arguments[2]) as CFURL, UTType.png.identifier as CFString, 1, nil)!
CGImageDestinationAddImage(destination, flat.makeImage()!, nil)
CGImageDestinationFinalize(destination)
