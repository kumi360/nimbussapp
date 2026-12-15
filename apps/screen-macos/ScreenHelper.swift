import AppKit
import ApplicationServices
import CoreGraphics
@preconcurrency import WebRTC

/// Serves the host's screen requests (see `host/src/screen/mod.rs` for the protocol).
@MainActor
final class ScreenHelper {
    private let link = HostLink {
        try SignedPeer.connect(path: ScreenHelperMain.home + "/screen.sock", identifier: ScreenHelperMain.hostID)
    }
    let input = InputInjector()
    private let driver = Driver()
    private var sessions: [String: Session] = [:]
    private let badge = ViewingBadge()
    /// The holder whose badge shows: the only one `computer` serves.
    private var computer: String?
    /// Holders the user stopped from the badge: they never show it again.
    private var stopped: [String] = []
    /// `computerStopped` notices made while the host link was down.
    private var unsentStops: [[String: String]] = []
    /// Hides the badge after `idleTimeout` without an action.
    private var idle: Task<Void, Never>?
    private static let idleTimeout: Duration = .seconds(30)
    private static let userStopped = HelperError("The user stopped computer use on this Mac.")
    /// Where installed apps live; `desktop_launch` opens nothing else.
    private static let appFolders = ["/Applications", "/Applications/Utilities", "/System/Applications",
                                     "/System/Applications/Utilities", NSHomeDirectory() + "/Applications"]

    init() {
        link.handler = { [unowned self] method, params in try await self.handle(method, params) }
        link.onConnect = { [unowned self] in
            // The host lost every session when we dropped.
            closeAll()
            // Stops made while the link was down reach the host before anything else.
            for stop in unsentStops { link.notify("computerStopped", stop) }
            unsentStops = []
            sendStatus()
        }
        link.onDisconnect = { [unowned self] in closeAll() }
        badge.onUserStop = { [unowned self] in
            if let holder = computer {
                stopped = Array((stopped + [holder]).suffix(64))
                stopComputer(cause: .user)
            } else {
                closeAll()
            }
        }
        // Losing the warning stops the action; phone viewers stay.
        badge.onOccluded = { [unowned self] in stopComputer(cause: .hidden) }
    }

    /// Why this Mac stopped a holder: only `user` (the badge's Stop) ends the turn for good.
    private enum StopCause: String {
        case user, hidden
    }

    /// Tells the host `holder` was stopped on this Mac; kept for the next connection if the link is down.
    private func reportStopped(_ holder: String, reason: String) {
        let stop = ["holder": holder, "reason": reason]
        guard link.isConnected else {
            unsentStops = Array((unsentStops + [stop]).suffix(64))
            return
        }
        link.notify("computerStopped", stop)
    }

