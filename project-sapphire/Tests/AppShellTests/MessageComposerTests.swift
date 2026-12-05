@testable import AppShell
import Layers
import Testing

struct MessageComposerTests {
	private func key(_ code: UInt16, _ modifiers: KeyModifiers = []) -> KeyPress {
		KeyPress(keyCode: code, modifiers: modifiers, characters: "\r")
	}

	@Test func commandAndControlReturnSendWhateverTheSetting() {
		for enterSends in [false, true] {
			for code in [KeyCode.returnKey, KeyCode.keypadEnter] {
				#expect(ComposerKeys.sends(key(code, .command), enterSends: enterSends, marked: false))
				#expect(ComposerKeys.sends(key(code, .control), enterSends: enterSends, marked: false))
			}
		}
	}

	@Test func aBareReturnSendsOnlyWithEnterSends() {
		#expect(!ComposerKeys.sends(key(KeyCode.returnKey), enterSends: false, marked: false))
		#expect(ComposerKeys.sends(key(KeyCode.returnKey), enterSends: true, marked: false))
		#expect(ComposerKeys.sends(key(KeyCode.keypadEnter), enterSends: true, marked: false))
	}

	@Test func shiftReturnAndOtherChordsNeverSend() {
		for enterSends in [false, true] {
			#expect(!ComposerKeys.sends(key(KeyCode.returnKey, .shift), enterSends: enterSends, marked: false))
			#expect(!ComposerKeys.sends(key(KeyCode.returnKey, .option), enterSends: enterSends, marked: false))
			#expect(!ComposerKeys.sends(key(KeyCode.returnKey, [.command, .shift]), enterSends: enterSends, marked: false))
			#expect(!ComposerKeys.sends(key(KeyCode.space, .command), enterSends: enterSends, marked: false))
		}
	}

	@Test func markedInputMethodTextNeverSends() {
		for enterSends in [false, true] {
			#expect(!ComposerKeys.sends(key(KeyCode.returnKey), enterSends: enterSends, marked: true))
			#expect(!ComposerKeys.sends(key(KeyCode.returnKey, .command), enterSends: enterSends, marked: true))
			#expect(!ComposerKeys.sends(key(KeyCode.returnKey, .control), enterSends: enterSends, marked: true))
		}
	}
}
