import SwiftUI
import UIKit

struct ReportProblemView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openURL) private var openURL
    @Environment(\.dismiss) private var dismiss
    @State private var title = ""
    @State private var details = ""
    /// Off until the person has read the log below and chooses to send it.
    @State private var includeLog = false
    @State private var loading = true
    @State private var diagnostics: RelayDiagnostics?
    /// Why the log is missing; `outdated` only when the computer answered that it is too old.
    @State private var logProblem: String?
    @State private var outdated = false
    @State private var logFile: SharedFile?
    @State private var openFailed = false
    @State private var opened = false
    @State private var attempt = 0
    /// The keyboard covers the log switch and Open GitHub, so it must be easy to put away.
    @FocusState private var typing: Field?

    private enum Field { case title, details }

    var body: some View {
        let pairedURL = model.relay.pairedUrl()
        let paired = pairedURL != nil
        let log = diagnostics?.log ?? ""
        let link = issueLink(paired: paired)
        let env = environment(paired: paired)
        NavigationStack {
            Form {
                Section {
                    Text("Describe the problem here. GitHub opens with it filled in: add screenshots there and tap Submit. GitHub receives the draft as soon as it opens, before you tap Submit.")
                        .font(.footnote).foregroundStyle(.secondary)
                }
                Section("Title") {
                    TextField("Short summary", text: $title)
                        .focused($typing, equals: .title)
                        .submitLabel(.next)
                        .onSubmit { typing = .details }
                }
                Section("What happened") {
                    TextField("What did you do, what did you expect, what happened instead?", text: $details, axis: .vertical)
                        .lineLimit(5...12)
                        .focused($typing, equals: .details)
                }
                Section {
                    Toggle("Include the computer's log", isOn: $includeLog)
                        .disabled(!paired || loading || log.isEmpty)
                    if !paired {
                        Text("Pair a computer to include its log.")
                            .font(.footnote).foregroundStyle(.secondary)
                    } else if loading {
                        ProgressView()
                    } else if outdated {
                        Text("Better Kumo on the computer is too old to send its log. Update it there to include the log.")
                            .font(.footnote).foregroundStyle(.secondary)
                    } else if let logProblem {
                        Text("The computer didn't send its log: \(logProblem)")
                            .font(.footnote).foregroundStyle(.secondary)
                        Button("Try again to get the log") { attempt += 1 }
                    } else if log.isEmpty {
                        Text("The computer's log is empty.")
                            .font(.footnote).foregroundStyle(.secondary)
                    } else {
                        Text("Names, ids and paths Better Kumo recognizes are removed. Read it first: anything left in it goes to GitHub if you switch it on. The link carries as many of the newest lines as fit.")
                            .font(.footnote).foregroundStyle(.secondary)
                        DisclosureGroup("The log that would be sent") {
                            ScrollView([.vertical, .horizontal]) {
                                Text(log)
                                    .font(.caption.monospaced())
                                    .textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                            .frame(height: 240)
                        }
                    }
                }
                Section {
                    if link.cut {
                        Text("Your description is too long for the link, so its end will be cut. Copy it first and paste the rest on GitHub.")
                            .font(.footnote).foregroundStyle(.orange)
                        Button("Copy the description") { UIPasteboard.general.string = details }
                    }
                    Text("The issue also gets these lines:\nPhone: \(env.phone)\nComputer: \(env.computer)")
                        .font(.footnote).foregroundStyle(.secondary)
                    Button("Open GitHub") {
                        // The sheet stays: GitHub may ask to sign in, and the log file is shared from here.
                        openURL(link.url) { accepted in
                            openFailed = !accepted
                            opened = accepted
                        }
                    }
                    .disabled(!hasText)
                    if opened {
                        Text("GitHub opened with your report. Attach screenshots there, then tap Submit. Your text stays here until you close this.")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                    if openFailed {
                        Text("iOS couldn't open GitHub. Your report is still here: try again.")
                            .font(.footnote).foregroundStyle(.red)
                    }
                    if includeLog, !log.isEmpty {
                        Button("Share the log file…") { logFile = LogExport.write(log).map(SharedFile.init) }
                    }
                }
            }
            .scrollDismissesKeyboard(.interactively)
            .navigationTitle("Report a problem")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(opened ? "Done" : "Cancel") { dismiss() } }
                ToolbarItemGroup(placement: .keyboard) {
                    Spacer()
                    Button("Hide Keyboard") { typing = nil }
                }
            }
        }
        .sheet(item: $logFile, onDismiss: { LogExport.prune(all: true) }) { file in
            ActivityView(items: [file.url]) { logFile = nil }
        }
        // A new pairing starts over: the old computer's log must not go with this report.
        .task(id: "\(pairedURL ?? "")#\(attempt)") {
            diagnostics = nil
            logProblem = nil
            outdated = false
            includeLog = false
            guard let pairedURL else { loading = false; return }
            loading = true
            // The app's relay client, with the pairing in use now; it gives up after 8 s and
            // stops the request when this task is cancelled.
            let result: Result<RelayDiagnostics, Error>
            do { result = .success(try await model.relay.diagnostics()) } catch { result = .failure(error) }
            // Superseded: a newer pairing or attempt has its own task.
            guard !Task.isCancelled, model.relay.pairedUrl() == pairedURL else { return }
            switch result {
            case .success(let fetched): diagnostics = fetched
            case .failure(RelayError.Rejected): outdated = true
            case .failure(let error): logProblem = describe(error)
            }
            loading = false
        }
        .onDisappear { LogExport.prune(all: true) }
    }

    private var hasText: Bool {
        !(title + details).trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// The phone and computer lines the issue's Environment section gets; shown on the form too.
    private func environment(paired: Bool) -> (phone: String, computer: String) {
        let info = Bundle.main.infoDictionary
        let version = info?["CFBundleShortVersionString"] as? String ?? "?"
        let build = info?["CFBundleVersion"] as? String ?? "?"
        let phone = "Better Kumo iOS \(version) (\(build)), \(Self.deviceModel), iOS \(UIDevice.current.systemVersion)"
        let computer = if let diagnostics {
            "Better Kumo \(diagnostics.version) on \(diagnostics.os)"
        } else {
            paired ? "log not available" : "not paired"
        }
        return (phone, computer)
    }

    private func issueLink(paired: Bool) -> ProblemReport.Link {
        let env = environment(paired: paired)
        return ProblemReport.issueURL(title: title, description: details, phone: env.phone, computer: env.computer, log: includeLog ? diagnostics?.log : nil)
    }

    /// The model identifier, such as `iPhone17,1`; the simulator reports the one it simulates.
    private static var deviceModel: String {
        if let simulated = ProcessInfo.processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"] { return simulated }
        var system = utsname()
        uname(&system)
        return withUnsafeBytes(of: &system.machine) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
    }
}

