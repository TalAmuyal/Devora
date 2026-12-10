# Shared web renderer

A new color CSS variable that the renderer reads needs a value in `WebPalette` (`project-sapphire/Packages/TranscriptKit`), because Sapphire sets every color variable from the system's colors, and `WebPaletteTests` fail when a stylesheet or `cssVar` reads one it doesn't set.
