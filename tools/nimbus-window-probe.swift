// Prints the usable main windows of one process: on screen, normal layer, at least 400x300.
// Read-only (CGWindowList); needs no Accessibility grant and never moves the cursor or focus.
// Usage: swift tools/nimbus-window-probe.swift <pid>   (exit 0 = at least one usable window)
import CoreGraphics
import Foundation

guard CommandLine.arguments.count == 2, let pid = Int(CommandLine.arguments[1]) else {
    FileHandle.standardError.write(Data("usage: nimbus-window-probe <pid>\n".utf8))
    exit(2)
}
let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
var usable = 0
for window in windows where window[kCGWindowOwnerPID as String] as? Int == pid {
    let layer = window[kCGWindowLayer as String] as? Int ?? -1
    let alpha = window[kCGWindowAlpha as String] as? Double ?? 0
    let bounds = window[kCGWindowBounds as String] as? [String: Double] ?? [:]
    let width = bounds["Width"] ?? 0
    let height = bounds["Height"] ?? 0
    guard layer == 0, alpha > 0, width >= 400, height >= 300 else { continue }
    usable += 1
    print("window pid=\(pid) \(Int(width))x\(Int(height))@\(Int(bounds["X"] ?? 0)),\(Int(bounds["Y"] ?? 0))")
}
exit(usable > 0 ? 0 : 1)
