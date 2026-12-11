# Layer System (Sapphire)

- Layers are only for what has no native control (ADR-010): a window-modal dialog is a sheet, details anchored to a control are a popover, a confirmation is an alert and a dropdown is a menu.
	The dialogs that are layers (`modalLayer`) were built before this rule: don't copy them for a new dialog.
