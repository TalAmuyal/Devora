import AppKit

/// The editor's colours: the system's semantic colours, resolved for one appearance, which the host plugin turns into
/// highlight groups (`DevoraHost.apply_palette`). Resolving them, rather than copying today's values, keeps the editor
/// in step with the native views around it: the appearance, the accent colour and Increase Contrast.
public struct NeovimPalette: Sendable, Equatable {
	/// An sRGB colour, as Neovim takes it.
	public struct RGB: Sendable, Equatable, CustomStringConvertible {
		public var red: Double
		public var green: Double
		public var blue: Double

		public var description: String {
			func byte(_ v: Double) -> Int { Int((min(max(v, 0), 1) * 255).rounded()) }
			return String(format: "#%02x%02x%02x", byte(red), byte(green), byte(blue))
		}

		/// As Neovim's `default_colors_set` gives it.
		var packed: UInt32 {
			func byte(_ v: Double) -> UInt32 { UInt32((min(max(v, 0), 1) * 255).rounded()) }
			return byte(red) << 16 | byte(green) << 8 | byte(blue)
		}

		/// WCAG's relative luminance.
		var luminance: Double {
			func linear(_ c: Double) -> Double { c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4) }
			return 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
		}

		func contrast(with other: RGB) -> Double {
			let (a, b) = (luminance, other.luminance)
			return (max(a, b) + 0.05) / (min(a, b) + 0.05)
		}

		func mixed(with other: RGB, _ amount: Double) -> RGB {
			RGB(
				red: red + (other.red - red) * amount, green: green + (other.green - green) * amount,
				blue: blue + (other.blue - blue) * amount)
		}
	}

	public var isDark: Bool
	public var bg: RGB
	public var fg: RGB
	public var secondary: RGB
	public var tertiary: RGB
	/// Behind inline code.
	public var fill: RGB
	public var selection: RGB
	/// The cursor.
	public var accent: RGB
	public var link: RGB
	public var red: RGB
	public var orange: RGB
	public var teal: RGB
	public var purple: RGB
	public var indigo: RGB
	public var find: RGB

	/// Text contrast for the tints, WCAG's for body text: the system's tints are made for fills and symbols, and some
	/// (orange and teal on white) are too light to read as text.
	static let textContrast = 4.5

	/// Behind inline code: translucent, so the grid draws it over what is behind it.
	static let fill = NSColor.quaternarySystemFill

	/// The palette for `appearance`, on `background` (translucent ones composited over the window's background).
	///
	/// The tints are made legible against that colour, which is what the editor is drawn on in light. In dark, macOS
	/// tints the window behind a translucent background by the wallpaper, a few levels off the window's own colour, which
	/// no app can read: the check runs against the untinted colour, the nearest one known.
	@MainActor
	public static func resolved(for appearance: NSAppearance, background: NSColor) -> NeovimPalette {
		var palette: NeovimPalette!
		appearance.performAsCurrentDrawingAppearance {
			let bg = rgb(background, over: rgb(.windowBackgroundColor, over: nil))
			func over(_ color: NSColor) -> RGB { rgb(color, over: bg) }
			func text(_ color: NSColor) -> RGB { legible(over(color), on: bg) }
			palette = NeovimPalette(
				isDark: appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua,
				bg: bg, fg: over(.labelColor), secondary: over(.secondaryLabelColor), tertiary: over(.tertiaryLabelColor),
				fill: over(fill), selection: over(.selectedTextBackgroundColor),
				accent: over(.controlAccentColor), link: text(.linkColor), red: text(.systemRed),
				orange: text(.systemOrange), teal: text(.systemTeal), purple: text(.systemPurple),
				indigo: text(.systemIndigo), find: over(NSColor.findHighlightColor.withAlphaComponent(0.4)))
		}
		return palette
	}

	/// `color` moved toward the text colour's end (black on a light background, white on a dark one) just far enough to
	/// read as text on `bg`; unchanged when it already does.
	static func legible(_ color: RGB, on bg: RGB) -> RGB {
		guard color.contrast(with: bg) < textContrast else { return color }
		let end = bg.luminance > 0.5 ? RGB(red: 0, green: 0, blue: 0) : RGB(red: 1, green: 1, blue: 1)
		var low = 0.0
		var high = 1.0
		for _ in 0..<20 {
			let mid = (low + high) / 2
			if color.mixed(with: end, mid).contrast(with: bg) < textContrast { low = mid } else { high = mid }
		}
		return color.mixed(with: end, high)
	}

	/// `color` in sRGB, composited over `background` when it's translucent (the label colours are).
	private static func rgb(_ color: NSColor, over background: RGB?) -> RGB {
		let c = color.usingColorSpace(.sRGB) ?? .black
		let top = RGB(red: c.redComponent, green: c.greenComponent, blue: c.blueComponent)
		guard let background, c.alphaComponent < 1 else { return top }
		return background.mixed(with: top, c.alphaComponent)
	}

	/// What `DevoraHost.apply_palette` takes, as JSON.
	public var json: String {
		let fields: [(String, String)] = [
			("background", isDark ? "dark" : "light"), ("bg", "\(bg)"), ("fg", "\(fg)"), ("secondary", "\(secondary)"),
			("tertiary", "\(tertiary)"), ("fill", "\(fill)"), ("selection", "\(selection)"), ("accent", "\(accent)"),
			("link", "\(link)"), ("red", "\(red)"), ("orange", "\(orange)"), ("teal", "\(teal)"), ("purple", "\(purple)"),
			("indigo", "\(indigo)"), ("find", "\(find)"),
		]
		return "{" + fields.map { "\"\($0.0)\":\"\($0.1)\"" }.joined(separator: ",") + "}"
	}
}
