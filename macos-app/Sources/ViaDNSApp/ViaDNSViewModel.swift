import AppKit
import Foundation
import SwiftUI

/// What `viadns verify` found out, as opposed to viadns merely running.
enum Protection: String {
    case checking, protected, blocked, offline, unknown

    var description: String {
        switch self {
        case .checking: "On, checking that blocked sites open…"
        case .protected: "Protected, blocked sites open"
        case .blocked: "On, but blocked sites do not open"
        case .offline: "On, but there is no internet"
        case .unknown: "Encrypted DoH & DPI bypass active"
        }
    }

    var needsAttention: Bool {
        self == .blocked || self == .offline
    }
}

enum UpdateCheck: Sendable {
    case available(version: String, current: String)
    case upToDate(current: String)
    case failed

    /// Reads the output of `viadns update --check`.
    init(output: String) {
        let tokens = output.split(whereSeparator: \.isWhitespace)
        func value(_ name: String) -> String? {
            tokens.first { $0.hasPrefix("\(name)=") }.map { String($0.dropFirst(name.count + 1)) }
        }
        guard let latest = value("latest"), let current = value("current") else {
            self = .failed
            return
        }
        self = value("update_available") == "true"
            ? .available(version: latest, current: current)
            : .upToDate(current: current)
    }

    var isFailure: Bool {
        if case .failed = self { true } else { false }
    }
}

enum AppTab: String, CaseIterable, Identifiable {
    case control = "Control"
    case settings = "Settings"
    case diagnostics = "Diagnostics"
    case logs = "Logs"

    var id: String { rawValue }
}

@MainActor
final class ViaDNSViewModel: ObservableObject {
    @Published var selectedTab: AppTab = .control
    @Published var isRunning = false
    @Published var protection = Protection.checking
    @Published var isBusy = false
    @Published var isServiceInstalled = false
    @Published var serviceStatusText = "Not installed"
    @Published var diagnosticOutput = "Run Doctor or Benchmark to inspect DoH latency, DPI bypass, and UDP health."
    @Published var siteAddress = ""
    @Published var excludedSites: [String] = []
    @Published var newExcludedSite = ""
    @Published var logs: [String] = []
    @Published var lastError: String?
    @Published var availableUpdate: String?

    @AppStorage("autoSystemProxy") var autoSystemProxy = true
    @AppStorage("globalBypass") var globalBypass = true
    @AppStorage("dnsListen") var dnsListen = "127.0.0.1:1053"
    @AppStorage("proxyListen") var proxyListen = "127.0.0.1:8080"
    @AppStorage("chunkSize") var chunkSize = 3
    @AppStorage("extraDomains") var extraDomains = ""
    @AppStorage("binaryPath") var binaryPath = ""
    /// Protection was on when an update closed the app, so the new version turns it on again.
    @AppStorage("resumeAfterUpdate") private var resumeAfterUpdate = false

    /// Stays alive after Stop, relaying apps that still use the proxy address, until Quit.
    private var daemonProcess: Process?
    private var controlPipe: Pipe?
    private var outputPipe: Pipe?
    private var lastSiteCheck = ""
    /// Asked once per version, so choosing Later stays quiet until the app is opened again.
    private var askedVersion: String?
    /// At login the network is often not up yet.
    private nonisolated static let updateCheckRetryDelays: [Duration] = [
        .seconds(5), .seconds(15), .seconds(30),
    ]
    private var afterDaemonExit: (() -> Void)?
    private let maxLogLines = 100

    init() {
        if binaryPath.isEmpty {
            binaryPath = Self.detectDefaultBinaryPath()
        }
        recoverSystemProxy()
        refreshServiceStatus()
        refreshExcludedSites()
        checkForUpdates(silent: true)
        if resumeAfterUpdate {
            resumeAfterUpdate = false
            startDaemon()
        }
    }

    /// Undoes a system proxy left behind by a viadns that died. Does nothing while one is running.
    private func recoverSystemProxy() {
        guard let binary = resolvedBinaryURL else { return }
        Task.detached {
            _ = Self.executeSync(binary: binary, args: ["recover"])
        }
    }

    var resolvedBinaryURL: URL? {
        let candidate = binaryPath.trimmingCharacters(in: .whitespacesAndNewlines)
        if !candidate.isEmpty, FileManager.default.isExecutableFile(atPath: candidate) {
            return URL(fileURLWithPath: candidate)
        }
        let fallback = Self.detectDefaultBinaryPath()
        if !fallback.isEmpty, FileManager.default.isExecutableFile(atPath: fallback) {
            return URL(fileURLWithPath: fallback)
        }
        return nil
    }