    func start() {
        let captureAtLaunch = CGPreflightScreenCaptureAccess()
        link.start()
        NotificationCenter.default.addObserver(forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.sendStatus() }
        }
        // Permission grants don't notify: poll, cheaply, and report changes.
        Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(3))
                self?.sendStatus()
                // A process keeps the screen-recording answer it saw at launch, so a grant made
                // while we run never shows up here. Ask a fresh process; once it's granted, quit
                // and let Nimbus start us again with capture working.
                if !captureAtLaunch, await Self.captureGrantedNow() {
                    self?.closeAll()
                    exit(0)
                }
            }
        }
    }

    private func handle(_ method: String, _ p: [String: Any]) async throws -> Any {
        switch method {
        case "deviceBegin":
            return try await beginComputer(p)
        case "deviceEnd":
            // `forget`: the holder's turn ended, so its next turn (same local holder) may use the computer again.
            if p["forget"] as? Bool == true, let holder = p["holder"] as? String { stopped.removeAll { $0 == holder } }
            guard let holder = p["holder"] as? String, computer == holder else { return ["active": false] }
            stopComputer()
            return ["active": true]
        case "requestPermission":
            guard let permission = p["permission"] as? String else { throw HelperError("permission is required") }
            try ScreenPermissions.request(permission)
            sendStatus()
            return [String: Any]()
        case "answer":
            guard let id = p["session"] as? String, let sdp = p["sdp"] as? String else { throw HelperError("session and sdp are required") }
            if let s = sessions[id] { return ["sdp": try await s.answer(offer: sdp)] }
            let iceServers = (p["iceServers"] as? [[String: Any]] ?? []).compactMap { value -> RTCIceServer? in
                guard let urls = value["urls"] as? [String], !urls.isEmpty else { return nil }
                return RTCIceServer(urlStrings: urls, username: value["username"] as? String, credential: value["credential"] as? String)
            }
            let s = Session(id: id, display: display(p["display"]), helper: self, iceServers: iceServers,
                            encoding: Encoding(p), trickle: p["trickle"] as? Bool ?? false)
            sessions[id] = s
            do {
                let answer = try await s.answer(offer: sdp)
                badge.update(viewers: sessions.count)
                return ["sdp": answer]
            } catch {
                sessions[id] = nil
                s.close()
                throw error
            }
        case "candidate":
            guard let id = p["session"] as? String, let session = sessions[id],
                  let candidate = p["candidate"] as? [String: Any]
            else { throw HelperError("unknown screen session") }
            try await session.candidate(candidate)
            return [String: Any]()
        case "tune":
            guard let id = p["session"] as? String, let session = sessions[id] else { throw HelperError("unknown screen session") }
            try await session.retune(Encoding(p))
            return [String: Any]()
        case "close":
            if let id = p["session"] as? String, let s = sessions.removeValue(forKey: id) {
                s.close()
                badge.update(viewers: sessions.count)
            }
            return [String: Any]()
        case "closeAll":
            closeAll()
            return [String: Any]()
        case "focusedField":
            return try AXTree.focusedField(pid: (p["pid"] as? NSNumber).map { pid_t($0.int32Value) })
        case "cancelComputer":
            if let request = p["request"] as? Int { driver.cancel(request) } else { stopComputer() }
            return [String: Any]()
        case "computer":
            return try await act(p)
        default:
            throw HelperError("unknown method \(method)")
        }
    }

    /// One action, only for the holder whose notice and Stop button are on screen.
    private func act(_ p: [String: Any]) async throws -> Any {
        guard let holder = p["holder"] as? String, !stopped.contains(holder)
        else { throw Self.userStopped }
        guard computer == holder, badge.computerVisible
        else { throw HelperError("Computer use stopped or unavailable.") }
        guard CGPreflightScreenCaptureAccess(), AXIsProcessTrusted() else {
            throw HelperError("Set up Computer access in Nimbus → Settings on this computer first.")
        }
        armIdle(holder)
        if p["name"] as? String == "desktop_launch" {
            guard let app = (p["arguments"] as? [String: Any])?["app"] as? String, Self.installed(app)
            else { throw HelperError("That app isn't installed on this Mac.") }
        }
        let menu = p["menu"] as? [String: Any]
        if let menu { try Self.mayPress(menu) }
        let arguments = p["arguments"] as? [String: Any]
        let menubar = p["name"] as? String == "desktop_snapshot" && arguments?["surface"] as? String == "menubar"
        let app = menubar ? arguments?["app"] as? String : nil
        let target = app.flatMap(Self.soleApp)
        let before = Self.frontmost()
        // The driver refuses a ref outside the session that read it and stamps its session (`nimbusDriver`).
        let result: Any
        do { result = try await driver.call(p) } catch {
            // A badge Stop mid-step fails the step as the user's, not as a driver fault.
            throw stopped.contains(holder) ? Self.userStopped : error
        }
        if stopped.contains(holder) { throw Self.userStopped }
        // Another holder may have taken the badge meanwhile: never reset its idle timer.
        if computer == holder { armIdle(holder) }
        guard var reply = result as? [String: Any] else { return result }
        if let app, let target, Self.boundRead(reply, app: app, to: target) {
            reply["nimbusTarget"] = ["pid": Int(target.processIdentifier)]
        }
        if menu != nil { reply["nimbusFrontmost"] = ["before": before ?? "", "after": Self.frontmost() ?? ""] }
        return reply
    }

    /// A projected menu item may be pressed: File > New, or Quit of exactly the process its read was bound to, never
    /// the app in front (by pid) or one that is gone.
    private static func mayPress(_ menu: [String: Any]) throws {
        switch menu["kind"] as? String {
        case "new":
            return
        case "quit":
            guard let pid = (menu["pid"] as? Int).flatMap({ pid_t(exactly: $0) }), pid > 0,
                  let app = NSRunningApplication(processIdentifier: pid), !app.isTerminated
            else { throw HelperError("That app's menubar is out of date. Read it again.") }
            guard let front = NSWorkspace.shared.frontmostApplication?.processIdentifier
            else { throw HelperError("No app is known to be in front, so nothing quits.") }
            guard front != pid else {
                throw HelperError("\(app.localizedName ?? "That app") is the app in front, which the user may be using: it stays open.")
            }
        default:
            throw HelperError("Unsupported menu item.")
        }
    }

    /// The one running process `app` names by agent-desktop's own rule (exact name or bundle ID, any case); none
    /// when no process or several do.
    private static func soleApp(_ app: String) -> NSRunningApplication? {
        let named = NSWorkspace.shared.runningApplications.filter { running in
            !running.isTerminated && running.processIdentifier > 0
                && [running.localizedName, running.bundleIdentifier].contains { $0?.caseInsensitiveCompare(app) == .orderedSame }
        }
        return named.count == 1 ? named.first : nil
    }

    /// The menubar read came from `target`: still the only process `app` names, the same launch, and the one the
    /// driver reports it read.
    private static func boundRead(_ reply: [String: Any], app: String, to target: NSRunningApplication) -> Bool {
        let read = ((reply["structuredContent"] as? [String: Any])?["data"] as? [String: Any])?["app"] as? String
        guard reply["isError"] as? Bool == false, let after = soleApp(app), let read, let name = target.localizedName
        else { return false }
        return after.processIdentifier == target.processIdentifier && after.launchDate == target.launchDate
            && read.caseInsensitiveCompare(name) == .orderedSame
    }

    private static func frontmost() -> String? {
        NSWorkspace.shared.frontmostApplication?.localizedName
    }

    /// An app bundle in one of the standard app folders, by bundle ID or by name.
    private static func installed(_ app: String) -> Bool {
        guard !app.isEmpty, !app.contains("/"), !app.contains(":") else { return false }
        let inFolder = { (url: URL) in
            appFolders.contains { url.deletingLastPathComponent().standardizedFileURL.path == $0 }
        }
        if let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: app), inFolder(url) { return true }
        return appFolders.contains { FileManager.default.fileExists(atPath: "\($0)/\(app).app") }
    }

    /// Shows `holder`'s badge, replacing another holder's, and plays the warning before its first action.
    private func beginComputer(_ params: [String: Any]) async throws -> [String: Bool] {
        guard let holder = params["holder"] as? String, !holder.isEmpty,
              CGPreflightScreenCaptureAccess(), AXIsProcessTrusted()
        else { throw HelperError("Computer use unavailable.") }
        guard !stopped.contains(holder) else { throw Self.userStopped }
        if computer == holder, badge.computerVisible {
            armIdle(holder)
            return ["visible": true]
        }
        if computer != nil { stopComputer() }
        let name = (params["name"] as? String).map { String($0.prefix(48)) }.flatMap { $0.isEmpty ? nil : $0 }
        computer = holder
        badge.update(viewers: sessions.count, computer: true, name: name ?? "Nimbus", holder: holder)
        armIdle(holder)
        // Start the warning interval only once the panel has appeared. Keep Stop responsive.
        try await Task.sleep(for: .milliseconds(100))
        if computer == holder, badge.computerVisible {
            try await Task.sleep(for: .seconds(2))
        }
        guard computer == holder, badge.computerVisible else {
            if computer == holder { stopComputer() }
            throw HelperError("Computer use stopped or indicator unavailable.")
        }
        armIdle(holder)
        return ["visible": true]
    }

    /// The badge goes after `idleTimeout` without an action, even if the host never ends it.
    private func armIdle(_ holder: String) {
        idle?.cancel()
        idle = Task { [weak self] in
            do { try await Task.sleep(for: Self.idleTimeout) } catch { return }
            if self?.computer == holder { self?.stopComputer() }
        }
    }

    /// Ends the holder's badge and driver; a stop made on this Mac (`cause`) is also reported to the host.
    private func stopComputer(cause: StopCause? = nil) {
        idle?.cancel()
        idle = nil
        driver.stop()
        guard let holder = computer else { return }
        computer = nil
        badge.update(viewers: sessions.count, computer: false)
        if let cause { reportStopped(holder, reason: cause.rawValue) }
    }

    func candidate(session: String, candidate: [String: Any]) {
        guard sessions[session] != nil else { return }
        link.notify("candidate", ["session": session, "candidate": candidate])
    }

    func sessionConnected(_ session: Session) {
        guard sessions[session.id] === session else { return }
        link.notify("session", ["session": session.id, "state": "connected"])
    }

    func sessionStats(_ session: Session, _ sample: [String: Any]) {
        guard sessions[session.id] === session else { return }
        link.notify("stats", sample.merging(["session": session.id]) { $1 })
    }

    func sessionEnded(_ id: String) {
        guard let s = sessions.removeValue(forKey: id) else { return }
        s.close()
        badge.update(viewers: sessions.count)
        link.notify("session", ["session": id, "state": "closed"])
    }

    func closeAll() {
        computer = nil
        idle?.cancel()
        idle = nil
        driver.stop()
        for (id, s) in sessions {
            s.close()
            link.notify("session", ["session": id, "state": "closed"])
        }
        sessions = [:]
        badge.update(viewers: 0, computer: false)
    }

    /// Runs this binary with `--probe-capture`: a new process reads the current grant.
    private static func captureGrantedNow() async -> Bool {
        let exe = ScreenHelperMain.executable
        let p = Process()
        p.executableURL = exe
        p.arguments = ["--probe-capture"]
        return await withCheckedContinuation { c in
            p.terminationHandler = { c.resume(returning: $0.terminationStatus == 0) }
            do { try p.run() } catch { c.resume(returning: false) }
        }
    }

    private func display(_ v: Any?) -> CGDirectDisplayID {
        (v as? NSNumber)?.uint32Value ?? CGMainDisplayID()
    }

    // MARK: status

    private func sendStatus() {
        var ids = [CGDirectDisplayID](repeating: 0, count: 16)
        var count: UInt32 = 0
        CGGetActiveDisplayList(UInt32(ids.count), &ids, &count)
        let main = CGMainDisplayID()
        let displays: [[String: AnyHashable]] = ids.prefix(Int(count)).map { id in
            let b = CGDisplayBounds(id)
            let name = NSScreen.screens.first { ($0.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value == id }?.localizedName
            return ["id": Int(id), "name": name ?? "Display", "width": b.width, "height": b.height, "main": id == main]
        }
        let status: [String: AnyHashable] = [
            "platform": "macos",
            "permissionApp": ScreenHelperMain.dev ? "Nimbus Dev" : "Nimbus",
            "displays": displays,
            "capture": CGPreflightScreenCaptureAccess(),
            "trickle": true,
            "input": AXIsProcessTrusted(),
        ]
        guard link.isConnected else { return }
        link.notify("status", status.merging(["checkedAt": Int(Date().timeIntervalSince1970 * 1000)]) { $1 })
    }
}

