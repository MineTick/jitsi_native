import QtQuick
import QtQuick.Controls

ApplicationWindow {
    id: root
    readonly property color themeSurface: "#141414"
    readonly property color themeText: "#f7f7ff"
    readonly property color themeTextMuted: "#a6a8c0"
    font.pixelSize: 15
    function withAlpha(c, a) { return Qt.rgba(c.r, c.g, c.b, a) }
}
