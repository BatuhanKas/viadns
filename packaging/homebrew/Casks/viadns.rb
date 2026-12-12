cask "viadns" do
  version "1.0.0"
  sha256 :no_check

  url "https://github.com/BatuhanKas/viadns/releases/download/v#{version}/ViaDNS-macos-arm64.zip"
  name "ViaDNS"
  desc "Fast encrypted DNS (DoH) and TLS SNI/DPI bypass proxy menu bar app"
  homepage "https://github.com/BatuhanKas/viadns"

  depends_on arch: :arm64
  depends_on macos: ">= :sonoma"

  app "ViaDNS.app"

  postflight do
    system_command "/usr/bin/xattr", args: ["-dr", "com.apple.quarantine", "#{appdir}/ViaDNS.app"]
  end

  zap trash: [
    "~/Library/LaunchAgents/com.viadns.agent.plist",
    "~/Library/Logs/viadns.log",
  ]
end
