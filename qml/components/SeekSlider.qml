pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic

Slider {
    id: root
    required property color progressColor
    implicitWidth: 200
    implicitHeight: 48
    Behavior on progressColor { Tween {} }

    background: Rectangle {
        id: groove
        x: root.leftPadding
        anchors.verticalCenter: parent.verticalCenter
        width: root.availableWidth
        height: 4
        radius: height / 2
        rotation: root.mirrored ? 180 : 0
        gradient: Gradient {
            orientation: Gradient.Horizontal
            GradientStop { position: 0; color: Qt.darker(root.progressColor, 3) }
            GradientStop { position: 0.25; color: Qt.darker(root.progressColor, 2.7) }
            GradientStop { position: 0.5; color: Qt.darker(root.progressColor, 2.5) }
            GradientStop { position: 0.75; color: Qt.darker(root.progressColor, 2.7) }
            GradientStop { position: 1; color: Qt.darker(root.progressColor, 3) }
        }
        Rectangle {
            width: groove.width * root.position
            height: groove.height
            radius: groove.radius
            gradient: Gradient {
                orientation: Gradient.Horizontal
                GradientStop { position: 0; color: root.progressColor }
                GradientStop { position: 0.25; color: Qt.lighter(root.progressColor, 1.05) }
                GradientStop { position: 0.5; color: Qt.lighter(root.progressColor, 1.1) }
                GradientStop { position: 0.75; color: root.progressColor }
                GradientStop { position: 1; color: Qt.darker(root.progressColor, 1.3) }
            }
        }
    }

    handle: Rectangle {
        x: root.leftPadding + root.visualPosition * (root.availableWidth - width)
        anchors.verticalCenter: groove.verticalCenter
        implicitWidth: 16
        implicitHeight: 16
        radius: width / 2
        color: root.progressColor
        border.width: root.visualFocus ? 2 : 0
        border.color: Theme.textPrimary
        scale: root.pressed ? 1.5 : 1
        Behavior on scale { NumberAnimation { duration: Theme.durationNormal } }

        Rectangle {
            anchors.centerIn: parent
            width: parent.width * 2.6
            height: width
            radius: width / 2
            color: root.progressColor
            z: -1
            opacity: root.pressed ? 0.22 : 0
            Behavior on opacity { OpacityAnimator { duration: Theme.durationNormal } }
        }
    }
}
