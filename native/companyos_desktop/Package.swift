// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "CompanyOSDesktop",
    platforms: [.macOS(.v13)],
    products: [
        .library(name: "CompanyOSDesktopCore", targets: ["CompanyOSDesktopCore"]),
        .executable(name: "companyos-desktop", targets: ["CompanyOSDesktopApp"]),
    ],
    targets: [
        .target(name: "CompanyOSDesktopCore", linkerSettings: [.linkedFramework("Security")]),
        .executableTarget(
            name: "CompanyOSDesktopApp",
            dependencies: ["CompanyOSDesktopCore"],
            linkerSettings: [.linkedFramework("WebKit")]
        ),
        .testTarget(name: "CompanyOSDesktopCoreTests", dependencies: ["CompanyOSDesktopCore"]),
    ]
)
