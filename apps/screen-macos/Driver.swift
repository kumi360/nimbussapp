import Foundation

/// One private MCP session for the current holder. The Rust host owns tool and approval policy.
@MainActor
final class Driver {
    /// agent-desktop, leading its own process group. It stays unreaped until `stop()` has signalled that
    /// group, so neither its pid nor its group id can be reused by another process while it is held here.
    private var leader: pid_t?
    private var input: FileHandle?
    private var output: FileHandle?
    private var owner: String?
    /// The `--session` this leader was started with; set only while the leader is held here.
    private var session: String?
    private var pending: CheckedContinuation<Data, Error>?
    private var deadline: Task<Void, Never>?
    private var buffer = Data()
    private var sequence = 0

    func call(_ params: [String: Any]) async throws -> Any {
        guard pending == nil else { throw HelperError("Computer action already in progress.") }
        // One driver session per holder: refs and state never carry over to another.
        guard let bot = params["holder"] as? String, !bot.isEmpty,
              let name = params["name"] as? String,
              ["desktop_list_apps", "desktop_list_windows", "desktop_snapshot", "desktop_click", "desktop_set_value",
               "desktop_launch"].contains(name),
              let arguments = params["arguments"] as? [String: Any] else { throw HelperError("Unsupported computer action.") }
        guard let id = params["request"] as? Int, let timeout = params["timeoutMs"] as? Double else {
            throw HelperError("Missing computer action deadline.")
        }
        // A duration from the host, timed on this Mac's clock; the cap covers open_app's 12 s.
        guard timeout > 0, timeout <= 15_000 else { throw HelperError("Computer action timeout out of range.") }
        let expires = Date().timeIntervalSince1970 * 1000 + timeout
        // A ref names the session whose read emitted it: never a restarted one, so it is never restarted for.
        let pinned = params["driver"] != nil || ["desktop_click", "desktop_set_value"].contains(name)
        let running = leader.map(Self.state) == .running
        if pinned {
            guard let expected = params["driver"] as? String, !expected.isEmpty, owner == bot, session == expected,
                  running else {
                if leader != nil, !running { stop() }
                throw HelperError("That ref_id is from before the computer driver restarted. Re-read the window first.")
            }
        } else if owner != bot || !running {
            stop()
            try start(bot)
        }
        guard Date().timeIntervalSince1970 < expires / 1000 else { stop(); throw HelperError("Computer action expired.") }
        guard let serving = session else { throw HelperError("Computer action interrupted. Check the result before continuing.") }
        sequence = id
        var request = try JSONSerialization.data(withJSONObject: [
            "jsonrpc": "2.0", "id": sequence, "method": "tools/call", "params": ["name": name, "arguments": arguments]
        ])
        request.append(10)
        // A cancelled caller kills the action instead of leaving it running unobserved.
        let data: Data = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                pending = continuation
                deadline = Task { [weak self] in
                    do { try await Task.sleep(for: .seconds(max(0, expires / 1000 - Date().timeIntervalSince1970))) } catch { return }
                    self?.stop()
                }
                // Written only into the session checked above; if it ended meanwhile, nothing is written.
                guard !Task.isCancelled, session == serving, let handle = input else { stop(); return }
                do { try handle.write(contentsOf: request) }
                catch { stop() }
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.cancel(id) }
        }
        guard let reply = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              reply["id"] as? Int == sequence, let result = reply["result"] else { throw HelperError("Invalid computer reply.") }
        // The session that served it: the host keeps refs only with it (`nimbusDriver`).
        guard var stamped = result as? [String: Any] else { return result }
        stamped["nimbusDriver"] = serving
        return stamped
    }

    private func start(_ bot: String) throws {
        let helpers = ScreenHelperMain.executable.deletingLastPathComponent()
        let path = helpers.appendingPathComponent("agent-desktop").path
        let environment = [
            "HOME": NSHomeDirectory(), "TMPDIR": NSTemporaryDirectory(), "PATH": "/usr/bin:/bin",
            "AGENT_DESKTOP_HOME": URL(fileURLWithPath: ScreenHelperMain.home).appendingPathComponent("agent-desktop").path,
            "AGENT_DESKTOP_MACOS_HELPER_PATH": helpers.appendingPathComponent("agent-desktop-macos-helper").path,
            "AGENT_DESKTOP_POLICY_LOCK": "headless", "AGENT_DESKTOP_CURSOR_STYLE": "brass",
            "AGENT_DESKTOP_AGENT_NAME": "Nimbus"
        ]
        let id = UUID().uuidString.lowercased()
        let child = try Self.spawn(
            [path, "--session", id, "mcp"],
            environment.map { "\($0.key)=\($0.value)" }
        )
        guard getpgid(child.pid) == child.pid else {
            Self.end(child.pid)
            throw HelperError("Cannot isolate the computer process.")
        }
        owner = bot
        session = id
        leader = child.pid
        input = child.input
        output = child.output
        output?.readabilityHandler = { [weak self] handle in
            let bytes = handle.availableData
            DispatchQueue.main.async {
                guard let self, self.output === handle else { return }
                self.receive(bytes)
            }
        }
    }

    private func receive(_ bytes: Data) {
        guard !bytes.isEmpty, buffer.count + bytes.count <= 8 << 20 else { stop(); return }
        buffer.append(bytes)
        while let end = buffer.firstIndex(of: 10) {
            let line = buffer[buffer.startIndex..<end]
            buffer.removeSubrange(...end)
            // Only the reply to the pending request ends it; notifications and stale replies are skipped.
            guard let message = (try? JSONSerialization.jsonObject(with: line)) as? [String: Any],
                  message["id"] as? Int == sequence else { continue }
            deadline?.cancel()
            pending?.resume(returning: Data(line))
            pending = nil
        }
    }

    func cancel(_ request: Int?) {
        // Only an action still running: a finished one leaves the holder's session (and its refs) intact.
        if pending != nil, request == nil || request == sequence { stop() }
    }

    func stop() {
        deadline?.cancel()
        output?.readabilityHandler = nil
        // Running or crashed alike: helpers the leader left in its group must die with the session.
        if let pid = leader, Self.state(pid) != .gone { Self.end(pid) }
        input = nil
        output = nil
        leader = nil
        owner = nil
        session = nil
        buffer = Data()
        pending?.resume(throwing: HelperError("Computer action interrupted. Check the result before continuing."))
        pending = nil
    }

    private struct Child {
        let pid: pid_t
        let input: FileHandle
        let output: FileHandle
    }

    private enum LeaderState { case running, exited, gone }

    /// Peeks without reaping (`WNOWAIT`): an exited leader keeps holding its pid and group id for `end`.
    /// `gone` means it is no longer an unreaped child of this process, so its ids must never be signalled.
    private nonisolated static func state(_ pid: pid_t) -> LeaderState {
        var info = siginfo_t()
        var result: Int32
        repeat { result = waitid(P_PID, id_t(pid), &info, WEXITED | WNOHANG | WNOWAIT) } while result == -1 && errno == EINTR
        guard result == 0 else { return .gone }
        return info.si_pid == pid ? .exited : .running
    }

    /// Kills the leader's whole group, then reaps the leader off the main actor. Call at most once per pid,
    /// and only while it is unreaped: that is what keeps the group id from naming anyone else's processes.
    private nonisolated static func end(_ pid: pid_t) {
        if kill(-pid, SIGKILL) != 0 && errno != ESRCH { NSLog("Could not stop computer process group: %d", errno) }
        // A leader that moved itself out of its group is still this process's child to kill.
        if kill(pid, SIGKILL) != 0 && errno != ESRCH { NSLog("Could not stop computer process: %d", errno) }
        DispatchQueue.global(qos: .utility).async {
            var status: Int32 = 0
            while waitpid(pid, &status, 0) == -1 && errno == EINTR {}
        }
    }

    /// Spawns `arguments[0]` as the leader of a new process group (Decided #20) with only stdin, stdout and
    /// stderr (/dev/null) open, default signal dispositions and an empty signal mask.
    private nonisolated static func spawn(_ arguments: [String], _ environment: [String]) throws -> Child {
        var toChild: [Int32] = [-1, -1], fromChild: [Int32] = [-1, -1]
        guard pipe(&toChild) == 0 else { throw HelperError("Cannot start the computer process.") }
        guard pipe(&fromChild) == 0 else {
            close(toChild[0])
            close(toChild[1])
            throw HelperError("Cannot start the computer process.")
        }
        // Parent ends close with their handles on every path; child ends close here once spawned or failed.
        let input = FileHandle(fileDescriptor: toChild[1], closeOnDealloc: true)
        let output = FileHandle(fileDescriptor: fromChild[0], closeOnDealloc: true)
        defer {
            close(toChild[0])
            close(fromChild[1])
        }
        // No pipe end leaks into other children; a write after the leader dies fails with EPIPE, not SIGPIPE.
        guard (toChild + fromChild).allSatisfy({ fcntl($0, F_SETFD, FD_CLOEXEC) == 0 }),
              fcntl(toChild[1], F_SETNOSIGPIPE, 1) == 0 else { throw HelperError("Cannot start the computer process.") }
        var actions: posix_spawn_file_actions_t?
        var attributes: posix_spawnattr_t?
        guard posix_spawn_file_actions_init(&actions) == 0 else { throw HelperError("Cannot start the computer process.") }
        defer { posix_spawn_file_actions_destroy(&actions) }
        guard posix_spawnattr_init(&attributes) == 0 else { throw HelperError("Cannot start the computer process.") }
        defer { posix_spawnattr_destroy(&attributes) }
        var everySignal = sigset_t(), noSignal = sigset_t()
        sigfillset(&everySignal)
        sigemptyset(&noSignal)
        // pgroup 0: before exec the child leads a new group named by its own pid, so Stop reaches all it spawns.
        let flags = POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_SETSIGDEF | POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_CLOEXEC_DEFAULT
        let configured = [
            posix_spawn_file_actions_adddup2(&actions, toChild[0], STDIN_FILENO),
            posix_spawn_file_actions_adddup2(&actions, fromChild[1], STDOUT_FILENO),
            posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0),
            posix_spawnattr_setpgroup(&attributes, 0),
            posix_spawnattr_setsigdefault(&attributes, &everySignal),
            posix_spawnattr_setsigmask(&attributes, &noSignal),
            posix_spawnattr_setflags(&attributes, Int16(flags))
        ]
        guard configured.allSatisfy({ $0 == 0 }) else { throw HelperError("Cannot start the computer process.") }
        let argv = arguments.map { strdup($0) } + [nil]
        let envp = environment.map { strdup($0) } + [nil]
        defer { (argv + envp).forEach { free($0) } }
        var pid: pid_t = 0
        let code = posix_spawn(&pid, arguments[0], &actions, &attributes, argv, envp)
        guard code == 0 else {
            throw HelperError("Cannot start the computer process: \(String(cString: strerror(code))).")
        }
        return Child(pid: pid, input: input, output: output)
    }
}
