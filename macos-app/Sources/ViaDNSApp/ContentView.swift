import SwiftUI

struct ContentView: View {
    @ObservedObject var model: ViaDNSViewModel

    var body: some View {
        VStack(spacing: 12) {
            headerCard

            if let version = model.availableUpdate {
                updateBanner(version)
            }

            if let error = model.lastError {
                errorBanner(error)
            }

            tabBar

            Group {
                switch model.selectedTab {
                case .control:
                    controlTab
                case .settings:
                    settingsTab
                case .diagnostics:
                    diagnosticsTab
                case .logs:
                    logsTab
                }
            }
            .frame(maxWidth: .infinity, minHeight: 210, alignment: .top)

            Divider()
            footerBar
        }
        .padding(14)
        .frame(width: 356)
        .background(.ultraThinMaterial)
    }

    private var headerCard: some View {
        HStack(spacing: 12) {
            ZStack {
                Circle()
                    .fill(
                        model.isRunning
                            ? Color.green.opacity(0.2)
                            : Color.secondary.opacity(0.14)
                    )
                    .frame(width: 44, height: 44)
                Image(systemName: model.isRunning ? "shield.checkered" : "shield.slash")
                    .font(.system(size: 20, weight: .semibold))
                    .foregroundStyle(model.isRunning ? .green : .secondary)
            }

            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text("viadns")
                        .font(.headline.weight(.semibold))
                    statusPill
                }
                Text(
                    model.isRunning
                        ? model.protection.description
                        : "Ready to protect your connection"
                )
                .font(.caption)
                .foregroundStyle(
                    model.isRunning && model.protection.needsAttention ? .orange : .secondary
                )
            }

            Spacer()