    func toggleDaemon() {
        if isRunning {
            stopDaemon()
        } else {
            startDaemon()
        }
    }

    func buildDaemonArgs() -> [String] {
        var args = [
            "--listen", dnsListen.trimmingCharacters(in: .whitespacesAndNewlines),
            "--proxy-listen", proxyListen.trimmingCharacters(in: .whitespacesAndNewlines),
            "--dpi-chunk-size", String(max(1, chunkSize)),
        ]
        if autoSystemProxy {
            args.append("--system-proxy")
        }
        if !globalBypass {
            args.append("--selective")
            let domains = extraDomains
                .split(whereSeparator: { $0 == "," || $0 == "\n" || $0 == " " })
                .map { String($0).trimmingCharacters(in: .whitespaces) }
                .filter { !$0.isEmpty }
            for domain in domains {
                args.append(contentsOf: ["--bypass-domain", domain])
            }
        }
        return args
    }

    func startDaemon() {
        guard !isRunning else { return }
        guard let binary = resolvedBinaryURL else {
            lastError = "viadns binary not found. Set its path in Settings."
            return
        }
        if daemonProcess != nil {
            shutDownDaemon { [weak self] in self?.startDaemon() }
            return
        }

        lastError = nil
        let process = Process()
        let pipe = Pipe()
        let control = Pipe()
        // Without this, writing after the daemon died would kill the app with SIGPIPE.
        _ = fcntl(control.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)
        process.executableURL = binary
        process.arguments = buildDaemonArgs() + ["--control-stdin"]
        process.standardInput = control
        process.standardOutput = pipe
        process.standardError = pipe

        pipe.fileHandleForReading.readabilityHandler = { [weak self] handle in
            let data = handle.availableData
            guard !data.isEmpty, let text = String(data: data, encoding: .utf8) else { return }
            let lines = text
                .split(separator: "\n", omittingEmptySubsequences: true)
                .map(String.init)
            Task { @MainActor [weak self] in
                self?.appendLogs(lines)
            }
        }

        process.terminationHandler = { [weak self] proc in
            let code = proc.terminationStatus
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.outputPipe?.fileHandleForReading.readabilityHandler = nil
                self.outputPipe = nil
                self.controlPipe = nil
                self.daemonProcess = nil
                self.isRunning = false
                if code != 0 && code != 15 && code != 2 {
                    self.lastError = "viadns exited with code \(code)."
                    self.recoverSystemProxy()
                }
                self.appendLogs(["[app] viadns exited (code \(code))"])
                let next = self.afterDaemonExit
                self.afterDaemonExit = nil
                next?()
            }
        }

