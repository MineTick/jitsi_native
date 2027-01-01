import QtQuick
import QtQuick.Controls

ApplicationWindow {
    id: root
    readonly property color themeSurface: Theme.surface
    readonly property color themeText: Theme.textPrimary
    readonly property color themeTextMuted: Theme.textSecondary
    font.pixelSize: 15
    function withAlpha(c, a) { return Qt.rgba(c.r, c.g, c.b, a) }
}
