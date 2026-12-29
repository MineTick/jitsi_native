pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

Switch {
    id: control
    palette.windowText: "#e5e6f8"
    indicator: Rectangle {
        id: track
        property real progress: control.visualPosition
        implicitWidth: 48
        implicitHeight: 28
        x: control.mirrored ? control.width - width - control.rightPadding : control.leftPadding
        anchors.verticalCenter: parent.verticalCenter
        radius: 14
        color: control.checked ? "#4687ed" : "#525252"
        border.color: control.visualFocus ? "white" : "transparent"
        Behavior on color { Tween { ms: 150 } }
        Behavior on progress { enabled: !control.down; Tween { ms: 150 } }
        Rectangle {
            width: 22
            height: width
            radius: width / 2
            anchors.verticalCenter: parent.verticalCenter
            x: 3 + track.progress * (track.width - width - 6)
            scale: control.down ? 0.86 : 1
            Behavior on scale { Tween { ms: 120 } }
        }
    }
    Layout.fillWidth: true
}
