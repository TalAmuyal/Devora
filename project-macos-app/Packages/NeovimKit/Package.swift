// swift-tools-version: 6.2
import PackageDescription

// The embedded Neovim prompt editor (ADR-010), in a package of its own so that it builds and tests without the core's
// and Ghostty's binaries (SwiftPM checks every binary target of a package, even one a target doesn't use).
let package = Package(
	name: "NeovimKit",
	platforms: [.macOS("26.6")],
	products: [
		.library(name: "NeovimKit", targets: ["NeovimKit"]),
	],
	dependencies: [.package(path: "../TestSupport")],
	targets: [
		.target(name: "NeovimKit"),
		.testTarget(name: "NeovimKitTests", dependencies: ["NeovimKit", "TestSupport"]),
	]
)