        do {
            try process.run()
            daemonProcess = process
            outputPipe = pipe
            controlPipe = control
            isRunning = true
            verifyProtection(of: process, binary: binary)
            // The app can stay open for weeks, so the check at launch is not enough.
            if availableUpdate == nil {
                checkForUpdates(silent: true)
            }
            appendLogs(["[app] started: \(binary.lastPathComponent) \(buildDaemonArgs().joined(separator: " "))"])
        } catch {
            pipe.fileHandleForReading.readabilityHandler = nil
            lastError = "Failed to start viadns: \(error.localizedDescription)"
        }
    }

    private func verifyProtection(of process: Process, binary: URL) {
        protection = .checking
        Task.detached {
            let output = Self.executeSync(binary: binary, args: ["verify"])
            let word = output.trimmingCharacters(in: .whitespacesAndNewlines)
            await MainActor.run { [weak self] in
                // Another viadns may have been started in the meantime.
                guard let self, self.daemonProcess === process else { return }
                self.protection = Protection(rawValue: word) ?? .unknown
                // Never on top of the question about an update.
                if self.protection == .protected, self.availableUpdate == nil {
                    self.askForStarIfDue(binary: binary)
                }
            }
        }
    }

    /// viadns counts the successful starts and answers `ask` at most once, also across updates.
    private func askForStarIfDue(binary: URL) {
        Task.detached {
            let answer = Self.executeSync(binary: binary, args: ["star", "--count-success"])
            guard answer.trimmingCharacters(in: .whitespacesAndNewlines) == "ask" else { return }
            await self.showStarQuestion()
        }
    }

    private func showStarQuestion() {
        showAlert {
            Self.starAlert()
        } then: { [weak self] response in
            if response == .alertFirstButtonReturn {
                self?.openStarPage()
            }
        }
    }

    static func starAlert() -> NSAlert {
        let alert = NSAlert()
        alert.messageText = "Enjoying ViaDNS?"
        alert.informativeText =
            "It is free and open source. A star on GitHub helps other people find it. ViaDNS will not ask this again."
        alert.addButton(withTitle: "Star on GitHub")
        alert.addButton(withTitle: "No Thanks")
        return alert
    }

    func openStarPage() {
        guard let binary = resolvedBinaryURL else { return }
        Task.detached {
            _ = Self.executeSync(binary: binary, args: ["star"])
        }
    }

    func stopDaemon() {
        isRunning = false
        do {
            try controlPipe?.fileHandleForWriting.write(contentsOf: Data("stop\n".utf8))
        } catch {
            shutDownDaemon()
        }
    }

    /// Closing the control pipe makes viadns restore the system proxy and exit.
    private func shutDownDaemon(then next: (() -> Void)? = nil) {
        isRunning = false
        guard daemonProcess != nil else {
            next?()
            return
        }
        afterDaemonExit = next
        try? controlPipe?.fileHandleForWriting.close()
        controlPipe = nil
    }

    func restoreSystemProxy() {
        runOneShot(args: ["proxy-off"], label: "Restoring system HTTPS proxy…")
    }

    func runDoctor() {
        selectedTab = .diagnostics
        runOneShot(args: ["doctor"], label: "Running diagnostics…", writeToDiagnostics: true)
    }

    func checkSite() {
        let site = siteAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !site.isEmpty, !isBusy else { return }
        runOneShot(args: ["check", "--", site], label: "Checking \(site)…", writeToDiagnostics: true) {
            [weak self] in self?.lastSiteCheck = $0
        }
    }

    /// The user sees the whole report before any of it leaves the computer.
    func reportProblem() {
        var details: [String] = []
        if let lastError {
            details.append("Last error: \(lastError)")
        }
        if !lastSiteCheck.isEmpty {
            details.append("Last site check: \(lastSiteCheck)")
        }
        runOneShot(
            args: ["report", "--details", details.joined(separator: "\n\n")],
            label: "Preparing the report…",
            writeToDiagnostics: true
        ) { [weak self] output in
            let report = output.trimmingCharacters(in: .whitespacesAndNewlines)
            self?.showAlert { Self.reportAlert(report) } then: { response in
                switch response {
                case .alertFirstButtonReturn: self?.sendReport(report)
                case .alertSecondButtonReturn: Self.copy(report)
                default: break
                }
            }
        }
    }

    static func reportAlert(_ report: String) -> NSAlert {
        let alert = NSAlert()
        alert.messageText = "Send this report?"
        alert.informativeText =
            "It goes to the developer of ViaDNS, together with the name of your internet provider and your country."
        let scrollView = NSTextView.scrollableTextView()
        scrollView.frame = NSRect(x: 0, y: 0, width: 420, height: 260)
        scrollView.borderType = .lineBorder
        if let textView = scrollView.documentView as? NSTextView {
            textView.string = report
            textView.isEditable = false
            textView.textContainerInset = NSSize(width: 4, height: 6)
        }
        alert.accessoryView = scrollView
        alert.addButton(withTitle: "Send")
        alert.addButton(withTitle: "Copy")
        alert.addButton(withTitle: "Cancel")
        return alert
    }

    private func sendReport(_ report: String) {
        guard let binary = resolvedBinaryURL else { return }
        Task.detached {
            let (code, output) = Self.executeSyncWithStatus(binary: binary, args: ["report", "--send", report])
            await MainActor.run { [weak self] in
                if code == 0 {
                    self?.inform("The report was sent", "Thank you!")
                } else {
                    Self.copy(report)
                    self?.inform(
                        "The report was not sent",
                        "\(output.trimmingCharacters(in: .whitespacesAndNewlines))\n\nIt was copied instead, so you can send it to someone yourself."
                    )
                }
            }
        }
    }

    private static func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    func excludeSite() {
        let site = newExcludedSite.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !site.isEmpty else { return }
        changeExcludedSite("add", site) { [weak self] in self?.newExcludedSite = "" }
    }

    func includeSite(_ site: String) {
        changeExcludedSite("remove", site)
    }

    private func changeExcludedSite(
        _ action: String,
        _ site: String,
        onSuccess: (@MainActor @Sendable () -> Void)? = nil
    ) {
        guard let binary = resolvedBinaryURL else { return }
        Task.detached {
            let (code, output) = Self.executeSyncWithStatus(binary: binary, args: ["exclude", action, "--", site])
            await MainActor.run { [weak self] in
                if code == 0 {
                    self?.lastError = nil
                    onSuccess?()
                } else {
                    self?.lastError = output.trimmingCharacters(in: .whitespacesAndNewlines)
                }
                self?.refreshExcludedSites()
            }
        }
    }

    private func refreshExcludedSites() {
        guard let binary = resolvedBinaryURL else { return }
        Task.detached {
            let (code, output) = Self.executeSyncWithStatus(binary: binary, args: ["exclude", "list"])
            guard code == 0 else { return }
            let sites = output.split(separator: "\n").map(String.init)
            await MainActor.run { [weak self] in self?.excludedSites = sites }
        }
    }

    func runBench() {
        selectedTab = .diagnostics
        runOneShot(args: ["bench", "--rounds", "5"], label: "Benchmarking DoH upstreams…", writeToDiagnostics: true)
    }

    func installService() {
        var args = ["service", "install", "--"]
        args.append(contentsOf: buildDaemonArgs())
        runOneShot(args: args, label: "Installing launchd agent…") { [weak self] _ in
            self?.refreshServiceStatus()
        }
    }

    func uninstallService() {
        runOneShot(args: ["service", "uninstall"], label: "Removing launchd agent…") { [weak self] _ in
            self?.refreshServiceStatus()
        }
    }

    func refreshServiceStatus() {
        guard let binary = resolvedBinaryURL else {
            isServiceInstalled = false
            serviceStatusText = "Binary missing"
            return
        }
        Task.detached {
            let output = Self.executeSync(binary: binary, args: ["service", "status"]).trimmingCharacters(in: .whitespacesAndNewlines)
            await MainActor.run { [weak self] in
                guard let self else { return }
                self.isServiceInstalled = output.contains("installed=true")
                if output.contains("state=loaded") {
                    self.serviceStatusText = "Active"
                } else if self.isServiceInstalled {
                    self.serviceStatusText = "Installed"
                } else {
                    self.serviceStatusText = "Not installed"
                }
            }
        }
    }

    func checkForUpdates(silent: Bool = false) {
        guard let binary = resolvedBinaryURL else { return }
        if !silent {
            isBusy = true
            lastError = nil
            appendLogs(["[app] Checking for updates…"])
        }
        Task.detached {
            func check() -> UpdateCheck {
                UpdateCheck(output: Self.executeSync(binary: binary, args: ["update", "--check"]))
            }
            var result = check()
            if silent {
                for delay in Self.updateCheckRetryDelays where result.isFailure {
                    try? await Task.sleep(for: delay)
                    result = check()
                }
            }
            await self.finishUpdateCheck(result, silent: silent)
        }
    }

    private func finishUpdateCheck(_ result: UpdateCheck, silent: Bool) {
        if !silent {
            isBusy = false
        }
        switch result {
        case .available(let version, let current):
            availableUpdate = version
            appendLogs(["[app] Update available: v\(version)"])
            // An update that is already running must not be interrupted by the question.
            if !isBusy, !silent || askedVersion != version {
                askedVersion = version
                askToUpdate(to: version, from: current)
            }
        case .upToDate(let current):
            availableUpdate = nil
            if !silent {
                inform("No update available", "You already have the latest version (v\(current)).")
            }
        case .failed:
            if !silent {
                inform("Could not check for updates", "Check your internet connection and try again.")
            }
        }
    }

    private func askToUpdate(to version: String, from current: String) {
        showAlert {
            Self.updateAlert(to: version, from: current)
        } then: { [weak self] response in
            if response == .alertFirstButtonReturn {
                self?.installUpdate()
            }
        }
    }

    static func updateAlert(to version: String, from current: String) -> NSAlert {
        let alert = NSAlert()
        alert.messageText = "Update available: v\(version)"
        alert.informativeText =
            "You have v\(current). Do you want to update now? ViaDNS will restart."
        alert.addButton(withTitle: "Update Now")
        alert.addButton(withTitle: "Later")
        return alert
    }

    private func inform(_ title: String, _ details: String) {
        showAlert {
            let alert = NSAlert()
            alert.messageText = title
            alert.informativeText = details
            return alert
        } then: { _ in }
    }

    /// Runs outside the main queue, which would otherwise stand still until the alert is closed.
    private func showAlert(
        _ makeAlert: @escaping @MainActor @Sendable () -> NSAlert,
        then handle: @escaping @MainActor @Sendable (NSApplication.ModalResponse) -> Void
    ) {
        RunLoop.main.perform {
            MainActor.assumeIsolated {
                NSApp.activate()
                handle(makeAlert().runModal())
            }
        }
    }

    func installUpdate() {
        guard let binary = resolvedBinaryURL else {
            lastError = "viadns binary not found."
            return
        }
        guard !isBusy else { return }
        isBusy = true
        lastError = nil
        appendLogs(["[app] Downloading and verifying update…"])
        resumeAfterUpdate = isRunning
        shutDownDaemon { [weak self] in self?.runUpdate(binary: binary) }
    }

    private func runUpdate(binary: URL) {
        Task.detached {
            let (code, output) = Self.executeSyncWithStatus(binary: binary, args: ["update", "--relaunch"])
            await MainActor.run { [weak self] in
                guard let self else { return }
                self.isBusy = false
                let trimmed = output.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty {
                    self.appendLogs(trimmed.split(separator: "\n").map(String.init))
                }
                if code == 0 {
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) {
                        NSApp.terminate(nil)
                    }
                } else {
                    if self.resumeAfterUpdate {
                        self.resumeAfterUpdate = false
                        self.startDaemon()
                    }
                    self.lastError = "Update failed. Check Logs for details."
                }
            }
        }
    }

    func clearLogs() {
        logs.removeAll()
    }

    func chooseBinary() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.title = "Select viadns Binary"
        if panel.runModal() == .OK, let url = panel.url {
            binaryPath = url.path
            lastError = nil
            refreshServiceStatus()
        }
    }

    func quitApp() {
        guard daemonProcess != nil else {
            NSApp.terminate(nil)
            return
        }
        let alert = NSAlert()
        alert.messageText = "Quit ViaDNS?"
        alert.informativeText = "Apps opened while ViaDNS was on may need to be reopened to get back online."
        alert.addButton(withTitle: "Quit")
        alert.addButton(withTitle: "Cancel")
        NSApp.activate()
        guard alert.runModal() == .alertFirstButtonReturn else { return }

        shutDownDaemon { NSApp.terminate(nil) }
        DispatchQueue.main.asyncAfter(deadline: .now() + 3) {
            NSApp.terminate(nil)
        }
    }

    private func runOneShot(
        args: [String],
        label: String,
        writeToDiagnostics: Bool = false,
        onComplete: (@MainActor @Sendable (String) -> Void)? = nil
    ) {
        guard let binary = resolvedBinaryURL else {
            lastError = "viadns binary not found. Set its path in Settings."
            return
        }

        isBusy = true
        lastError = nil
        if writeToDiagnostics {
            diagnosticOutput = label
        } else {
            appendLogs(["[app] \(label)"])
        }

        Task.detached {
            let output = Self.executeSync(binary: binary, args: args)
            await MainActor.run { [weak self] in
                guard let self else { return }
                self.isBusy = false
                if writeToDiagnostics {
                    self.diagnosticOutput = output.isEmpty ? "No output." : output
                } else if !output.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    self.appendLogs(output.split(separator: "\n").map(String.init))
                }
                onComplete?(output)
            }
        }
    }

    private func appendLogs(_ newLines: [String]) {
        logs.append(contentsOf: newLines)
        if logs.count > maxLogLines {
            logs.removeFirst(logs.count - maxLogLines)
        }
    }

    private nonisolated static func executeSync(binary: URL, args: [String]) -> String {
        executeSyncWithStatus(binary: binary, args: args).1
    }

    private nonisolated static func executeSyncWithStatus(binary: URL, args: [String]) -> (Int32, String) {
        let process = Process()
        let pipe = Pipe()
        process.executableURL = binary
        process.arguments = args
        process.standardOutput = pipe
        process.standardError = pipe

        do {
            try process.run()
            let data = pipe.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            return (process.terminationStatus, String(data: data, encoding: .utf8) ?? "")
        } catch {
            return (1, "Error: \(error.localizedDescription)")
        }
    }

    private static func detectDefaultBinaryPath() -> String {
        let fm = FileManager.default
        let cwd = fm.currentDirectoryPath
        let bundled = Bundle.main.resourceURL?.appendingPathComponent("viadns").path
        var candidates: [String] = []
        if let bundled {
            candidates.append(bundled)
        }
        candidates.append(contentsOf: [
            "\(cwd)/target/release/viadns",
            "\(cwd)/../target/release/viadns",
            "\(NSHomeDirectory())/Desktop/viadns/target/release/viadns",
            "/usr/local/bin/viadns",
            "/opt/homebrew/bin/viadns",
        ])
        for path in candidates where fm.isExecutableFile(atPath: path) {
            return path
        }
        return ""
    }
}
