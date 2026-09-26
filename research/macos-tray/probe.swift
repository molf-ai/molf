// What the WindowServer says is on screen for one process: run as
// `swift probe.swift PID` while the spike's `--tray` is alive. Window names
// need the Screen Recording permission; owner, layer and bounds do not, and
// layer 25 (kCGStatusWindowLevel) at the top edge is the menu bar's own.
import CoreGraphics
import Foundation

let pid = Int32(CommandLine.arguments.dropFirst().first ?? "0") ?? 0
let options: CGWindowListOption = [.optionOnScreenOnly]
guard let list = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]] else {
    print("no window list (no WindowServer connection?)")
    exit(1)
}
var shown = 0
for window in list {
    let owner = window[kCGWindowOwnerPID as String] as? Int32 ?? -1
    let layer = window[kCGWindowLayer as String] as? Int ?? -1
    let name = window[kCGWindowOwnerName as String] as? String ?? "?"
    let bounds = window[kCGWindowBounds as String] as? [String: Any] ?? [:]
    let number = window[kCGWindowNumber as String] as? Int ?? -1
    let onscreen = window[kCGWindowIsOnscreen as String] as? Bool ?? false
    // pid 0: the menu bar's layer; pid -1: everything on screen, for a diff.
    if owner == pid || (pid == 0 && layer == 25) || pid == -1 {
        print("pid=\(owner) owner=\(name) number=\(number) layer=\(layer) onscreen=\(onscreen) bounds=\(bounds)")
        shown += 1
    }
}
print("\(shown) window(s) of pid \(pid) on screen; \(list.count) on screen in total")
