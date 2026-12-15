import Foundation
import Security

struct HelperError: LocalizedError {
    let errorDescription: String?
    init(_ message: String) { errorDescription = message }
}

enum SignedPeer {
    static func matches(_ attributes: [String: Any], identifier: String) -> Bool {
        let requirement = """
        anchor apple generic and certificate leaf[subject.OU] = "J4BRDG56S5" and \
        certificate leaf[field.1.2.840.113635.100.6.1.13] exists and identifier "\(identifier)"
        """
        var peer: SecCode?
        var rule: SecRequirement?
        return SecCodeCopyGuestWithAttributes(nil, attributes as CFDictionary, [], &peer) == errSecSuccess
            && SecRequirementCreateWithString(requirement as CFString, [], &rule) == errSecSuccess
            && SecCodeCheckValidity(peer!, [], rule) == errSecSuccess
    }

    static func connect(path: String, identifier: String) throws -> FileHandle {
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let size = MemoryLayout<sockaddr_un>.size
        guard path.utf8.count < MemoryLayout.size(ofValue: address.sun_path) else { throw HelperError("Screen socket path too long") }
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: path.utf8) }
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw POSIXError(.ENOTSOCK) }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        var one: Int32 = 1
        guard fcntl(fd, F_SETFD, FD_CLOEXEC) == 0,
              setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout.size(ofValue: one))) == 0,
              withUnsafePointer(to: &address, { pointer in
                  pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(fd, $0, socklen_t(size)) }
              }) == 0 else { throw HelperError("Screen socket unavailable") }
        try verify(fd: fd, identifier: identifier)
        return handle
    }

    static func verify(fd: Int32, identifier: String) throws {
        var token = audit_token_t()
        var length = socklen_t(MemoryLayout.size(ofValue: token))
        guard getsockopt(fd, 0, LOCAL_PEERTOKEN, &token, &length) == 0,
              length == MemoryLayout.size(ofValue: token),
              matches([kSecGuestAttributeAudit as String: Data(bytes: &token, count: Int(length))], identifier: identifier)
        else { throw HelperError("Untrusted screen host") }
    }
}

/// Authenticate the connected process on every reconnect, before status or command handling.
@MainActor
final class HostLink {
    typealias Handler = @MainActor (_ method: String, _ params: [String: Any]) async throws -> Any
    var handler: Handler?
    var onConnect: (@MainActor () -> Void)?
    var onDisconnect: (@MainActor () -> Void)?
    private var connection: FileHandle?
    private let connect: () throws -> FileHandle
    private var reconnectTask: Task<Void, Never>?
    private var buffer = Data()
    private var reportedFailure = false
    var isConnected: Bool { connection != nil }
    private let writes = DispatchQueue(label: "screen.host.write")

    init(connect: @escaping () throws -> FileHandle) {
        self.connect = connect
    }

    func start() {
        reconnectTask?.cancel()
        guard connection == nil else { return }
        do {
            let handle = try connect()
            reportedFailure = false
            connection = handle
            buffer = Data()
            handle.readabilityHandler = { [weak self] socket in
                let data = socket.availableData
                DispatchQueue.main.async { self?.receive(data, on: socket) }
            }
            onConnect?()
        } catch {
            if !reportedFailure { NSLog("Nimbus screen connection failed: %@", error.localizedDescription) }
            reportedFailure = true
            reconnect()
        }
    }

    func stop() {
        reconnectTask?.cancel()
        connection?.readabilityHandler = nil
        if let connection { shutdown(connection.fileDescriptor, SHUT_RDWR) }
        connection = nil
        onDisconnect?()
    }

    private func reconnect() {
        stop()
        reconnectTask = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(2)) } catch { return }
            self?.start()
        }
    }

    private func receive(_ data: Data, on c: FileHandle) {
        guard connection === c else { return }
        guard !data.isEmpty, buffer.count + data.count <= 4 << 20 else { reconnect(); return }
        buffer.append(data)
        while let nl = buffer.firstIndex(of: 0x0A) {
            let line = buffer[buffer.startIndex..<nl]
            buffer.removeSubrange(buffer.startIndex...nl)
            guard let msg = (try? JSONSerialization.jsonObject(with: line)) as? [String: Any],
                  let method = msg["method"] as? String else { continue }
            let id = msg["id"] as? Int
            var params = msg["params"] as? [String: Any] ?? [:]
            if method == "computer" { params["request"] = id }
            Task { await self.run(method, params, id: id, on: c) }
        }
    }

    private func run(_ method: String, _ params: [String: Any], id: Int?, on c: FileHandle) async {
        guard c === connection else { return }
        do {
            guard let handler else { throw HelperError("not ready") }
            let result = try await handler(method, params)
            if c === connection, let id { send(["jsonrpc": "2.0", "id": id, "result": result]) }
        } catch {
            if c === connection, let id {
                send(["jsonrpc": "2.0", "id": id, "error": ["code": -32000, "message": error.localizedDescription]])
            }
        }
    }

    func notify(_ method: String, _ params: [String: Any]) {
        send(["jsonrpc": "2.0", "method": method, "params": params])
    }

    private func send(_ msg: [String: Any]) {
        guard let connection, let data = try? JSONSerialization.data(withJSONObject: msg) else { return }
        writes.async { [weak self] in
            do { try connection.write(contentsOf: data + [0x0A]) }
            catch {
                DispatchQueue.main.async {
                    if self?.connection === connection { self?.reconnect() }
                }
            }
        }
    }
}
