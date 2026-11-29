import SwiftUI

/// FORK EXTENSION (appskamaldev/sill, not upstream): About Bridge, with Sill's attribution and licence, which the
/// Apache License 2.0 (section 4) asks a redistribution to carry. Upstream ships no NOTICE file; its LICENSE says
/// "Copyright 2026 Noah Saffer". The licence text is the repository's LICENSE, copied into the bundle.
/// Shown from the connect screen's More menu and from Settings, under the version line.
struct AboutView: View {
    @Environment(\.dismiss) private var dismiss

    static let attribution = "Bridge is built on Sill by Noah Saffer, licensed under the Apache License 2.0. Copyright 2026 Noah Saffer. Bridge changes and adds to Sill; Sill’s name and site belong to its author."
    static let upstream = URL(string: "https://github.com/Saffsanity/sill")!

    /// LICENSE from the bundle; nil if the build left it out.
    static let licenseText: String? = Bundle.main.url(forResource: "LICENSE", withExtension: nil)
        .flatMap { try? String(contentsOf: $0, encoding: .utf8) }

    var body: some View {
        NavigationStack {
            List {
                Section {
                    if let label = VersionLabel.shown {
                        Text(label.text).font(.headline)
                    }
                    Text(Self.attribution)
                    Link("Sill’s source code", destination: Self.upstream)
                }
                Section("Apache License 2.0") {
                    Text(Self.licenseText ?? "The Apache License 2.0: https://www.apache.org/licenses/LICENSE-2.0")
                        .font(.system(.caption, design: .monospaced))
                        .textSelection(.enabled)
                }
            }
            .navigationTitle("About Bridge Remote")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
    }
}