            Button(action: model.toggleDaemon) {
                Image(systemName: model.isRunning ? "stop.fill" : "play.fill")
                    .font(.system(size: 13, weight: .bold))
                    .foregroundStyle(.white)
                    .frame(width: 34, height: 34)
                    .background(
                        Circle().fill(model.isRunning ? Color.red.opacity(0.9) : Color.accentColor)
                    )
            }
            .buttonStyle(.plain)
            .help(model.isRunning ? "Stop viadns" : "Start viadns")
        }
        .padding(12)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(
                    LinearGradient(
                        colors: model.isRunning
                            ? [Color.green.opacity(0.13), Color.clear]
                            : [Color.primary.opacity(0.05), Color.clear],
                        startPoint: .topLeading,
                        endPoint: .bottomTrailing
                    )
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(
                            model.isRunning
                                ? Color.green.opacity(0.35)
                                : Color.primary.opacity(0.08),
                            lineWidth: 1
                        )
                )
        )
        .animation(.easeInOut(duration: 0.2), value: model.isRunning)
    }

    private var statusPill: some View {
        Text(model.isRunning ? "ON" : "OFF")
            .font(.system(size: 9, weight: .bold))
            .tracking(0.5)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .foregroundStyle(model.isRunning ? .green : .secondary)
            .background(
                Capsule()
                    .fill(model.isRunning ? Color.green.opacity(0.16) : Color.secondary.opacity(0.12))
            )
    }

    private func updateBanner(_ version: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "arrow.down.circle.fill")
                .foregroundStyle(.indigo)
                .font(.caption)
            Text("Update available: v\(version)")
                .font(.caption.weight(.medium))
            Spacer()
            Button("Update") {
                model.installUpdate()
            }
            .buttonStyle(.borderedProminent)
            .tint(.indigo)
            .controlSize(.mini)
            .disabled(model.isBusy)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(Color.indigo.opacity(0.14))
        )
    }

    private func errorBanner(_ message: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.orange)
                .font(.caption)
            Text(message)
                .font(.caption)
                .lineLimit(2)
            Spacer()
            Button {
                model.lastError = nil
            } label: {
                Image(systemName: "xmark")
                    .font(.caption2)
            }
            .buttonStyle(.plain)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(Color.orange.opacity(0.12))
        )
    }

    private var controlTab: some View {
        VStack(spacing: 10) {
            HStack(spacing: 8) {
                infoTile(title: "DNS", value: model.dnsListen, icon: "network")
                infoTile(title: "Proxy", value: model.proxyListen, icon: "lock.shield")
                infoTile(
                    title: "Mode",
                    value: model.globalBypass ? "All Sites" : "Selective",
                    icon: "globe"
                )
            }

            card {
                VStack(spacing: 10) {
                    Toggle(isOn: $model.autoSystemProxy) {
                        VStack(alignment: .leading, spacing: 1) {
                            Text("System HTTPS Proxy")
                                .font(.subheadline.weight(.medium))
                            Text("Auto-configure & restore the macOS proxy")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .toggleStyle(.switch)
                    .disabled(model.isRunning)

                    Divider()

                    Toggle(isOn: $model.globalBypass) {
                        VStack(alignment: .leading, spacing: 1) {
                            Text("Global DPI Bypass")
                                .font(.subheadline.weight(.medium))
                            Text("Fragment TLS ClientHello for every domain")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .toggleStyle(.switch)
                    .disabled(model.isRunning)
                }
            }

            card {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Background Service (launchd)")
                            .font(.subheadline.weight(.medium))
                        Text(model.serviceStatusText)
                            .font(.caption2)
                            .foregroundStyle(model.isServiceInstalled ? .green : .secondary)
                    }
                    Spacer()
                    if model.isServiceInstalled {
                        Button("Uninstall") {
                            model.uninstallService()
                        }
                        .controlSize(.small)
                        .disabled(model.isBusy)
                    } else {
                        Button("Install") {
                            model.installService()
                        }
                        .controlSize(.small)
                        .disabled(model.isBusy)
                    }
                }
            }
        }
    }

    private var settingsTab: some View {
        VStack(spacing: 10) {
            card {
                VStack(spacing: 8) {
                    labeledField("DNS Listen", text: $model.dnsListen)
                    labeledField("Proxy Listen", text: $model.proxyListen)
                    HStack {
                        Text("TLS Chunk Size")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Spacer()
                        Stepper("\(model.chunkSize) B", value: $model.chunkSize, in: 1...32)
                            .controlSize(.small)
                            .disabled(model.isRunning)
                    }
                }
            }

            if !model.globalBypass {
                card {
                    VStack(alignment: .leading, spacing: 5) {
                        Text("Extra Selective Domains (comma separated)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        TextField("roblox.com, twitch.tv", text: $model.extraDomains)
                            .textFieldStyle(.roundedBorder)
                            .font(.caption)
                            .disabled(model.isRunning)
                    }
                }
            }

            excludedSitesCard

            card {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("viadns Binary")
                            .font(.caption.weight(.medium))
                        Text(
                            model.resolvedBinaryURL?.path ?? "Not found"
                        )
                        .font(.caption2)
                        .foregroundStyle(model.resolvedBinaryURL == nil ? .orange : .secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    }
                    Spacer()
                    Button("Choose…") {
                        model.chooseBinary()
                    }
                    .controlSize(.small)
                }
            }

            HStack {
                Button("Restore System Proxy") {
                    model.restoreSystemProxy()
                }
                .controlSize(.small)
                .disabled(model.isBusy)
                Spacer()
                Button("Check Updates") {
                    model.checkForUpdates()
                }
                .controlSize(.small)
                .disabled(model.isBusy)
            }
        }
    }

    private var excludedSitesCard: some View {
        card {
            VStack(alignment: .leading, spacing: 6) {
                Text("Excluded Sites (ViaDNS leaves these alone)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                HStack(spacing: 8) {
                    TextField("example.com", text: $model.newExcludedSite)
                        .textFieldStyle(.roundedBorder)
                        .onSubmit { model.excludeSite() }
                    Button("Exclude") {
                        model.excludeSite()
                    }
                    .disabled(model.newExcludedSite.isEmpty)
                }
                .controlSize(.small)

                if !model.excludedSites.isEmpty {
                    ScrollView {
                        VStack(spacing: 3) {
                            ForEach(model.excludedSites, id: \.self) { site in
                                HStack {
                                    Text(site)
                                        .font(.caption)
                                        .lineLimit(1)
                                        .truncationMode(.middle)
                                    Spacer()
                                    Button {
                                        model.includeSite(site)
                                    } label: {
                                        Image(systemName: "xmark.circle.fill")
                                    }
                                    .buttonStyle(.plain)
                                    .foregroundStyle(.secondary)
                                    .help("Use ViaDNS for \(site) again")
                                    .accessibilityLabel("Remove \(site)")
                                }
                            }
                        }
                    }
                    .frame(height: min(CGFloat(model.excludedSites.count) * 19, 76))
                }
            }
        }
    }

    private var diagnosticsTab: some View {
        VStack(spacing: 10) {
            HStack(spacing: 8) {
                TextField("Site that does not open, e.g. example.com", text: $model.siteAddress)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { model.checkSite() }

                Button("Check Site") {
                    model.checkSite()
                }
                .disabled(model.isBusy || model.siteAddress.isEmpty)
            }
            .controlSize(.small)

            HStack(spacing: 8) {
                Button {
                    model.runDoctor()
                } label: {
                    Label("Run Doctor", systemImage: "stethoscope")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(model.isBusy)

                Button {
                    model.runBench()
                } label: {
                    Label("Benchmark", systemImage: "speedometer")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(model.isBusy)
            }

            Button {
                model.reportProblem()
            } label: {
                Label("Report a Problem", systemImage: "exclamationmark.bubble")
                    .frame(maxWidth: .infinity)
            }
            .controlSize(.small)
            .disabled(model.isBusy)

            ScrollView {
                Text(model.diagnosticOutput)
                    .font(.system(size: 10.5, design: .monospaced))
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .textSelection(.enabled)
                    .padding(10)
            }
            .frame(height: 170)
            .background(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(Color.black.opacity(0.22))
                    .overlay(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                    )
            )
        }
    }

    private var logsTab: some View {
        VStack(spacing: 8) {
            HStack {
                Text("Live Output (\(model.logs.count))")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(.secondary)
                Spacer()
                Button("Clear") {
                    model.clearLogs()
                }
                .controlSize(.small)
                .disabled(model.logs.isEmpty)
            }

            ScrollView {
                if model.logs.isEmpty {
                    Text("No logs yet. Start viadns to stream live events.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(10)
                } else {
                    Text(model.logs.joined(separator: "\n"))
                        .font(.system(size: 10, design: .monospaced))
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .textSelection(.enabled)
                        .padding(10)
                }
            }
            .frame(height: 175)
            .background(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(Color.black.opacity(0.22))
                    .overlay(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                    )
            )
        }
    }

    private var footerBar: some View {
        HStack {
            if model.isBusy {
                ProgressView()
                    .controlSize(.small)
                Text("Working…")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            } else {
                Text(model.isRunning ? "Running" : "Idle")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button {
                model.openStarPage()
            } label: {
                Label("Star on GitHub", systemImage: "star")
            }
            .buttonStyle(.plain)
            .font(.caption.weight(.medium))
            .foregroundStyle(.secondary)
            .padding(.trailing, 8)
            Button("Quit") {
                model.quitApp()
            }
            .buttonStyle(.plain)
            .font(.caption.weight(.medium))
            .foregroundStyle(.secondary)
        }
    }

    private func infoTile(title: String, value: String, icon: String) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 4) {
                Image(systemName: icon)
                    .font(.system(size: 9))
                    .foregroundStyle(.secondary)
                Text(title)
                    .font(.system(size: 10, weight: .medium))
                    .foregroundStyle(.secondary)
            }
            Text(value)
                .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                .lineLimit(1)
                .minimumScaleFactor(0.75)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(8)
        .background(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(Color.primary.opacity(0.05))
                .overlay(
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .strokeBorder(Color.primary.opacity(0.06), lineWidth: 1)
                )
        )
    }

    private func labeledField(_ label: String, text: Binding<String>) -> some View {
        HStack {
            Text(label)
                .font(.caption)
                .foregroundStyle(.secondary)
                .frame(width: 78, alignment: .leading)
            TextField("", text: text)
                .textFieldStyle(.roundedBorder)
                .font(.system(size: 11, design: .monospaced))
                .disabled(model.isRunning)
        }
    }

    private func card<Content: View>(@ViewBuilder content: () -> Content) -> some View {
        content()
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(Color.primary.opacity(0.045))
                    .overlay(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.07), lineWidth: 1)
                    )
            )
    }

    private var tabBar: some View {
        HStack(spacing: 2) {
            ForEach(AppTab.allCases) { tab in
                let isSelected = model.selectedTab == tab

                Button {
                    model.selectedTab = tab
                } label: {
                    Text(tab.rawValue)
                        .font(.system(size: 12, weight: .medium))
                        .lineLimit(1)
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 5)
                        .foregroundStyle(isSelected ? Color.white : Color.primary)
                        .background(
                            RoundedRectangle(cornerRadius: 6, style: .continuous)
                                .fill(isSelected ? Color.accentColor : Color.clear)
                        )
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        .padding(2)
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(Color.primary.opacity(0.08))
        )
    }
}
