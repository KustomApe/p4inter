// swift-tools-version:5.10
import PackageDescription

let package = Package(
    name: "P4inter",
    platforms: [.macOS(.v13)],
    targets: [
        .executableTarget(
            name: "P4inter",
            path: "Sources/P4inter"
        )
    ]
)
