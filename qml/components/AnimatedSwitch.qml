pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

Switch {
    id: root
    palette.windowText: "#e5e6f8"
    indicator: Rectangle {
        id: track
        property real progress: root.visualPosition
        implicitWidth: 48
        implicitHeight: 28
        x: root.mirrored ? root.width - width - root.rightPadding : root.leftPadding
        anchors.verticalCenter: parent.verticalCenter
        radius: 14
        color: root.checked ? Theme.accent : Theme.controlHover
        border.color: root.visualFocus ? "white" : "transparent"
        Behavior on color { Tween {} }
        Behavior on progress { enabled: !root.down; Tween {} }
        Rectangle {
            width: 22
            height: width
            radius: width / 2
            anchors.verticalCenter: parent.verticalCenter
            x: 3 + track.progress * (track.width - width - 6)
            scale: root.down ? 0.86 : 1
            Behavior on scale { Theme.QuickFeedback {} }
        }
    }
    Layout.fillWidth: true
}
