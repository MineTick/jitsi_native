import QtQuick

PropertyAnimation {
    id: root
    property int ms: 220
    readonly property var hints: Qt.styleHints
    duration: (hints.accessibility?.motionPreference ?? 0) === Qt.ReducedMotion ? 0 : ms
    easing.type: Easing.OutCubic
}
