import Foundation
import Testing

@testable import TranscriptKit

struct LinkOpeningTests {
	@Test func onlyATestRunRecordsTheLinksItOpens() {
		let path = "/tmp/opened-links"
		#expect(LinkOpening.recordingFile(environment: ["DEVORA_TEST_OPENED_LINKS": path]) == nil, "outside a test run, the system opens them")
		#expect(LinkOpening.recordingFile(environment: ["DEVORA_TEST_MODE": "1", "DEVORA_TEST_OPENED_LINKS": ""]) == nil)
		#expect(LinkOpening.recordingFile(environment: ["DEVORA_TEST_MODE": "1"]) == nil)
		#expect(LinkOpening.recordingFile(environment: ["DEVORA_TEST_MODE": "1", "DEVORA_TEST_OPENED_LINKS": path]) == path)
	}

	@MainActor
	@Test func aLinkOpensOnlyWhenTheRuleAllowsIt() throws {
		let file = FileManager.default.temporaryDirectory.appending(path: "opened-links-\(UUID().uuidString)")
		defer { try? FileManager.default.removeItem(at: file) }
		let opening = LinkOpening.recording(to: file.path)
		#expect(!opening.openIfAllowed(URL(string: "file:///tmp")!))
		#expect(opening.openIfAllowed(URL(string: "https://example.invalid/runs/7")!))
		#expect(!opening.openIfAllowed(URL(string: "devora://open")!))
		#expect(opening.openIfAllowed(URL(string: "http://example.invalid")!))
		#expect(try String(contentsOf: file, encoding: .utf8) == "https://example.invalid/runs/7\nhttp://example.invalid\n")
	}
}