@main
enum ScreenHelperMain {
    @MainActor static var helper: ScreenHelper?
    static let executable = URL(fileURLWithPath: CommandLine.arguments[0]).resolvingSymlinksInPath()
    static let dev = Bundle(url: executable.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent())?.bundleIdentifier == "app.nimbus.mac.dev"
    static let appID = dev ? "app.nimbus.mac.dev" : "app.nimbus.mac"
    // The production Keychain ACL follows the original signing ID, not the launchd service label.
    static let hostID = dev ? "app.nimbus.mac.dev.host" : "codync-host"
    static let home = CommandLine.arguments[2]

    @MainActor
    static func main() {
        let probing = CommandLine.arguments.contains("--probe-capture")
        guard SignedPeer.matches([kSecGuestAttributePid as String: getppid()], identifier: probing ? appID + ".capture" : appID) else { exit(77) }
        if probing { exit(CGPreflightScreenCaptureAccess() ? 0 : 1) }
        guard CommandLine.arguments.count == 3, CommandLine.arguments[1] == "--data-dir", !home.isEmpty else { exit(64) }
        FileHandle.standardInput.readabilityHandler = { _ in
            DispatchQueue.main.async {
                Self.helper?.closeAll()
                exit(0)
            }
        }
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        let helper = ScreenHelper()
        Self.helper = helper
        helper.start()
        app.run()
    }
}