private struct SharedFile: Identifiable {
    let url: URL
    var id: URL { url }
}

/// One file per share, in a folder of its own; deleted once the share sheet closes, and any
/// left by a crash go after a day.
enum LogExport {
    private static var folder: URL {
        FileManager.default.temporaryDirectory.appendingPathComponent("report-logs", isDirectory: true)
    }

    static func write(_ log: String) -> URL? {
        prune()
        let dir = folder.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let file = dir.appendingPathComponent("better-kumo-log.txt")
        do {
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            try (log + "\n").write(to: file, atomically: true, encoding: .utf8)
            return file
        } catch {
            try? FileManager.default.removeItem(at: dir)
            return nil
        }
    }

    /// `all`: every export; otherwise only the ones no share sheet can still be reading.
    static func prune(all: Bool = false) {
        let fm = FileManager.default
        guard let dirs = try? fm.contentsOfDirectory(at: folder, includingPropertiesForKeys: [.creationDateKey]) else { return }
        let dayAgo = Date().addingTimeInterval(-24 * 60 * 60)
        for dir in dirs {
            let created = (try? dir.resourceValues(forKeys: [.creationDateKey]))?.creationDate ?? .distantPast
            if all || created < dayAgo { try? fm.removeItem(at: dir) }
        }
    }
}

/// The system share sheet, telling when it is done so its file can go.
private struct ActivityView: UIViewControllerRepresentable {
    let items: [Any]
    let done: () -> Void

    func makeUIViewController(context: Context) -> UIActivityViewController {
        let controller = UIActivityViewController(activityItems: items, applicationActivities: nil)
        controller.completionWithItemsHandler = { _, _, _, _ in done() }
        return controller
    }

    func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}
