import AppKit

/// A key-down, as the router and the layers see it: the physical key, the modifiers held, and the text it produces.
public struct KeyPress: Sendable, Equatable {
	/// The physical key (a virtual key code, `kVK_*`), independent of the keyboard layout and of the modifiers.
	public var keyCode: UInt16
	public var modifiers: KeyModifiers
	/// The text the key produces with its modifiers; with Control held this is a control character, so chords are matched on `keyCode`.
	public var characters: String
	public var isRepeat: Bool

	public init(keyCode: UInt16, modifiers: KeyModifiers = [], characters: String = "", isRepeat: Bool = false) {
		self.keyCode = keyCode
		self.modifiers = modifiers
		self.characters = characters
		self.isRepeat = isRepeat
	}

	public init(_ event: NSEvent) {
		self.init(
			keyCode: event.keyCode, modifiers: KeyModifiers(event.modifierFlags),
			characters: event.characters ?? "", isRepeat: event.isARepeat)
	}
}

/// The modifiers a chord is made of; AppKit's other flags (Caps Lock, Fn, the numeric pad) never change which chord a key is.
public struct KeyModifiers: OptionSet, Sendable, Hashable {
	public let rawValue: UInt8
	public init(rawValue: UInt8) { self.rawValue = rawValue }

	public static let shift = KeyModifiers(rawValue: 1 << 0)
	public static let control = KeyModifiers(rawValue: 1 << 1)
	public static let option = KeyModifiers(rawValue: 1 << 2)
	public static let command = KeyModifiers(rawValue: 1 << 3)

	public init(_ flags: NSEvent.ModifierFlags) {
		self = []
		if flags.contains(.shift) { insert(.shift) }
		if flags.contains(.control) { insert(.control) }
		if flags.contains(.option) { insert(.option) }
		if flags.contains(.command) { insert(.command) }
	}
}

/// The physical keys Sapphire's own chords and the layers use (`kVK_*` from Carbon's `Events.h`).
public enum KeyCode {
	public static let s: UInt16 = 0x01
	public static let d: UInt16 = 0x02
	public static let u: UInt16 = 0x20
	public static let p: UInt16 = 0x23
	public static let n: UInt16 = 0x2D
	public static let i: UInt16 = 0x22
	public static let digit1: UInt16 = 0x12
	public static let digit2: UInt16 = 0x13
	public static let digit3: UInt16 = 0x14
	public static let equal: UInt16 = 0x18
	public static let minus: UInt16 = 0x1B
	public static let returnKey: UInt16 = 0x24
	public static let tab: UInt16 = 0x30
	public static let space: UInt16 = 0x31
	public static let escape: UInt16 = 0x35
	public static let leftShift: UInt16 = 0x38
	public static let rightShift: UInt16 = 0x3C
	public static let keypadPlus: UInt16 = 0x45
	public static let keypadEnter: UInt16 = 0x4C
	public static let keypadMinus: UInt16 = 0x4E
	public static let f1: UInt16 = 0x7A
	public static let leftArrow: UInt16 = 0x7B
	public static let rightArrow: UInt16 = 0x7C
	public static let downArrow: UInt16 = 0x7D
	public static let upArrow: UInt16 = 0x7E
}
