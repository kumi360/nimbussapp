import AppKit
import SwiftUI

/// The same nonactivating indicator for phone viewers and scoped computer use.
@MainActor
final class ViewingBadge: NSObject, NSWindowDelegate {
    /// The user pressed its Stop / Disconnect button.
    var onUserStop: (() -> Void)?
    /// The computer-use notice stopped being visible.
    var onOccluded: (() -> Void)?
    private var panel: NSPanel?
    private let model = BadgeModel()

    var computerVisible: Bool {
        guard model.computer, let panel, let screen = panel.screen else { return false }
        return panel.isVisible && panel.isOnActiveSpace && panel.occlusionState.contains(.visible)
            && panel.alphaValue == 1 && screen.visibleFrame.contains(panel.frame) && !panel.isKeyWindow
    }

    func windowDidChangeOcclusionState(_ notification: Notification) {
        // Losing the warning cancels the action even if the panel later comes back.
        if model.computer, let panel, !panel.occlusionState.contains(.visible) { onOccluded?() }
    }

    /// `holder` is the host's holder ID (`node:<server>:<turn>` for a server's turn); it is exposed to
    /// accessibility so the badge names exactly who controls this Mac.
    func update(viewers: Int, computer: Bool? = nil, name: String? = nil, holder: String? = nil) {
        if let computer {
            model.computer = computer
            model.holder = computer ? holder : nil
        }
        if let name { model.name = name }
        model.viewers = viewers
        guard viewers > 0 || model.computer else {
            panel?.orderOut(nil)
            return
        }
        let panel = panel ?? makePanel()
        self.panel = panel
        // Measure after SwiftUI has laid out the new text, or the pill gets clipped.
        panel.contentView?.layoutSubtreeIfNeeded()
        let size = panel.contentView?.fittingSize ?? NSSize(width: 220, height: 34)
        if let screen = NSScreen.main ?? NSScreen.screens.first {
            let f = screen.visibleFrame
            panel.setFrame(NSRect(x: f.midX - size.width / 2, y: f.maxY - size.height - 10, width: size.width, height: size.height), display: true)
        }
        panel.orderFrontRegardless()
        panel.displayIfNeeded()
    }

    private func makePanel() -> NSPanel {
        let panel = NSPanel(contentRect: NSRect(x: 0, y: 0, width: 220, height: 30), styleMask: [.nonactivatingPanel, .borderless], backing: .buffered, defer: false)
        panel.level = .statusBar
        panel.becomesKeyOnlyIfNeeded = true
        panel.delegate = self
        panel.collectionBehavior = [.canJoinAllSpaces, .stationary, .fullScreenAuxiliary]
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = false
        let host = NSHostingView(rootView: BadgeView(model: model) { [weak self] in self?.onUserStop?() })
        host.sizingOptions = [.intrinsicContentSize]
        host.wantsLayer = true
        host.layer?.backgroundColor = .clear
        panel.contentView = host
        return panel
    }
}

@MainActor
@Observable
private final class BadgeModel {
    var viewers = 0
    var computer = false
    /// Who is using the computer: the holder the host named.
    var name = "Nimbus"
    /// The holder whose badge this is, when `computer`.
    var holder: String?

    /// Who controls this Mac: the server and turn for a server's holder, else the local holder.
    var controller: String {
        guard computer, let holder else { return "" }
        let parts = holder.split(separator: ":", omittingEmptySubsequences: false)
        if parts.count == 3, parts[0] == "node" { return "Server \(parts[1]), turn \(parts[2])" }
        return "This Mac, holder \(holder)"
    }

    var title: String {
        let phone = viewers == 1 ? "Phone is viewing" : "\(viewers) viewers"
        guard computer else { return phone }
        return "\(name) is using this computer" + (viewers > 0 ? " · \(phone)" : "")
    }

    var action: String { computer ? "Stop computer use" : "Disconnect" }
}

private struct BadgeView: View {
    let model: BadgeModel
    let disconnect: () -> Void
    @State private var pulse = false
    @State private var hovering = false

    var body: some View {
        HStack(spacing: 8) {
            // A live dot, like the system's recording indicator.
            Circle()
                .fill(Color.white)
                .frame(width: 7, height: 7)
                .opacity(pulse ? 0.35 : 1)
                .animation(.easeInOut(duration: 0.9).repeatForever(autoreverses: true), value: pulse)
                .onAppear { pulse = true }
            Text(model.title)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(.white)
                .help(model.controller)
                .accessibilityIdentifier("nimbus-badge-title")
                .accessibilityValue(model.controller)
            Button(action: disconnect) {
                Image(systemName: "xmark")
                    .font(.system(size: 9, weight: .bold))
                    .foregroundStyle(.white.opacity(hovering ? 1 : 0.7))
                    .frame(width: 18, height: 18)
                    .background(Circle().fill(.white.opacity(hovering ? 0.22 : 0.12)))
            }
            .buttonStyle(.plain)
            .onHover { hovering = $0 }
            .help(model.action)
            .accessibilityLabel(model.action)
            .accessibilityIdentifier("nimbus-badge-stop")
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("nimbus-badge")
        .padding(.leading, 12)
        .padding(.trailing, 5)
        .padding(.vertical, 5)
        .background(Capsule().fill(Color.black.opacity(0.88)))
        .overlay(Capsule().strokeBorder(.white.opacity(0.14), lineWidth: 0.5))
        .fixedSize()
        .padding(2)
    }
}
