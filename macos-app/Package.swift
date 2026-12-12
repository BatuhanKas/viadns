// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "ViaDNSApp",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "ViaDNSApp", targets: ["ViaDNSApp"])
    ],
    targets: [
        .executableTarget(
            name: "ViaDNSApp",
            path: "Sources/ViaDNSApp"
        )
    ]
)
